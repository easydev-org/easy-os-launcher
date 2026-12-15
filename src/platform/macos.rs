//! macOS base backend — DECLARED SEAM (same shape as Windows).
//! A macOS host would boot easyos's base chain as macOS processes (easyrt macos
//! backend) and hand the framebuffer/input here. Not built on Linux.

use super::PlatformBackend;
use crate::fb::Framebuffer;
use crate::input::InputEvent;

pub struct MacosBackend {
    fb: Framebuffer,
}

impl MacosBackend {
    pub fn new(width: u16, height: u16) -> MacosBackend {
        MacosBackend { fb: Framebuffer::new(width, height) }
    }
}

impl PlatformBackend for MacosBackend {
    fn name(&self) -> &'static str { "macos" }
    fn framebuffer(&mut self) -> &mut Framebuffer { &mut self.fb }
    fn send_input(&mut self, _ev: &InputEvent) { /* TODO(macos) */ }
    fn tick(&mut self) { /* TODO(macos) */ }
}
