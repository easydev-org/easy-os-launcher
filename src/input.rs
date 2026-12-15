//! Normalized input events produced by the RFB server from the client's
//! PointerEvent / KeyEvent messages, and consumed by the platform backend which
//! injects them into easyos's input ring.
//!
//! easyos's input ring is the SAME format the virtio-input driver fills on the
//! microkernel and the compositor drains on base-linux: a fixed number of 64-byte
//! slots, each `{ seq: u64 @0, etype: u32 @8, ecode: u32 @16, eval: u32 @24 }`.
//! Semantics follow Linux evdev: `etype` is EV_ABS(3) for pointer x/y, EV_KEY(1)
//! for buttons (BTN_LEFT=0x110) and keycodes. So the launcher translates VNC
//! pointer/keysym into evdev and writes these slots verbatim.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputEvent {
    /// Absolute pointer position in framebuffer pixels.
    Pointer { x: u16, y: u16 },
    /// A mouse button changed. `btn` = 1 left, 2 middle, 3 right (RFB numbering).
    Button { btn: u8, pressed: bool },
    /// An X11 keysym with press/release.
    Key { keysym: u32, pressed: bool },
}

// Linux evdev constants — the vocabulary the compositor's input loop speaks.
pub const EV_KEY: u32 = 1;
pub const EV_ABS: u32 = 3;
pub const ABS_X: u32 = 0;
pub const ABS_Y: u32 = 1;
pub const BTN_LEFT: u32 = 0x110;

/// RFB button number (1=left,2=middle,3=right) -> Linux BTN_* keycode. VNC's
/// wheel buttons (4/5) map to BTN_LEFT-equivalent scroll codes; we keep 4/5 as
/// BTN_SIDE/BTN_EXTRA so the compositor at least sees the event.
pub fn rfb_button_to_evdev(btn: u8) -> u32 {
    match btn {
        1 => 0x110, // BTN_LEFT
        2 => 0x112, // BTN_MIDDLE
        3 => 0x111, // BTN_RIGHT
        4 => 0x113, // BTN_SIDE  (wheel up in VNC)
        5 => 0x114, // BTN_EXTRA (wheel down in VNC)
        _ => 0x110,
    }
}

/// Map an X11 keysym to a Linux evdev keycode. Covers printable ASCII (the common
/// case: keysym == ASCII code) plus the editing/navigation keys a desktop needs.
/// Unknown keysyms return `None` so the caller drops them rather than inventing a
/// keystroke.
pub fn keysym_to_evdev(keysym: u32) -> Option<u32> {
    // Printable ASCII: keysym == the character's code point, and evdev keycodes for
    // a US layout are well-defined. Use the standard evdev table for letters/digits.
    let kc = match keysym {
        // letters a..z: evdev 30,48,46,32,18,33,34,35,23,36,37,38,50,49,24,25,16,19,31,20,22,47,17,45,21,44
        0x61 => 30, 0x62 => 48, 0x63 => 46, 0x64 => 32, 0x65 => 18, 0x66 => 33,
        0x67 => 34, 0x68 => 35, 0x69 => 23, 0x6a => 36, 0x6b => 37, 0x6c => 38,
        0x6d => 50, 0x6e => 49, 0x6f => 24, 0x70 => 25, 0x71 => 16, 0x72 => 19,
        0x73 => 31, 0x74 => 20, 0x75 => 22, 0x76 => 47, 0x77 => 17, 0x78 => 45,
        0x79 => 21, 0x7a => 44,
        // digits 0..9: evdev 11,2,3,4,5,6,7,8,9,10
        0x30 => 11, 0x31 => 2, 0x32 => 3, 0x33 => 4, 0x34 => 5,
        0x35 => 6, 0x36 => 7, 0x37 => 8, 0x38 => 9, 0x39 => 10,
        // whitespace / editing
        0x20 => 57,    // space
        0xff0d => 28,  // Return
        0xff09 => 15,  // Tab
        0xff08 => 14,  // BackSpace
        0xff1b => 1,   // Escape
        0xffff => 111, // Delete
        // navigation
        0xff51 => 105, // Left
        0xff52 => 103, // Up
        0xff53 => 106, // Right
        0xff54 => 108, // Down
        0xff50 => 102, // Home
        0xff57 => 107, // End
        0xff55 => 104, // Prior/PageUp
        0xff56 => 109, // Next/PageDown
        // punctuation (US)
        0x2e => 52, 0x2c => 51, 0x2f => 53, 0x3b => 39, 0x27 => 40, 0x5b => 26,
        0x5d => 27, 0x5c => 43, 0x2d => 12, 0x3d => 13, 0x60 => 41,
        // modifiers (keysyms for Shift/Ctrl/Alt/Meta, left variants)
        0xffe1 => 42, 0xffe2 => 54, 0xffe3 => 29, 0xffe4 => 97, 0xffe9 => 56, 0xffea => 100,
        _ => return None,
    };
    Some(kc)
}

/// Translate an RFB pointer message (button mask + x + y) into the events that
/// changed since the previous mask. `prev` is the last mask seen (caller-owned).
pub fn pointer_events(prev: &mut u8, mask: u8, x: u16, y: u16) -> Vec<InputEvent> {
    let mut ev = vec![InputEvent::Pointer { x, y }];
    for bit in 0..5u8 {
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

    #[test]
    fn keysym_maps_letters_and_return() {
        assert_eq!(keysym_to_evdev(0x61), Some(30)); // 'a'
        assert_eq!(keysym_to_evdev(0x7a), Some(44)); // 'z'
        assert_eq!(keysym_to_evdev(0xff0d), Some(28)); // Return
        assert_eq!(keysym_to_evdev(0x1), None); // unknown -> dropped
    }

    #[test]
    fn button_maps_to_evdev() {
        assert_eq!(rfb_button_to_evdev(1), BTN_LEFT);
        assert_eq!(rfb_button_to_evdev(3), 0x111);
    }
}
