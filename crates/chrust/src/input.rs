//! Converts egui key events into engine-neutral key chords.

use chrust_engine::KeyChord;
use eframe::egui;

pub fn chord(key: egui::Key, modifiers: egui::Modifiers) -> Option<KeyChord> {
    let name = key.name();
    let name = name.strip_prefix("Arrow").unwrap_or(name);
    let mut chord: KeyChord = name.parse().ok()?;
    chord.primary = modifiers.command;
    chord.shift = modifiers.shift;
    chord.alt = modifiers.alt;
    Some(chord)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_egui_keys() {
        let ctrl = egui::Modifiers::COMMAND;
        assert_eq!(chord(egui::Key::T, ctrl), Some("Ctrl+T".parse().unwrap()));
        assert_eq!(
            chord(egui::Key::ArrowLeft, egui::Modifiers::ALT),
            Some("Alt+Left".parse().unwrap())
        );
        assert_eq!(
            chord(egui::Key::F5, egui::Modifiers::NONE),
            Some("F5".parse().unwrap())
        );
        assert_eq!(
            chord(egui::Key::Num3, ctrl),
            Some("Ctrl+3".parse().unwrap())
        );
    }
}
