//! Linux base backend.
//!
//! Drives the easyos base-linux chain: the REAL bootinit -> init -> services run as
//! host processes built with easyrt's base-linux backend, and the compositor's frame
//! is what we expose. This launcher does not exec the whole chain from Rust (that is
//! the server tests' job); instead it consumes the framebuffer the display path
//! produces and relays input back into easyos's input ring.
//!
//! Display: the compositor's composed frame reaches us through the host-fb sink (the
//! file the display stand-in "scans out" into, BGRX little-endian). We read it every
//! tick and blit only when it changes.
//!
//! Input: easyos's input ring is a fixed array of 64-byte slots,
//! `{ seq: u64 @0, etype: u32 @8, ecode: u32 @16, eval: u32 @24 }`, in Linux evdev
//! semantics (the exact layout the compositor drains). The launcher writes VNC input
//! straight into that layout. A host file stands in for the shared ring here; the
//! honest seam to close is an input-driver stand-in (symmetric to the host-fb sink)
//! that memcpys this file into the real memfd-backed ring the compositor maps.

use std::fs::{File, OpenOptions};
use std::os::unix::fs::FileExt;

use super::PlatformBackend;
use crate::fb::Framebuffer;
use crate::input::{self, InputEvent};

/// Slots in the easyos input-event ring (matches the compositor's MAX_INPUT_DEV).
const RING_SLOTS: usize = 8;
const SLOT_BYTES: usize = 64;

pub struct LinuxBackend {
    fb: Framebuffer,
    /// Where the easyos desktop chain writes its composed frame (host-fb sink, BGRX).
    fb_path: String,
    /// The input-event ring file: RING_SLOTS * SLOT_BYTES, easyos 64-byte slot layout.
    input_ring: Option<File>,
    /// Monotonic sequence stamped into each slot so the consumer sees a change.
    seq: u64,
    /// Next slot to write (round-robin across the 8 devices).
    next_slot: usize,
}

impl LinuxBackend {
    pub fn new(width: u16, height: u16, fb_path: &str, input_path: &str) -> LinuxBackend {
        let ring = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .open(input_path)
            .ok()
            .and_then(|f| {
                // Pre-size the ring so the layout is fixed and reads never short.
                if f.set_len((RING_SLOTS * SLOT_BYTES) as u64).is_ok() { Some(f) } else { None }
            });
        LinuxBackend {
            fb: Framebuffer::new(width, height),
            fb_path: fb_path.to_string(),
            input_ring: ring,
            seq: 0,
            next_slot: 0,
        }
    }

    /// Write one easyos input-ring slot in place: `{seq, etype, ecode, eval}` at
    /// `slot*64`, then bump `seq`. This is the exact wire layout the compositor reads.
    fn push_slot(&mut self, etype: u32, ecode: u32, eval: u32) {
        let f = match self.input_ring.as_ref() { Some(f) => f, None => return };
        self.seq = self.seq.wrapping_add(1);
        let mut slot = [0u8; SLOT_BYTES];
        slot[0..8].copy_from_slice(&self.seq.to_le_bytes());
        slot[8..12].copy_from_slice(&etype.to_le_bytes());
        slot[16..20].copy_from_slice(&ecode.to_le_bytes());
        slot[24..28].copy_from_slice(&eval.to_le_bytes());
        let off = (self.next_slot * SLOT_BYTES) as u64;
        let _ = f.write_at(&slot, off);
        self.next_slot = (self.next_slot + 1) % RING_SLOTS;
    }
}

impl PlatformBackend for LinuxBackend {
    fn name(&self) -> &'static str { "linux" }

    fn framebuffer(&mut self) -> &mut Framebuffer { &mut self.fb }

    fn send_input(&mut self, ev: &InputEvent) {
        match *ev {
            InputEvent::Pointer { x, y } => {
                // EV_ABS ABS_X / ABS_Y, same as the compositor's evdev loop expects.
                self.push_slot(input::EV_ABS, input::ABS_X, x as u32);
                self.push_slot(input::EV_ABS, input::ABS_Y, y as u32);
            }
            InputEvent::Button { btn, pressed } => {
                let code = input::rfb_button_to_evdev(btn);
                self.push_slot(input::EV_KEY, code, if pressed { 1 } else { 0 });
            }
            InputEvent::Key { keysym, pressed } => {
                if let Some(code) = input::keysym_to_evdev(keysym) {
                    self.push_slot(input::EV_KEY, code, if pressed { 1 } else { 0 });
                }
            }
        }
    }

    fn tick(&mut self) {
        // Pull the newest composed frame from the host-fb sink (BGRX little-endian)
        // and blit only when it changed, so a static desktop costs nothing.
        if let Ok(data) = std::fs::read(&self.fb_path) {
            let n = self.fb.px.len();
            if data.len() >= n * 4 {
                let mut frame = vec![0u32; n];
                for (i, p) in frame.iter_mut().enumerate() {
                    let o = i * 4;
                    let b = data[o] as u32;
                    let g = data[o + 1] as u32;
                    let r = data[o + 2] as u32;
                    let x = data[o + 3] as u32; // source X/alpha, preserved for exactness
                    *p = (x << 24) | (r << 16) | (g << 8) | b;
                }
                // Cheap change check: compare against the current buffer.
                if self.fb.px[..] != frame[..] {
                    self.fb.blit_rgba(&frame);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::InputEvent;

    #[test]
    fn input_ring_slot_layout() {
        let dir = std::env::temp_dir();
        let ring = dir.join(format!("easyos-ring-test-{}.bin", std::process::id()));
        let fb = dir.join("easyos-unused-fb.raw");
        let mut b = LinuxBackend::new(2, 2, fb.to_str().unwrap(), ring.to_str().unwrap());
        b.send_input(&InputEvent::Pointer { x: 7, y: 9 });
        b.send_input(&InputEvent::Key { keysym: 0x61, pressed: true }); // 'a' -> 30

        let data = std::fs::read(&ring).unwrap();
        assert_eq!(data.len(), RING_SLOTS * SLOT_BYTES);
        // slot0 = ABS_X=7
        let s0_seq = u64::from_le_bytes(data[0..8].try_into().unwrap());
        let s0_et = u32::from_le_bytes(data[8..12].try_into().unwrap());
        let s0_ec = u32::from_le_bytes(data[16..20].try_into().unwrap());
        let s0_ev = u32::from_le_bytes(data[24..28].try_into().unwrap());
        assert!(s0_seq >= 1);
        assert_eq!((s0_et, s0_ec, s0_ev), (input::EV_ABS, input::ABS_X, 7));
        // slot2 = EV_KEY 'a' pressed (we wrote ABS_X, ABS_Y, then the key).
        let s2_ec = u32::from_le_bytes(data[2 * SLOT_BYTES + 16..2 * SLOT_BYTES + 20].try_into().unwrap());
        let s2_ev = u32::from_le_bytes(data[2 * SLOT_BYTES + 24..2 * SLOT_BYTES + 28].try_into().unwrap());
        let s2_et = u32::from_le_bytes(data[2 * SLOT_BYTES + 8..2 * SLOT_BYTES + 12].try_into().unwrap());
        assert_eq!((s2_et, s2_ec, s2_ev), (input::EV_KEY, 30, 1));
        let _ = std::fs::remove_file(&ring);
    }
}
