//! Converts CEF key events into engine-neutral key chords.

use cef::{KeyEvent, KeyEventType};
use chrust_engine::{Key, KeyChord};

// cef_event_flags_t values.
const SHIFT: u32 = 1 << 1;
const CONTROL: u32 = 1 << 2;
const ALT: u32 = 1 << 3;
const COMMAND: u32 = 1 << 7;

/// Returns the chord for a key-down event, or `None` for other events and
/// keys Chrust never binds.
pub(crate) fn chord_from_event(event: &KeyEvent) -> Option<KeyChord> {
    if event.type_ != KeyEventType::RAWKEYDOWN {
        return None;
    }
    let key = key_from_windows_code(event.windows_key_code)?;
    let primary_flag = if cfg!(target_os = "macos") {
        COMMAND
    } else {
        CONTROL
    };
    Some(KeyChord {
        key,
        primary: event.modifiers & primary_flag != 0,
        shift: event.modifiers & SHIFT != 0,
        alt: event.modifiers & ALT != 0,
    })
}

/// Maps a Windows virtual-key code (CEF uses these on every platform).
pub(crate) fn key_from_windows_code(code: i32) -> Option<Key> {
    chrust_engine::key_from_windows_vk(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_virtual_keys() {
        assert_eq!(key_from_windows_code(0x54), Some(Key::Char('T')));
        assert_eq!(key_from_windows_code(0x31), Some(Key::Char('1')));
        assert_eq!(key_from_windows_code(0x74), Some(Key::F(5)));
        assert_eq!(key_from_windows_code(0x87), Some(Key::F(24)));
        assert_eq!(key_from_windows_code(0x25), Some(Key::Left));
        assert_eq!(
            key_from_windows_code(0x10),
            None,
            "Shift alone is not a key"
        );
    }
}
