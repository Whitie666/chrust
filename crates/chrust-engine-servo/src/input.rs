//! Turns native window input into Servo input events.

use chrust_engine::{KeyChord, key_from_windows_vk};
use chrust_native_view::{Button, Input, Mods};
use keyboard_types::KeyboardEvent as KeyEvent;
use servo::{
    Code, DevicePoint, InputEvent, Key, KeyState, KeyboardEvent, Location, Modifiers, MouseButton,
    MouseButtonAction, MouseButtonEvent, MouseLeftViewportEvent, MouseMoveEvent, NamedKey,
    WebViewPoint, WheelDelta, WheelEvent, WheelMode,
};

/// The shell shortcut a key press makes, if any.
pub(crate) fn chord(vk: i32, mods: Mods) -> Option<KeyChord> {
    Some(KeyChord {
        key: key_from_windows_vk(vk)?,
        primary: mods.ctrl,
        shift: mods.shift,
        alt: mods.alt,
    })
}

fn modifiers(m: Mods) -> Modifiers {
    let mut out = Modifiers::empty();
    out.set(Modifiers::SHIFT, m.shift);
    out.set(Modifiers::CONTROL, m.ctrl);
    out.set(Modifiers::ALT, m.alt);
    out.set(Modifiers::META, m.meta);
    out
}

fn point(x: f32, y: f32) -> WebViewPoint {
    WebViewPoint::Device(DevicePoint::new(x, y))
}

fn key_event(state: KeyState, key: Key, code: Code, mods: Mods, repeat: bool) -> InputEvent {
    InputEvent::Keyboard(KeyboardEvent::new(KeyEvent {
        state,
        key,
        code,
        location: Location::Standard,
        modifiers: modifiers(mods),
        repeat,
        is_composing: false,
    }))
}

/// Keys that produce no character, by Windows virtual-key code.
fn named(vk: i32) -> Option<(NamedKey, Code)> {
    Some(match vk {
        0x08 => (NamedKey::Backspace, Code::Backspace),
        0x09 => (NamedKey::Tab, Code::Tab),
        0x0D => (NamedKey::Enter, Code::Enter),
        0x10 => (NamedKey::Shift, Code::ShiftLeft),
        0x11 => (NamedKey::Control, Code::ControlLeft),
        0x12 => (NamedKey::Alt, Code::AltLeft),
        0x1B => (NamedKey::Escape, Code::Escape),
        0x21 => (NamedKey::PageUp, Code::PageUp),
        0x22 => (NamedKey::PageDown, Code::PageDown),
        0x23 => (NamedKey::End, Code::End),
        0x24 => (NamedKey::Home, Code::Home),
        0x25 => (NamedKey::ArrowLeft, Code::ArrowLeft),
        0x26 => (NamedKey::ArrowUp, Code::ArrowUp),
        0x27 => (NamedKey::ArrowRight, Code::ArrowRight),
        0x28 => (NamedKey::ArrowDown, Code::ArrowDown),
        0x2D => (NamedKey::Insert, Code::Insert),
        0x2E => (NamedKey::Delete, Code::Delete),
        0x70 => (NamedKey::F1, Code::F1),
        0x71 => (NamedKey::F2, Code::F2),
        0x72 => (NamedKey::F3, Code::F3),
        0x73 => (NamedKey::F4, Code::F4),
        0x74 => (NamedKey::F5, Code::F5),
        0x75 => (NamedKey::F6, Code::F6),
        0x76 => (NamedKey::F7, Code::F7),
        0x77 => (NamedKey::F8, Code::F8),
        0x78 => (NamedKey::F9, Code::F9),
        0x79 => (NamedKey::F10, Code::F10),
        0x7A => (NamedKey::F11, Code::F11),
        0x7B => (NamedKey::F12, Code::F12),
        _ => return None,
    })
}

/// Servo events for one piece of native input. Typed text arrives as
/// `Input::Char` and becomes a key press with that character; letter keys
/// themselves are only sent while Ctrl or Alt is held (for shortcuts such as
/// Ctrl+C), since otherwise the character follows.
pub(crate) fn to_servo(input: &Input) -> Vec<InputEvent> {
    match *input {
        Input::MouseMove { x, y } => {
            vec![InputEvent::MouseMove(MouseMoveEvent::new(point(x, y)))]
        }
        Input::MouseButton { button, down, x, y } => {
            let button = match button {
                Button::Left => MouseButton::Primary,
                Button::Middle => MouseButton::Auxiliary,
                Button::Right => MouseButton::Secondary,
                Button::Back => MouseButton::Back,
                Button::Forward => MouseButton::Forward,
            };
            let action = if down {
                MouseButtonAction::Down
            } else {
                MouseButtonAction::Up
            };
            vec![InputEvent::MouseButton(MouseButtonEvent::new(
                action,
                button,
                point(x, y),
            ))]
        }
        Input::Wheel { dx, dy, x, y } => vec![InputEvent::Wheel(WheelEvent::new(
            // Servo's positive deltas reveal content above and to the left.
            WheelDelta {
                x: -f64::from(dx),
                y: -f64::from(dy),
                z: 0.0,
                mode: WheelMode::DeltaPixel,
            },
            point(x, y),
            Modifiers::empty(),
        ))],
        Input::MouseLeft => vec![InputEvent::MouseLeftViewport(
            MouseLeftViewportEvent::default(),
        )],
        Input::Key {
            vk,
            down,
            repeat,
            mods,
        } => {
            let state = if down { KeyState::Down } else { KeyState::Up };
            if let Some((key, code)) = named(vk) {
                return vec![key_event(state, Key::Named(key), code, mods, repeat)];
            }
            let is_letter_or_digit = matches!(vk, 0x30..=0x39 | 0x41..=0x5A);
            if is_letter_or_digit && (mods.ctrl || mods.alt) {
                let ch = char::from(u8::try_from(vk).unwrap_or(b'?')).to_ascii_lowercase();
                return vec![key_event(
                    state,
                    Key::Character(ch.to_string()),
                    Code::Unidentified,
                    mods,
                    repeat,
                )];
            }
            Vec::new()
        }
        Input::Char { ch, mods } => {
            if mods.ctrl && !mods.alt {
                return Vec::new(); // sent as a key above
            }
            let key = || Key::Character(ch.to_string());
            vec![
                key_event(KeyState::Down, key(), Code::Unidentified, mods, false),
                key_event(KeyState::Up, key(), Code::Unidentified, mods, false),
            ]
        }
        Input::Focus(_) | Input::Repaint => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_sends_one_press_per_character() {
        let events = to_servo(&Input::Char {
            ch: 'é',
            mods: Mods::default(),
        });
        assert_eq!(events.len(), 2);
        // A plain letter key is left to its character.
        let key = Input::Key {
            vk: 0x45,
            down: true,
            repeat: false,
            mods: Mods::default(),
        };
        assert!(to_servo(&key).is_empty());
    }

    #[test]
    fn control_letters_and_named_keys_go_through() {
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        let copy = Input::Key {
            vk: 0x43,
            down: true,
            repeat: false,
            mods: ctrl,
        };
        assert_eq!(to_servo(&copy).len(), 1);
        let enter = Input::Key {
            vk: 0x0D,
            down: true,
            repeat: false,
            mods: Mods::default(),
        };
        assert_eq!(to_servo(&enter).len(), 1);
    }

    #[test]
    fn shortcuts_use_ctrl_as_primary() {
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        let chord = chord(0x54, ctrl).unwrap();
        assert_eq!(chord, "Ctrl+T".parse().unwrap());
    }
}
