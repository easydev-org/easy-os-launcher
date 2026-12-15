//! End-to-end WebSocket <-> RFB bridge test: a browser-style client (raw TCP, but
//! speaking the RFC 6455 handshake + binary frames) connects through the bridge to a
//! real RFB server, completes the VNC handshake *inside WebSocket frames*, and reads
//! a framebuffer update. Proves noVNC can drive the launcher with no external proxy.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

use easy_launcher::fb::Framebuffer;
use easy_launcher::rfb::RfbServer;

fn write_ws(c: &mut TcpStream, payload: &[u8]) {
    // Client->server frames MUST be masked.
    let mask = [0x11u8, 0x22, 0x33, 0x44];
    let mut hdr = vec![0x82u8];
    let n = payload.len();
    if n < 126 {
        hdr.push(0x80 | n as u8);
    } else {
        hdr.push(0x80 | 126);
        hdr.extend_from_slice(&(n as u16).to_be_bytes());
    }
    hdr.extend_from_slice(&mask);
    let mut body = payload.to_vec();
    for (i, b) in body.iter_mut().enumerate() {
        *b ^= mask[i & 3];
    }
    c.write_all(&hdr).unwrap();
    c.write_all(&body).unwrap();
}

fn read_ws(c: &mut TcpStream) -> Vec<u8> {
    let mut hdr = [0u8; 2];
    c.read_exact(&mut hdr).unwrap();
    let mut len = (hdr[1] & 0x7f) as usize;
    if len == 126 {
        let mut b = [0u8; 2];
        c.read_exact(&mut b).unwrap();
        len = u16::from_be_bytes(b) as usize;
    } else if len == 127 {
        let mut b = [0u8; 8];
        c.read_exact(&mut b).unwrap();
        len = u64::from_be_bytes(b) as usize;
    }
    let mut p = vec![0u8; len];
    c.read_exact(&mut p).unwrap();
    p
}

#[test]
fn novnc_over_websocket_bridge() {
    // 1) RFB server on a free port.
    let rfb_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let rfb_addr = rfb_listener.local_addr().unwrap();
    let rfb = std::thread::spawn(move || {
        let (sock, _) = rfb_listener.accept().unwrap();
        let mut fb = Framebuffer::new(8, 4);
        fb.fill(0x00aa_bbcc);
        let mut s = RfbServer::handshake(sock, &fb).unwrap();
        loop {
            let _ = s.poll().unwrap();
            if s.serve_update(&mut fb).unwrap() {
                break;
            }
        }
    });

    // 2) WS listener that bridges to the RFB server.
    let ws_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let ws_addr = ws_listener.local_addr().unwrap();
    let bridge = std::thread::spawn(move || {
        let (sock, _) = ws_listener.accept().unwrap();
        let _ = easy_launcher::ws::bridge(sock, &rfb_addr.to_string());
    });

    // 3) Client: HTTP upgrade, then RFB inside WS frames.
    let mut c = TcpStream::connect(ws_addr).unwrap();
    write!(
        c,
        "GET / HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    )
    .unwrap();
    // Read the 101 response headers.
    let mut resp = Vec::new();
    let mut b = [0u8; 1];
    while !resp.ends_with(b"\r\n\r\n") {
        c.read_exact(&mut b).unwrap();
        resp.push(b[0]);
    }
    let text = String::from_utf8_lossy(&resp);
    assert!(text.starts_with("HTTP/1.1 101"));
    assert!(text.contains("s3pPLMBiTxaQ9kYGzzhZRbK+xOo="));

    // RFB version exchange, inside WS frames.
    let ver = read_ws(&mut c);
    assert_eq!(&ver, b"RFB 003.008\n");
    write_ws(&mut c, b"RFB 003.008\n");
    let sec = read_ws(&mut c);
    assert_eq!(sec, vec![1u8, 1u8]);
    write_ws(&mut c, &[1u8]);
    let res = read_ws(&mut c);
    assert_eq!(u32::from_be_bytes([res[0], res[1], res[2], res[3]]), 0);
    write_ws(&mut c, &[1u8]); // ClientInit shared
    let si = read_ws(&mut c);
    let w = u16::from_be_bytes([si[0], si[1]]);
    let h = u16::from_be_bytes([si[2], si[3]]);
    assert_eq!((w, h), (8, 4));
    let nl = u32::from_be_bytes([si[20], si[21], si[22], si[23]]) as usize;
    // name bytes may be in the same frame or the next one; drain until we have them.
    let mut got = si.len();
    while got < 24 + nl {
        got += read_ws(&mut c).len();
    }

    // Request a frame, read the update (header+rects may span frames).
    let mut req = vec![3u8, 0];
    req.extend_from_slice(&0u16.to_be_bytes());
    req.extend_from_slice(&0u16.to_be_bytes());
    req.extend_from_slice(&w.to_be_bytes());
    req.extend_from_slice(&h.to_be_bytes());
    write_ws(&mut c, &req);

    // Accumulate until we have a full FramebufferUpdate. Reassemble from frames.
    let mut acc = Vec::new();
    loop {
        acc.extend_from_slice(&read_ws(&mut c));
        if acc.len() >= 4 {
            let nrects = u16::from_be_bytes([acc[2], acc[3]]) as usize;
            // Compute total size: 4 + nrects*12 + sum(w*h*4).
            let mut need = 4;
            let mut ok = true;
            for i in 0..nrects {
                let o = 4 + i * 12;
                if acc.len() < o + 12 {
                    ok = false;
                    break;
                }
                let rw = u16::from_be_bytes([acc[o + 4], acc[o + 5]]) as usize;
                let rh = u16::from_be_bytes([acc[o + 6], acc[o + 7]]) as usize;
                need += 12 + rw * rh * 4;
            }
            if ok && acc.len() >= need {
                assert_eq!(acc[0], 0); // FramebufferUpdate
                // First rect pixel: fill 0x00aabbcc -> BGRX [0xcc,0xbb,0xaa,0x00]
                let px_off = 4 + nrects * 12;
                assert_eq!(&acc[px_off..px_off + 4], &[0xcc, 0xbb, 0xaa, 0x00]);
                break;
            }
        }
    }

    drop(c);
    rfb.join().unwrap();
    let _ = bridge.join();
}
