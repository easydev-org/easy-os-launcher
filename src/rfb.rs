//! A from-scratch RFB 3.8 (VNC) server. Enough of the protocol to let a real VNC
//! client (TigerVNC, noVNC, Remmina) connect, receive the easyos framebuffer, and
//! send pointer/keyboard input back — no libvncserver.
//!
//! Implemented: ProtocolVersion 3.8, security type None (1), ServerInit,
//! SetPixelFormat, SetEncodings, FramebufferUpdateRequest, and the Raw encoding;
//! client messages PointerEvent / KeyEvent / ClientCutText are decoded. Everything
//! else is gracefully ignored (read and skipped), so any client works.

use std::io::{self, Read, Write};
use std::net::TcpStream;

use crate::fb::Framebuffer;
use crate::input::InputEvent;

/// A negotiated connection to one VNC client.
pub struct RfbServer {
    pub stream: TcpStream,
    /// Whether the client asked for updates continuously (FramebufferUpdateRequest
    /// with incremental=0 means "send full now"; we track pending requests).
    pending: bool,
    /// Last pointer button mask (RFB button numbering) to detect button transitions.
    last_mask: u8,
}

impl RfbServer {
    /// Perform the RFB 3.8 handshake on a freshly accepted socket: version, security
    /// (None), ClientInit, and ServerInit carrying the framebuffer geometry.
    pub fn handshake(mut stream: TcpStream, fb: &Framebuffer) -> io::Result<RfbServer> {
        stream.set_nodelay(true).ok();
        // Force blocking mode for the handshake. On BSD/macOS an accepted socket
        // inherits the (non-blocking) listener's O_NONBLOCK, so a blocking
        // read_exact() would spuriously fail with WouldBlock and we would drop the
        // client. Linux accepted sockets are already blocking, so this is a no-op.
        stream.set_nonblocking(false).ok();

        // 1) ProtocolVersion: send "RFB 003.008\n", read the client's reply.
        stream.write_all(b"RFB 003.008\n")?;
        let mut ver = [0u8; 12];
        stream.read_exact(&mut ver)?;

        // 2) Security: offer only "None" (type 1) — no password.
        stream.write_all(&[1u8, 1u8])?; // 1 security type, type = None (1)
        let mut chosen = [0u8; 1];
        stream.read_exact(&mut chosen)?; // client picks 1

        // 3) SecurityResult (RFB 3.8 sends it even for None): 0 = OK.
        stream.write_all(&0u32.to_be_bytes())?;

        // 4) ClientInit: shared-flag byte.
        let mut cinit = [0u8; 1];
        stream.read_exact(&mut cinit)?;

        // 5) ServerInit: width, height, pixel-format(16), name-length, name.
        let name = b"easyos (easy-os-launcher)";
        let mut si = Vec::with_capacity(24 + name.len());
        si.extend_from_slice(&fb.width.to_be_bytes());
        si.extend_from_slice(&fb.height.to_be_bytes());
        // PixelFormat: bpp=32, depth=24, big-endian=0, true-color=1,
        // max=255,255,255, shift r=16,g=8,b=0, pad 3 bytes. (We send BGRX raw.)
        si.extend_from_slice(&[32, 24, 0, 1, 0, 255, 255, 255, 16, 8, 0, 0, 0, 0, 0, 0]);
        si.extend_from_slice(&(name.len() as u32).to_be_bytes());
        si.extend_from_slice(name);
        stream.write_all(&si)?;

        Ok(RfbServer { stream, pending: false, last_mask: 0 })
    }

