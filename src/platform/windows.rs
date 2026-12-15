//! Windows base backend — DECLARED SEAM.
//!
//! Same [`PlatformBackend`] trait as Linux; a Windows host would boot easyos's base
//! chain (services as Windows processes via easyrt's future win backend) and hand
//! the framebuffer/input to this backend. Not implemented on a Linux build, so the
//! launcher reports it as unavailable rather than silently doing nothing.

use super::PlatformBackend;
use crate::fb::Framebuffer;
use crate::input::InputEvent;

pub struct WindowsBackend {
    fb: Framebuffer,
}

impl WindowsBackend {
    pub fn new(width: u16, height: u16) -> WindowsBackend {
        WindowsBackend { fb: Framebuffer::new(width, height) }
    }
}

impl PlatformBackend for WindowsBackend {
    fn name(&self) -> &'static str { "windows" }
    fn framebuffer(&mut self) -> &mut Framebuffer { &mut self.fb }
    fn send_input(&mut self, _ev: &InputEvent) {
        // TODO(windows): inject into the easyos base chain running as Windows processes.
    }
    fn tick(&mut self) {
        // TODO(windows): pull the composed frame from the Windows host-fb backend.
    }
}
