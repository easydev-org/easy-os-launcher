//! Android base backend — DECLARED SEAM.
//! On Android the "host" is the app process; easyos's base chain would run inside it
//! (easyrt android backend) and the framebuffer handed to an ANativeWindow/Surface.
//! The VNC layer would still work over the loopback for in-app viewing.

use super::PlatformBackend;
use crate::fb::Framebuffer;
use crate::input::InputEvent;

pub struct AndroidBackend {
    fb: Framebuffer,
}

impl AndroidBackend {
    pub fn new(width: u16, height: u16) -> AndroidBackend {
        AndroidBackend { fb: Framebuffer::new(width, height) }
    }
}

impl PlatformBackend for AndroidBackend {
    fn name(&self) -> &'static str { "android" }
    fn framebuffer(&mut self) -> &mut Framebuffer { &mut self.fb }
    fn send_input(&mut self, _ev: &InputEvent) { /* TODO(android) */ }
    fn tick(&mut self) { /* TODO(android) */ }
}
