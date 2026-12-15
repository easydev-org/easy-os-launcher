//! Linux base backend.
//!
//! Drives the easyos base-linux chain: the REAL bootinit -> init -> services run as
//! host processes built with easyrt's base-linux backend, and the compositor's frame
//! is what we expose. In this launcher binary we don't exec the whole chain from Rust
//! (that lives in the easy-os-servers tests); instead the launcher consumes the
//! compositor's framebuffer file (the host-fb sink, `fb.raw`) which the desktop chain
//! writes on every page-flip — and forwards input back into easyos's input ring file.
//!
//! This is the honest seam: easyos's *display* reaches the launcher as a framebuffer
//! the host produced; the launcher's job is to relay it over VNC and relay input back.

use std::fs::OpenOptions;
use std::io::Write;
use super::PlatformBackend;
use crate::fb::Framebuffer;
use crate::input::InputEvent;

pub struct LinuxBackend {
    fb: Framebuffer,
    /// Where the easyos desktop chain writes its composed frame (host-fb sink).
    fb_path: String,
    /// Where we append input events for easyos's input driver to consume.
    input_path: String,
}

impl LinuxBackend {
    pub fn new(width: u16, height: u16, fb_path: &str, input_path: &str) -> LinuxBackend {
        LinuxBackend {
            fb: Framebuffer::new(width, height),
            fb_path: fb_path.to_string(),
            input_path: input_path.to_string(),
        }
    }
}

impl PlatformBackend for LinuxBackend {
    fn name(&self) -> &'static str { "linux" }

    fn framebuffer(&mut self) -> &mut Framebuffer { &mut self.fb }

    fn send_input(&mut self, ev: &InputEvent) {
        // Append a compact line to the input ring file; the easyos input driver (or a
        // test) reads it. Format: "P x y" | "B n down" | "K keysym down".
        let line = match *ev {
            InputEvent::Pointer { x, y } => format!("P {} {}\n", x, y),
            InputEvent::Button { btn, pressed } => format!("B {} {}\n", btn, pressed as u8),
            InputEvent::Key { keysym, pressed } => format!("K {} {}\n", keysym, pressed as u8),
        };
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&self.input_path) {
            let _ = f.write_all(line.as_bytes());
        }
    }

    fn tick(&mut self) {
        // Pull the newest composed frame from the host-fb sink file (RGBA 0x00RRGGBB).
        if let Ok(data) = std::fs::read(&self.fb_path) {
            let need = self.fb.px.len() * 4;
            if data.len() >= need {
                let mut frame = vec![0u32; self.fb.px.len()];
                for (i, p) in frame.iter_mut().enumerate() {
                    let o = i * 4;
                    // The sink writes BGRX; convert to 0x00RRGGBB.
                    let b = data[o] as u32;
                    let g = data[o + 1] as u32;
                    let r = data[o + 2] as u32;
                    *p = (r << 16) | (g << 8) | b;
                }
                // Only blit if changed (cheap: compare first + a stride sample).
                if self.fb.px[..] != frame[..] { self.fb.blit_rgba(&frame); }
            }
        }
    }
}
