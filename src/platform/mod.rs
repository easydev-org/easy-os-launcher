//! Per-OS base backends. Each backend boots easyos on a host platform and produces
//! two things the launcher needs: a [`Framebuffer`] to expose over VNC, and a sink
//! for [`InputEvent`]s injected back into easyos.
//!
//! `Linux` is implemented (it drives the base-linux easyos chain — the services as
//! host processes — and feeds the shared framebuffer). Windows/macOS/Android are
//! declared as explicit seams: same trait, so the RFB/VNC layer is identical across
//! platforms and only the host-facility glue differs.

use crate::fb::Framebuffer;
use crate::input::InputEvent;

/// A host-platform easyos backend.
pub trait PlatformBackend {
    /// Human name (for logs/the RFB desktop name).
    fn name(&self) -> &'static str;
    /// The current framebuffer to expose. The VNC server polls this each frame.
    fn framebuffer(&mut self) -> &mut Framebuffer;
    /// Inject input received from a VNC client into easyos.
    fn send_input(&mut self, ev: &InputEvent);
    /// Advance one step (pump easyos, refresh the framebuffer). Called in the loop.
    fn tick(&mut self);
}

// The Linux backend relies on unix file APIs (pwrite into the input ring), so it is
// only compiled on unix hosts. Windows/macOS/Android seams are always present.
#[cfg(unix)]
pub mod linux;
pub mod macos;
pub mod windows;
pub mod android;

/// Which host we're on, as a runtime tag.
pub fn current_platform() -> &'static str {
    if cfg!(target_os = "linux") { "linux" }
    else if cfg!(target_os = "macos") { "macos" }
    else if cfg!(target_os = "windows") { "windows" }
    else if cfg!(target_os = "android") { "android" }
    else { "unknown" }
}
