//! Engine-neutral key chords used for browser shortcuts.

use std::fmt;
use std::str::FromStr;

/// A key, without modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    /// A letter (always upper case) or a digit.
    Char(char),
    /// F1 to F24.
    F(u8),
    Tab,
    Enter,
    Escape,
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

/// A key plus the modifiers held with it.
///
/// `primary` is Ctrl on Windows and Linux and Cmd on macOS, so one binding
/// such as `Primary+T` works everywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyChord {
    pub key: Key,
    pub primary: bool,
    pub shift: bool,
    pub alt: bool,
}

impl KeyChord {
    pub const fn new(key: Key) -> Self {
        Self {
            key,
            primary: false,
            shift: false,
            alt: false,
        }
    }

    pub const fn primary(mut self) -> Self {
        self.primary = true;
        self
    }

    pub const fn shift(mut self) -> Self {
        self.shift = true;
        self
    }

    pub const fn alt(mut self) -> Self {
        self.alt = true;
        self
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.primary {
            f.write_str(if cfg!(target_os = "macos") {
                "Cmd+"
            } else {
                "Ctrl+"
            })?;
        }
        if self.alt {
            f.write_str("Alt+")?;
        }
        if self.shift {
            f.write_str("Shift+")?;
        }
        match self.key {
            Key::Char(c) => write!(f, "{c}"),
            Key::F(n) => write!(f, "F{n}"),
            other => write!(f, "{other:?}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid key chord {0:?}")]
pub struct ParseKeyChordError(pub String);

impl FromStr for KeyChord {
    type Err = ParseKeyChordError;

    /// Parses chords such as `Ctrl+T`, `Primary+Shift+Tab`, `Alt+Left` or
    /// `F5`. Matching is case-insensitive; `Ctrl`, `Cmd`, `Meta` and
    /// `Primary` all mean the platform's primary modifier.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || ParseKeyChordError(s.to_owned());
        let mut parts: Vec<&str> = s.split('+').map(str::trim).collect();
        let key_part = parts.pop().filter(|p| !p.is_empty()).ok_or_else(err)?;
        let mut chord = KeyChord::new(parse_key(key_part).ok_or_else(err)?);
        for modifier in parts {
            match modifier.to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "cmd" | "command" | "meta" | "super" | "primary" => {
                    chord.primary = true;
                }
                "shift" => chord.shift = true,
                "alt" | "option" => chord.alt = true,
                _ => return Err(err()),
            }
        }
        Ok(chord)
    }
}

fn parse_key(s: &str) -> Option<Key> {
    let lower = s.to_ascii_lowercase();
    let key = match lower.as_str() {
        "tab" => Key::Tab,
        "enter" | "return" => Key::Enter,
        "esc" | "escape" => Key::Escape,
        "left" => Key::Left,
        "right" => Key::Right,
        "up" => Key::Up,
        "down" => Key::Down,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "home" => Key::Home,
        "end" => Key::End,
        _ => {
            let mut chars = s.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if c.is_ascii_alphanumeric() => Key::Char(c.to_ascii_uppercase()),
                (Some('f' | 'F'), Some(_)) => {
                    let n: u8 = s[1..].parse().ok()?;
                    if !(1..=24).contains(&n) {
                        return None;
                    }
                    Key::F(n)
                }
                _ => return None,
            }
        }
    };
    Some(key)
}

/// Maps a Windows virtual-key code to a key Chrust can bind. Chromium uses
/// these codes on every platform, and so do native windows on Windows.
pub fn key_from_windows_vk(code: i32) -> Option<Key> {
    let key = match code {
        0x09 => Key::Tab,
        0x0D => Key::Enter,
        0x1B => Key::Escape,
        0x21 => Key::PageUp,
        0x22 => Key::PageDown,
        0x23 => Key::End,
        0x24 => Key::Home,
        0x25 => Key::Left,
        0x26 => Key::Up,
        0x27 => Key::Right,
        0x28 => Key::Down,
        0x30..=0x39 | 0x41..=0x5A => Key::Char(char::from(u8::try_from(code).ok()?)),
        0x70..=0x87 => Key::F(u8::try_from(code - 0x6F).ok()?),
        _ => return None,
    };
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_chords() {
        assert_eq!(
            "Ctrl+T".parse::<KeyChord>().unwrap(),
            KeyChord::new(Key::Char('T')).primary()
        );
        assert_eq!(
            "primary+shift+tab".parse::<KeyChord>().unwrap(),
            KeyChord::new(Key::Tab).primary().shift()
        );
        assert_eq!(
            "Alt+Left".parse::<KeyChord>().unwrap(),
            KeyChord::new(Key::Left).alt()
        );
        assert_eq!("F5".parse::<KeyChord>().unwrap(), KeyChord::new(Key::F(5)));
        assert_eq!(
            "Cmd+1".parse::<KeyChord>().unwrap(),
            KeyChord::new(Key::Char('1')).primary()
        );
    }

    #[test]
    fn rejects_bad_chords() {
        for bad in ["", "Ctrl+", "Hyper+T", "F0", "F25", "Ctrl+TT"] {
            assert!(bad.parse::<KeyChord>().is_err(), "{bad} should not parse");
        }
    }

    #[test]
    fn display_round_trips() {
        let chord = KeyChord::new(Key::Tab).primary().shift();
        assert_eq!(chord.to_string().parse::<KeyChord>().unwrap(), chord);
    }
}
