//! END-TO-END test that actually RUNS the `easy-os-launcher` binary and talks to it
//! over a real TCP socket — the automated version of the manual "live" check.
//!
//! It exercises the real Linux backend path end to end, on the real binary:
//!   1. write a framebuffer file in the exact compositor format
//!      (`px = (r<<16)|(g<<8)|0x40`, little-endian = BGRX),
//!   2. spawn `easy-os-launcher --addr … --fb … --input … --size 64x48`,
//!   3. do the RFB 3.8 handshake + a FramebufferUpdateRequest from the test client,
//!   4. assert EVERY pixel the server sends equals the framebuffer file byte-for-byte
//!      (proves the backend is a faithful passthrough, not a lossy round-trip),
//!   5. send a PointerEvent + KeyEvent and assert the launcher wrote the exact
//!      easyos 64-byte input-ring slots (evdev: ABS_X/ABS_Y, BTN_LEFT, keycode).
//!
//! Gated to `target_os = "linux"`: this asserts the *Linux* backend specifically
//! (host-fb sink file -> framebuffer, ring-file input). On macOS/Windows the launcher
//! selects that OS's backend instead, so the Linux-specific frame/input contract does
//! not apply; the host-agnostic RFB/WS protocol is covered by rfb_e2e/ws_e2e on every
//! platform.
#![cfg(target_os = "linux")]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const W: u16 = 64;
const H: u16 = 48;

/// Build a frame exactly as the compositor does: px=(r<<16)|(g<<8)|0x40 packed LE.
fn compositor_frame() -> Vec<u8> {
    let mut buf = Vec::with_capacity(W as usize * H as usize * 4);
    for y in 0..H {
        for x in 0..W {
            let r = (x as u32 * 255 / W as u32) as u32;
            let g = (y as u32 * 255 / H as u32) as u32;
            let px = (r << 16) | (g << 8) | 0x40;
            buf.extend_from_slice(&px.to_le_bytes());
        }
    }
    buf
}

/// Child + a background thread draining its stderr into a shared buffer, so a failed
/// startup can be reported with the child's actual error instead of a bare EOF.
struct Launcher {
    child: Child,
    stderr: Arc<Mutex<String>>,
}

impl Launcher {
    fn spawn(args: &[&str]) -> Launcher {
        let bin = env!("CARGO_BIN_EXE_easy-os-launcher");
        let mut child = Command::new(bin)
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn easy-os-launcher binary");
        let mut pipe = child.stderr.take().expect("piped stderr");
        let stderr = Arc::new(Mutex::new(String::new()));
        let sink = Arc::clone(&stderr);
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match pipe.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => sink.lock().unwrap().push_str(&String::from_utf8_lossy(&buf[..n])),
                }
            }
        });
        Launcher { child, stderr }
    }

    fn stderr_text(&self) -> String {
        self.stderr.lock().unwrap().clone()
    }
}