    /// Read and dispatch ONE client message. Returns the input events it produced
    /// (to inject into easyos). Also flips `pending` on update requests.
    pub fn poll(&mut self) -> io::Result<Vec<InputEvent>> {
        let mut ev = Vec::new();
        let mut t = [0u8; 1];
        if self.stream.read(&mut t)? == 0 { return Ok(ev); }
        match t[0] {
            0 => {
                // SetPixelFormat: 3 pad + 16 pixel-format bytes. We ignore it (we
                // always send BGRX); just consume it.
                let mut buf = [0u8; 19];
                self.stream.read_exact(&mut buf)?;
            }
            2 => {
                // SetEncodings: 1 pad + u16 count + count*4 bytes. We only do Raw,
                // so consume and ignore.
                let mut hdr = [0u8; 3];
                self.stream.read_exact(&mut hdr)?;
                let n = u16::from_be_bytes([hdr[1], hdr[2]]) as usize;
                let mut enc = vec![0u8; n * 4];
                self.stream.read_exact(&mut enc)?;
            }
            3 => {
                // FramebufferUpdateRequest: incremental(1) + x,y,w,h(u16 each).
                let mut b = [0u8; 9];
                self.stream.read_exact(&mut b)?;
                // Any request means "client wants a frame"; we service it in `serve`.
                self.pending = true;
            }
            4 => {
                // KeyEvent: down(1) + pad(2) + keysym(u32).
                let mut b = [0u8; 7];
                self.stream.read_exact(&mut b)?;
                let down = b[0] != 0;
                let keysym = u32::from_be_bytes([b[3], b[4], b[5], b[6]]);
                ev.push(InputEvent::Key { keysym, pressed: down });
            }
            5 => {
                // PointerEvent: button-mask(1) + x(u16) + y(u16).
                let mut b = [0u8; 5];
                self.stream.read_exact(&mut b)?;
                let mask = b[0];
                let x = u16::from_be_bytes([b[1], b[2]]);
                let y = u16::from_be_bytes([b[3], b[4]]);
                // We synthesise a Pointer + any button transitions using a per-conn mask.
                ev.extend(self.pointer(mask, x, y));
            }
            6 => {
                // ClientCutText: 3 pad + u32 len + text. Consume and ignore.
                let mut b = [0u8; 7];
                self.stream.read_exact(&mut b)?;
                let len = u32::from_be_bytes([b[3], b[4], b[5], b[6]]) as usize;
                let mut txt = vec![0u8; len];
                self.stream.read_exact(&mut txt)?;
            }
            _ => {} // unknown -> best-effort ignore
        }
        Ok(ev)
    }

    fn pointer(&mut self, mask: u8, x: u16, y: u16) -> Vec<InputEvent> {
        // track last mask in the pending-lsb of a side table keyed by fd is overkill;
        // keep it in the struct via a small field.
        let mut ev = vec![InputEvent::Pointer { x, y }];
        let prev = self.last_mask;
        for bit in 0..3u8 {
            let b = 1u8 << bit;
            let was = prev & b != 0;
            let now = mask & b != 0;
            if was != now { ev.push(InputEvent::Button { btn: bit + 1, pressed: now }); }
        }
        self.last_mask = mask;
        ev
    }

    /// If the client has a pending update request, send one FramebufferUpdate made of
    /// the currently-dirty tiles (Raw encoding). Clears the dirty flags.
    pub fn serve_update(&mut self, fb: &mut Framebuffer) -> io::Result<bool> {
        if !self.pending { return Ok(false); }
        let rects = fb.take_dirty_rects();
        if rects.is_empty() { self.pending = false; return Ok(false); }

        // FramebufferUpdate header: msg=0, pad=0, nrects(u16).
        let mut hdr = Vec::with_capacity(4 + rects.len() * 12);
        hdr.push(0u8);
        hdr.push(0u8);
        hdr.extend_from_slice(&(rects.len() as u16).to_be_bytes());
        for &(x, y, w, h) in &rects {
            hdr.extend_from_slice(&x.to_be_bytes());
            hdr.extend_from_slice(&y.to_be_bytes());
            hdr.extend_from_slice(&w.to_be_bytes());
            hdr.extend_from_slice(&h.to_be_bytes());
            hdr.extend_from_slice(&0i32.to_be_bytes()); // encoding = Raw (0)
        }
        self.stream.write_all(&hdr)?;
        for &(x, y, w, h) in &rects {
            let bytes = fb.rect_bytes(x, y, w, h);
            self.stream.write_all(&bytes)?;
        }
        self.pending = false;
        Ok(true)
    }
}
