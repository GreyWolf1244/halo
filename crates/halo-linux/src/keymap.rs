//! Pure key helpers shared by the X11 and portal backends (unit-tested anywhere):
//! Windows virtual-key codes (what Halo stores in settings) <-> Linux evdev codes
//! (X11 keycode = evdev + 8), Unicode -> X keysyms, and the portal hold/tap
//! state machine.

use halo_win::HotkeyEvent;
use std::time::{Duration, Instant};

/// (Windows VK, evdev code). Layout independent: physical keys.
const VK_EVDEV: &[(u32, u32)] = &[
    (0x08, 14),  // Backspace
    (0x09, 15),  // Tab
    (0x0D, 28),  // Enter
    (0x13, 119), // Pause
    (0x14, 58),  // Caps Lock
    (0x1B, 1),   // Esc
    (0x20, 57),  // Space
    (0x21, 104), // Page Up
    (0x22, 109), // Page Down
    (0x23, 107), // End
    (0x24, 102), // Home
    (0x25, 105), // Left
    (0x26, 103), // Up
    (0x27, 106), // Right
    (0x28, 108), // Down
    (0x2C, 99),  // Print Screen
    (0x2D, 110), // Insert
    (0x2E, 111), // Delete
    (0x5B, 125), // Left Win / Super
    (0x5C, 126), // Right Win / Super
    (0x5D, 127), // Menu
    (0x90, 69),  // Num Lock
    (0x91, 70),  // Scroll Lock
    (0xA0, 42),  // Left Shift
    (0xA1, 54),  // Right Shift
    (0xA2, 29),  // Left Ctrl
    (0xA3, 97),  // Right Ctrl
    (0xA4, 56),  // Left Alt
    (0xA5, 100), // Right Alt
    (0x10, 42),  // Shift (generic -> left)
    (0x11, 29),  // Ctrl
    (0x12, 56),  // Alt
    (0xC0, 41),  // `
    (0xBD, 12),  // -
    (0xBB, 13),  // =
    (0xDB, 26),  // [
    (0xDD, 27),  // ]
    (0xDC, 43),  // backslash
    (0xBA, 39),  // ;
    (0xDE, 40),  // '
    (0xBC, 51),  // ,
    (0xBE, 52),  // .
    (0xBF, 53),  // /
    (0xAD, 113), // Mute
    (0xB3, 164), // Play/Pause
    (0x60, 82),
    (0x61, 79),
    (0x62, 80),
    (0x63, 81),
    (0x64, 75),
    (0x65, 76),
    (0x66, 77),
    (0x67, 71),
    (0x68, 72),
    (0x69, 73), // Num 0-9
];

const LETTERS: [u32; 26] = [30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45, 21, 44];

pub fn vk_to_evdev(vk: u32) -> Option<u32> {
    match vk {
        0x41..=0x5A => Some(LETTERS[(vk - 0x41) as usize]),
        0x31..=0x39 => Some(vk - 0x31 + 2),
        0x30 => Some(11),
        0x70..=0x79 => Some(vk - 0x70 + 59), // F1-F10
        0x7A => Some(87),
        0x7B => Some(88),
        0x7C..=0x87 => Some(vk - 0x7C + 183), // F13-F24
        _ => VK_EVDEV.iter().find(|(v, _)| *v == vk).map(|(_, e)| *e),
    }
}

pub fn evdev_to_vk(code: u32) -> Option<u32> {
    if let Some(i) = LETTERS.iter().position(|&c| c == code) {
        return Some(0x41 + i as u32);
    }
    match code {
        2..=10 => return Some(0x31 + code - 2),
        11 => return Some(0x30),
        59..=68 => return Some(0x70 + code - 59),
        87 => return Some(0x7A),
        88 => return Some(0x7B),
        183..=194 => return Some(0x7C + code - 183),
        _ => {}
    }
    // Prefer the left/right specific VKs over the generic ones (listed later).
    VK_EVDEV.iter().find(|(_, e)| *e == code).map(|(v, _)| *v)
}

pub fn x_keycode(vk: u32) -> Option<u8> {
    vk_to_evdev(vk).and_then(|e| u8::try_from(e + 8).ok())
}

pub fn vk_from_x_keycode(kc: u8) -> Option<u32> {
    (kc as u32).checked_sub(8).and_then(evdev_to_vk)
}

/// X keycodes of the modifier keys (Shift, Ctrl, Alt, Super, both sides).
pub const MODIFIER_KEYCODES: [u8; 8] = [50, 62, 37, 105, 64, 108, 133, 134];

pub const XK_RETURN: u32 = 0xff0d;
pub const XK_TAB: u32 = 0xff09;
pub const XK_SHIFT_L: u32 = 0xffe1;
pub const XK_CONTROL_L: u32 = 0xffe3;
pub const XK_V: u32 = 0x76;

