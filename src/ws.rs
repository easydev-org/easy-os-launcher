//! A minimal WebSocket ⇄ TCP bridge so a browser can drive the RFB server via
//! **noVNC** without any external proxy.
//!
//! noVNC speaks the RFB protocol over a WebSocket: each binary WebSocket frame
//! carries a slice of the RFB byte stream. This module implements just enough of
//! RFC 6455 (server handshake + binary frame read/write with no extensions) to
//! terminate the WebSocket and pipe its payload to a plain TCP RFB connection.
//!
//! ```text
//!   browser (noVNC) --ws--> [this bridge] --tcp--> RFB server (rfb.rs)
//! ```
//!
//! Wire-compatible with noVNC's `RFB(uri, { wsProtocols: [...] })` defaults.

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// Accept one WebSocket connection on `ws` (already past `accept()`; we still read
/// the HTTP Upgrade request), complete the RFC 6455 handshake, then connect to the
/// RFB endpoint `rfb_addr` and `io::copy` bidirectionally between the two.
pub fn bridge(mut ws: TcpStream, rfb_addr: &str) -> io::Result<()> {
    let key = read_handshake_key(&mut ws)?;
    let accept = accept_key(&key);
    let resp = format!(
        "HTTP/1.1 101 Switching Protocols\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    ws.write_all(resp.as_bytes())?;

    let rfb = TcpStream::connect(rfb_addr)?;
    rfb.set_nodelay(true).ok();
    ws.set_nodelay(true).ok();

    // Two directions:
    //  - ws frames (binary payload) -> rfb raw bytes
    //  - rfb raw bytes -> ws binary frames
    // We split into a reader half that unwraps frames and a writer half that wraps.
    let ws_reader = ws.try_clone()?;
    let rfb_reader = rfb.try_clone()?;
    let upstream = std::thread::spawn(move || ws_to_tcp(ws_reader, rfb));
    let down = std::thread::spawn(move || tcp_to_ws(rfb_reader, ws));
    let _ = upstream.join();
    let _ = down.join();
    Ok(())
}

/// Read the HTTP Upgrade request headers and pull out `Sec-WebSocket-Key`.
fn read_handshake_key(ws: &mut TcpStream) -> io::Result<String> {
    let mut buf = Vec::with_capacity(1024);
    let mut byte = [0u8; 1];
    // Read until the blank line ending the request headers.
    loop {
        let n = ws.read(&mut byte)?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "no handshake"));
        }
        buf.push(byte[0]);
        if buf.ends_with(b"\r\n\r\n") {
            break;
        }
        if buf.len() > 8192 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "handshake too large"));
        }
    }
    let text = String::from_utf8_lossy(&buf);
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Sec-WebSocket-Key:") {
            return Ok(rest.trim().to_string());
        }
    }
    Err(io::Error::new(io::ErrorKind::InvalidData, "missing Sec-WebSocket-Key"))
}

fn sha1(data: &[u8]) -> [u8; 20] {
    // Minimal SHA-1 (RFC 3174). Only used for the WebSocket accept token.
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let ml = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&ml.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for i in 0..80 {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let tmp = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(w[i]);
            e = d; d = c; c = b.rotate_left(30); b = a; a = tmp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for i in 0..5 {
        out[i * 4..i * 4 + 4].copy_from_slice(&h[i].to_be_bytes());
    }
    out
}

/// base64 encode (for the Sec-WebSocket-Accept header).
fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(T[(n >> 18 & 63) as usize] as char);
        out.push(T[(n >> 12 & 63) as usize] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6 & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[(n & 63) as usize] as char } else { '=' });
    }
    out
}

/// Compute the `Sec-WebSocket-Accept` value from the client key.
pub fn accept_key(key: &str) -> String {
    let mut data = key.as_bytes().to_vec();
    data.extend_from_slice(WS_GUID.as_bytes());
    base64(&sha1(&data))
}

