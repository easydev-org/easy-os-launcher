//! Cross-platform smoke test: RUNS the `easy-os-launcher` binary and completes a real
//! RFB 3.8 handshake over TCP on whatever OS the test runs on (linux, macOS, windows,
//! arm64 or x86_64).
//!
//! Unlike `launcher_bin_e2e.rs` (Linux backend: frame/input contract), this only
//! proves the binary *starts, listens, accepts and handshakes* — the host-agnostic
//! part. It is what catches the macOS bug where an accepted socket inherited the
//! non-blocking listener's O_NONBLOCK and the server dropped the client (EOF).
//!
//! It does NOT request a framebuffer update, so it works even where the platform
//! backend is still a declared seam (the RFB layer is identical on every host).

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Launcher(Child);
impl Drop for Launcher {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn launcher_binary_boots_and_handshakes() {
    let dir = std::env::temp_dir().join(format!("easyos-launcher-smoke-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let fb = dir.join("fb.raw");
    let input = dir.join("input.ring");

    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let addr = format!("127.0.0.1:{port}");

    let bin = env!("CARGO_BIN_EXE_easy-os-launcher");
    let child = Command::new(bin)
        .args([
            "--addr", &addr,
            "--size", "32x24",
            "--fb", fb.to_str().unwrap(),
            "--input", input.to_str().unwrap(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn easy-os-launcher");
    let _guard = Launcher(child);

    let mut c = {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match TcpStream::connect(&addr) {
                Ok(s) => break s,
                Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => panic!("launcher never listened on {addr}: {e}"),
            }
        }
    };
    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();

    // If the accepted-socket-is-nonblocking bug is present, this read returns EOF and
    // we fail here — exactly the regression this test exists to catch.
    let mut ver = [0u8; 12];
    c.read_exact(&mut ver)
        .unwrap_or_else(|e| panic!("version read failed (server dropped client?): {e}"));
    assert_eq!(&ver, b"RFB 003.008\n");
    c.write_all(b"RFB 003.008\n").unwrap();

    let mut sec = [0u8; 2];
    c.read_exact(&mut sec).unwrap();
    assert_eq!(sec, [1, 1]);
    c.write_all(&[1u8]).unwrap();

    let mut res = [0u8; 4];
    c.read_exact(&mut res).unwrap();
    assert_eq!(u32::from_be_bytes(res), 0);
    c.write_all(&[1u8]).unwrap(); // ClientInit

    let mut si = [0u8; 24];
    c.read_exact(&mut si)
        .unwrap_or_else(|e| panic!("ServerInit read failed: {e}"));
    let w = u16::from_be_bytes([si[0], si[1]]);
    let h = u16::from_be_bytes([si[2], si[3]]);
    assert_eq!((w, h), (32, 24));
    let nl = u32::from_be_bytes([si[20], si[21], si[22], si[23]]) as usize;
    let mut name = vec![0u8; nl];
    c.read_exact(&mut name).unwrap();
    assert!(name.starts_with(b"easyos"), "server name: {name:?}");

    let _ = std::fs::remove_dir_all(&dir);
}