/// The X keysym that types `c`.
pub fn char_keysym(c: char) -> u32 {
    let cp = c as u32;
    match c {
        '\n' | '\r' => XK_RETURN,
        '\t' => XK_TAB,
        _ if (0x20..=0x7e).contains(&cp) || (0xa0..=0xff).contains(&cp) => cp,
        _ => 0x0100_0000 | cp,
    }
}

/// Hold-to-talk on top of the GlobalShortcuts portal.
///
/// Portals deliver `Activated` on press and (usually) `Deactivated` on release.
/// Some desktops never send the release, some repeat `Activated` while the key
/// is held. This turns whatever arrives into the Down/Up events the pipeline
/// expects, falling back to tap-to-start / tap-to-stop when releases don't come.
#[derive(Debug, Default)]
pub struct PortalKeys {
    down: bool,
    seen_release: bool,
    last_activated: Option<Instant>,
}

/// Activations closer together than this are key auto-repeat, not a new press.
pub const REPEAT_WINDOW: Duration = Duration::from_millis(250);

impl PortalKeys {
    pub fn activated(&mut self, now: Instant) -> Vec<HotkeyEvent> {
        let repeat = self.last_activated.map(|t| now.duration_since(t) < REPEAT_WINDOW).unwrap_or(false);
        self.last_activated = Some(now);
        if repeat && self.down {
            return vec![];
        }
        if !self.down {
            self.down = true;
            return vec![HotkeyEvent::Down];
        }
        if self.seen_release {
            // Held and the desktop re-sent Activated: ignore.
            return vec![];
        }
        // Pressed again without a release in between: this desktop doesn't send
        // releases. Treat this press as the stop. Up stops a hold; Down stops a
        // toggle / hands-free session. The pipeline ignores whichever doesn't apply.
        self.down = false;
        vec![HotkeyEvent::Up, HotkeyEvent::Down, HotkeyEvent::Up]
    }

    pub fn deactivated(&mut self) -> Vec<HotkeyEvent> {
        self.seen_release = true;
        if self.down {
            self.down = false;
            vec![HotkeyEvent::Up]
        } else {
            vec![]
        }
    }

    /// True once the desktop has shown it reports key releases.
    pub fn releases_work(&self) -> bool {
        self.seen_release
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn right_alt_and_letters_round_trip() {
        assert_eq!(x_keycode(0xA5), Some(108));
        assert_eq!(vk_from_x_keycode(108), Some(0xA5));
        assert_eq!(x_keycode(0x41), Some(38)); // A
        assert_eq!(vk_from_x_keycode(55), Some(0x56)); // V
        assert_eq!(x_keycode(0x78), Some(75)); // F9
        assert_eq!(vk_from_x_keycode(75), Some(0x78));
        assert_eq!(vk_from_x_keycode(50), Some(0xA0)); // left shift, not generic
        assert_eq!(x_keycode(0x7B), Some(96)); // F12
        for vk in [0x08u32, 0x14, 0x20, 0x31, 0x39, 0x30, 0x5A, 0xA2, 0xA3, 0x5B, 0xC0, 0x7C, 0x87] {
            assert_eq!(x_keycode(vk).and_then(vk_from_x_keycode), Some(vk), "vk {vk:#x}");
        }
    }

    #[test]
    fn keysyms() {
        assert_eq!(char_keysym('a'), 0x61);
        assert_eq!(char_keysym('é'), 0xe9);
        assert_eq!(char_keysym('—'), 0x0100_2014);
        assert_eq!(char_keysym('\n'), XK_RETURN);
    }

    #[test]
    fn portal_hold_with_releases() {
        let mut k = PortalKeys::default();
        let t = Instant::now();
        assert_eq!(k.activated(t), vec![HotkeyEvent::Down]);
        assert_eq!(k.activated(t + Duration::from_millis(30)), vec![]); // auto-repeat
        assert_eq!(k.deactivated(), vec![HotkeyEvent::Up]);
        assert!(k.releases_work());
        assert_eq!(k.activated(t + Duration::from_secs(3)), vec![HotkeyEvent::Down]);
        assert_eq!(k.activated(t + Duration::from_secs(4)), vec![]); // held, re-sent
        assert_eq!(k.deactivated(), vec![HotkeyEvent::Up]);
    }

    #[test]
    fn portal_without_releases_becomes_tap_toggle() {
        let mut k = PortalKeys::default();
        let t = Instant::now();
        assert_eq!(k.activated(t), vec![HotkeyEvent::Down]);
        assert_eq!(k.activated(t + Duration::from_secs(3)), vec![HotkeyEvent::Up, HotkeyEvent::Down, HotkeyEvent::Up]);
        assert_eq!(k.activated(t + Duration::from_secs(6)), vec![HotkeyEvent::Down]);
        assert!(!k.releases_work());
    }
}