/// Unwrap WebSocket frames from `ws` and write their payload to the TCP `rfb`.
fn ws_to_tcp(mut ws: TcpStream, mut rfb: TcpStream) -> io::Result<()> {
    loop {
        let mut hdr = [0u8; 2];
        if ws.read_exact(&mut hdr).is_err() {
            return Ok(()); // client closed
        }
        let opcode = hdr[0] & 0x0f;
        let masked = hdr[1] & 0x80 != 0;
        let mut len = (hdr[1] & 0x7f) as u64;
        if len == 126 {
            let mut b = [0u8; 2];
            ws.read_exact(&mut b)?;
            len = u16::from_be_bytes(b) as u64;
        } else if len == 127 {
            let mut b = [0u8; 8];
            ws.read_exact(&mut b)?;
            len = u64::from_be_bytes(b);
        }
        let mut mask = [0u8; 4];
        if masked {
            ws.read_exact(&mut mask)?;
        }
        let mut payload = vec![0u8; len as usize];
        ws.read_exact(&mut payload)?;
        if masked {
            for (i, p) in payload.iter_mut().enumerate() {
                *p ^= mask[i & 3];
            }
        }
        match opcode {
            0x8 => return Ok(()),  // close
            0x9 => { /* ping: ignore (no pong needed for short sessions) */ }
            0xA => { /* pong */ }
            _ => {
                // Binary/text/continuation: forward the payload as RFB bytes.
                if rfb.write_all(&payload).is_err() {
                    return Ok(());
                }
            }
        }
    }
}

/// Read raw bytes from the TCP `rfb` and send them as binary WebSocket frames.
fn tcp_to_ws(mut rfb: TcpStream, mut ws: TcpStream) -> io::Result<()> {
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = match rfb.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(_) => return Ok(()),
        };
        write_ws_frame(&mut ws, &buf[..n])?;
    }
}

/// Write a single unmasked binary WebSocket frame (server->client frames are
/// never masked per RFC 6455).
fn write_ws_frame(ws: &mut TcpStream, payload: &[u8]) -> io::Result<()> {
    let mut hdr = Vec::with_capacity(10);
    hdr.push(0x82); // FIN + binary opcode
    let n = payload.len();
    if n < 126 {
        hdr.push(n as u8);
    } else if n <= 0xFFFF {
        hdr.push(126);
        hdr.extend_from_slice(&(n as u16).to_be_bytes());
    } else {
        hdr.push(127);
        hdr.extend_from_slice(&(n as u64).to_be_bytes());
    }
    ws.write_all(&hdr)?;
    ws.write_all(payload)
}

/// Convenience: resolve and connect to an `addr`, for callers that want the bridge
/// to own the outbound RFB connection setup.
pub fn connect_rfb<A: ToSocketAddrs>(addr: A) -> io::Result<TcpStream> {
    TcpStream::connect(addr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_rfc3174_vectors() {
        // "abc" and empty, canonical SHA-1 test vectors.
        let abc = sha1(b"abc");
        assert_eq!(
            abc,
            [
                0xa9, 0x99, 0x3e, 0x36, 0x47, 0x06, 0x81, 0x6a, 0xba, 0x3e,
                0x25, 0x71, 0x78, 0x50, 0xc2, 0x6c, 0x9c, 0xd0, 0xd8, 0x9d
            ]
        );
        let empty = sha1(b"");
        assert_eq!(
            empty,
            [
                0xda, 0x39, 0xa3, 0xee, 0x5e, 0x6b, 0x4b, 0x0d, 0x32, 0x55,
                0xbf, 0xef, 0x95, 0x60, 0x18, 0x90, 0xaf, 0xd8, 0x07, 0x09
            ]
        );
    }

    #[test]
    fn websocket_accept_rfc6455_example() {
        // RFC 6455 §1.3 example key and its expected accept token.
        let key = "dGhlIHNhbXBsZSBub25jZQ==";
        assert_eq!(accept_key(key), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn base64_known() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
    }
}
