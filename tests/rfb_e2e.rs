//! End-to-end RFB 3.8 test: run the server handshake + an update against a real TCP
//! socket pair (loopback), asserting the wire bytes match the RFB 3.8 spec. This is
//! the proof the VNC core actually speaks the protocol (no libvncserver).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

use easy_launcher::fb::Framebuffer;
use easy_launcher::rfb::RfbServer;

#[test]
fn rfb_handshake_and_raw_update() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    // Server thread: one client, handshake, then serve one update.
    let srv = std::thread::spawn(move || {
        let (sock, _) = listener.accept().unwrap();
        let mut fb = Framebuffer::new(16, 8);
        fb.fill(0x0011_2233); // R=0x11 G=0x22 B=0x33
        let mut server = RfbServer::handshake(sock, &fb).unwrap();
        // Wait for the client's FramebufferUpdateRequest, then serve.
        loop {
            let ev = server.poll().unwrap();
            let _ = ev;
            if server.serve_update(&mut fb).unwrap() { break; }
        }
        // Also decode one input message after (pointer).
        let _ = server.poll();
    });

    // Client: do the RFB 3.8 handshake by hand and read the update.
    let mut c = TcpStream::connect(addr).unwrap();

    // 1) version
    let mut ver = [0u8; 12];
    c.read_exact(&mut ver).unwrap();
    assert_eq!(&ver, b"RFB 003.008\n");
    c.write_all(b"RFB 003.008\n").unwrap();

    // 2) security: 1 type, value 1 (None); pick it.
    let mut sec = [0u8; 2];
    c.read_exact(&mut sec).unwrap();
    assert_eq!(sec, [1, 1]);
    c.write_all(&[1u8]).unwrap();

    // 3) SecurityResult (u32 == 0)
    let mut res = [0u8; 4];
    c.read_exact(&mut res).unwrap();
    assert_eq!(u32::from_be_bytes(res), 0);

    // 4) ClientInit shared flag
    c.write_all(&[1u8]).unwrap();

    // 5) ServerInit: w,h,pixfmt(16),namelen,name
    let mut hdr = [0u8; 24];
    c.read_exact(&mut hdr).unwrap();
    let w = u16::from_be_bytes([hdr[0], hdr[1]]);
    let h = u16::from_be_bytes([hdr[2], hdr[3]]);
    assert_eq!((w, h), (16, 8));
    let name_len = u32::from_be_bytes([hdr[20], hdr[21], hdr[22], hdr[23]]) as usize;
    let mut name = vec![0u8; name_len];
    c.read_exact(&mut name).unwrap();
    assert!(name.starts_with(b"easyos"));

    // 6) Ask for a full framebuffer update.
    // FramebufferUpdateRequest: msg=3, incremental=0, x=0,y=0,w,h
    let mut req = vec![3u8, 0];
    req.extend_from_slice(&0u16.to_be_bytes());
    req.extend_from_slice(&0u16.to_be_bytes());
    req.extend_from_slice(&w.to_be_bytes());
    req.extend_from_slice(&h.to_be_bytes());
    c.write_all(&req).unwrap();

    // 7) Read FramebufferUpdate: msg=0, pad=0, nrects(u16)
    let mut uh = [0u8; 4];
    c.read_exact(&mut uh).unwrap();
    assert_eq!(uh[0], 0);
    let nrects = u16::from_be_bytes([uh[2], uh[3]]);
    assert!(nrects >= 1);

    // First rect header: x,y,w,h,encoding(i32=0 Raw)
    let mut rh = [0u8; 12];
    c.read_exact(&mut rh).unwrap();
    let rw = u16::from_be_bytes([rh[4], rh[5]]);
    let rhh = u16::from_be_bytes([rh[6], rh[7]]);
    let enc = i32::from_be_bytes([rh[8], rh[9], rh[10], rh[11]]);
    assert_eq!(enc, 0); // Raw

    // Read the raw pixel data for this rect and check the BGRX of the fill color.
    let nbytes = rw as usize * rhh as usize * 4;
    let mut px = vec![0u8; nbytes];
    c.read_exact(&mut px).unwrap();
    // color 0x11 22 33 -> B=0x33 G=0x22 R=0x11 X=0
    assert_eq!(&px[0..4], &[0x33, 0x22, 0x11, 0x00]);

    // 8) Send a PointerEvent (button 1 down at 10,5) and let the server decode it.
    //    msg=5, mask=1, x=10, y=5
    let mut pe = vec![5u8, 1];
    pe.extend_from_slice(&10u16.to_be_bytes());
    pe.extend_from_slice(&5u16.to_be_bytes());
    c.write_all(&pe).unwrap();

    srv.join().unwrap();
}