impl Drop for Launcher {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn rx(c: &mut TcpStream, n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    c.read_exact(&mut b).expect("short read from launcher");
    b
}

#[test]
fn launcher_binary_end_to_end_frame_and_input() {
    let dir = std::env::temp_dir().join(format!("easyos-launcher-e2e-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let fb_path = dir.join("fb.raw");
    let input_path = dir.join("input.ring");
    let frame = compositor_frame();
    std::fs::write(&fb_path, &frame).unwrap();
    let _ = std::fs::remove_file(&input_path);

    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let addr = format!("127.0.0.1:{port}");

    let launcher = Launcher::spawn(&[
        "--addr", &addr,
        "--size", "64x48",
        "--fb", fb_path.to_str().unwrap(),
        "--input", input_path.to_str().unwrap(),
    ]);

    // Wait for the listener; on early exit report the child's stderr.
    let mut c = {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match TcpStream::connect(&addr) {
                Ok(s) => break s,
                Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => panic!(
                    "launcher never listened on {addr}: {e}\n--- child stderr ---\n{}",
                    launcher.stderr_text()
                ),
            }
        }
    };
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();

    // --- RFB 3.8 handshake (report child stderr if the stream dies) ---
    let mut ver = vec![0u8; 12];
    if let Err(e) = c.read_exact(&mut ver) {
        panic!(
            "failed reading version from {addr}: {e}\n--- child stderr ---\n{}",
            launcher.stderr_text()
        );
    }
    assert_eq!(&ver, b"RFB 003.008\n");
    c.write_all(b"RFB 003.008\n").unwrap();
    assert_eq!(rx(&mut c, 2), vec![1u8, 1u8]);
    c.write_all(&[1u8]).unwrap();
    assert_eq!(u32::from_be_bytes(rx(&mut c, 4).try_into().unwrap()), 0);
    c.write_all(&[1u8]).unwrap();

    let si = rx(&mut c, 24);
    let w = u16::from_be_bytes([si[0], si[1]]);
    let h = u16::from_be_bytes([si[2], si[3]]);
    assert_eq!((w, h), (W, H), "ServerInit geometry");
    let nl = u32::from_be_bytes([si[20], si[21], si[22], si[23]]) as usize;
    let _name = rx(&mut c, nl);

    let mut req = vec![3u8, 0];
    req.extend_from_slice(&0u16.to_be_bytes());
    req.extend_from_slice(&0u16.to_be_bytes());
    req.extend_from_slice(&w.to_be_bytes());
    req.extend_from_slice(&h.to_be_bytes());
    c.write_all(&req).unwrap();

    let uh = rx(&mut c, 4);
    assert_eq!(uh[0], 0);
    let nrects = u16::from_be_bytes([uh[2], uh[3]]) as usize;
    assert!(nrects >= 1);
    // Read ALL rect headers first, then every body (server writes headers, then bodies).
    let mut rects = Vec::new();
    for _ in 0..nrects {
        let rh = rx(&mut c, 12);
        let x = u16::from_be_bytes([rh[0], rh[1]]);
        let y = u16::from_be_bytes([rh[2], rh[3]]);
        let rw = u16::from_be_bytes([rh[4], rh[5]]);
        let rhh = u16::from_be_bytes([rh[6], rh[7]]);
        let enc = i32::from_be_bytes([rh[8], rh[9], rh[10], rh[11]]);
        assert_eq!(enc, 0, "expected Raw encoding");
        rects.push((x, y, rw, rhh));
    }
    for &(x, y, rw, rhh) in &rects {
        let body = rx(&mut c, rw as usize * rhh as usize * 4);
        for row in 0..rhh as usize {
            for col in 0..rw as usize {
                let di = (row * rw as usize + col) * 4;
                let si = ((y as usize + row) * W as usize + (x as usize + col)) * 4;
                assert_eq!(
                    &body[di..di + 4],
                    &frame[si..si + 4],
                    "pixel mismatch at ({},{})",
                    x as usize + col,
                    y as usize + row
                );
            }
        }
    }

    // Input: pointer(button1 down) at (10,5), then key 'a' down.
    let mut pe = vec![5u8, 1];
    pe.extend_from_slice(&10u16.to_be_bytes());
    pe.extend_from_slice(&5u16.to_be_bytes());
    c.write_all(&pe).unwrap();
    let mut ke = vec![4u8, 1, 0, 0];
    ke.extend_from_slice(&0x61u32.to_be_bytes());
    c.write_all(&ke).unwrap();

    // Poll the input ring for the 4 expected slots in write order.
    let want: [(u32, u32, u32); 4] = [
        (3, 0, 10),  // EV_ABS, ABS_X, 10
        (3, 1, 5),   // EV_ABS, ABS_Y, 5
        (1, 272, 1), // EV_KEY, BTN_LEFT, pressed
        (1, 30, 1),  // EV_KEY, 'a', pressed
    ];
    let deadline = Instant::now() + Duration::from_secs(5);
    let got: Vec<(u32, u32, u32)> = loop {
        if let Ok(data) = std::fs::read(&input_path) {
            let mut slots = Vec::new();
            for i in 0..8usize {
                let o = i * 64;
                if o + 28 > data.len() {
                    break;
                }
                let seq = u64::from_le_bytes(data[o..o + 8].try_into().unwrap());
                if seq == 0 {
                    continue;
                }
                let etype = u32::from_le_bytes(data[o + 8..o + 12].try_into().unwrap());
                let ecode = u32::from_le_bytes(data[o + 16..o + 20].try_into().unwrap());
                let eval = u32::from_le_bytes(data[o + 24..o + 28].try_into().unwrap());
                slots.push((seq, (etype, ecode, eval)));
            }
            slots.sort_by_key(|s| s.0);
            let vals: Vec<(u32, u32, u32)> = slots.into_iter().map(|s| s.1).collect();
            if vals.len() >= 4 {
                break vals;
            }
        }
        if Instant::now() > deadline {
            panic!(
                "input ring never received 4 slots: {:?}\n--- child stderr ---\n{}",
                std::fs::read(&input_path),
                launcher.stderr_text()
            );
        }
        std::thread::sleep(Duration::from_millis(30));
    };
    assert_eq!(&got[..4], &want, "input ring slots (etype,ecode,eval)");

    let _ = std::fs::remove_dir_all(&dir);
}
