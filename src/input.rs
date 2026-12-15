//! Normalized input events produced by the RFB server from the client's
//! PointerEvent / KeyEvent messages, and consumed by the platform backend which
//! injects them into easyos's input ring (the same 64-byte-per-device event slots
//! the virtio-input driver fills on the microkernel).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputEvent {
    /// Absolute pointer position in framebuffer pixels.
    Pointer { x: u16, y: u16 },
    /// A mouse button changed. `btn` = 1 left, 2 middle, 3 right (RFB numbering).
    Button { btn: u8, pressed: bool },
    /// An X11 keysym with press/release.
    Key { keysym: u32, pressed: bool },
}

/// Translate an RFB pointer message (button mask + x + y) into the events that
/// changed since the previous mask. `prev` is the last mask seen (caller-owned).
pub fn pointer_events(prev: &mut u8, mask: u8, x: u16, y: u16) -> Vec<InputEvent> {
    let mut ev = vec![InputEvent::Pointer { x, y }];
    for bit in 0..3u8 {
        let b = 1u8 << bit;
        let was = *prev & b != 0;
        let now = mask & b != 0;
        if was != now {
            ev.push(InputEvent::Button { btn: bit + 1, pressed: now });
        }
    }
    *prev = mask;
    ev
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn button_changes_detected() {
        let mut prev = 0u8;
        let e = pointer_events(&mut prev, 0b001, 10, 20);
        assert!(e.iter().any(|x| matches!(x, InputEvent::Button { btn: 1, pressed: true })));
        let e2 = pointer_events(&mut prev, 0b000, 11, 21);
        assert!(e2.iter().any(|x| matches!(x, InputEvent::Button { btn: 1, pressed: false })));
        assert!(e2.iter().any(|x| matches!(x, InputEvent::Pointer { x: 11, y: 21 })));
    }
}
