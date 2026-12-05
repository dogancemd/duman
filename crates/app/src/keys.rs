//! Translate GPUI keystrokes into terminal key input.
//!
//! Routing rule (avoids double insertion): keys that produce no text, or
//! that carry Ctrl/Alt, are encoded here through Ghostty's mode-aware
//! encoder and the event is consumed. Plain or Shift-only character keys
//! are left alone so the platform text path (WM_CHAR / IME) delivers the
//! committed text exactly once.

use gpui::Keystroke;
use terminal_core::{KeyCode, KeyInput, Modifiers};

pub fn modifiers(k: &Keystroke) -> Modifiers {
    Modifiers {
        shift: k.modifiers.shift,
        ctrl: k.modifiers.control,
        alt: k.modifiers.alt,
        super_key: k.modifiers.platform,
    }
}

pub fn key_code(name: &str) -> Option<KeyCode> {
    Some(match name {
        "enter" => KeyCode::Enter,
        "tab" => KeyCode::Tab,
        "backspace" => KeyCode::Backspace,
        "escape" => KeyCode::Escape,
        "space" => KeyCode::Space,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        "insert" => KeyCode::Insert,
        "delete" => KeyCode::Delete,
        f if f.len() >= 2 && f.starts_with('f') => KeyCode::F(f[1..].parse().ok()?),
        s => {
            let mut chars = s.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            KeyCode::Char(c.to_ascii_lowercase())
        }
    })
}

/// Returns the encoded key input if this keystroke should be handled on the
/// key-down path, or `None` if it should flow to the text input path.
pub fn key_down_input(k: &Keystroke, repeat: bool) -> Option<KeyInput> {
    let mods = modifiers(k);
    let code = key_code(&k.key)?;
    let is_text_key = matches!(code, KeyCode::Char(_) | KeyCode::Space);
    if is_text_key && !mods.ctrl && !mods.alt {
        return None;
    }
    Some(KeyInput {
        code,
        mods,
        // Only Alt+char needs the produced text (ESC-prefixed by the encoder).
        text: if mods.alt && !mods.ctrl {
            k.key_char.clone()
        } else {
            None
        },
        repeat,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ks(s: &str) -> Keystroke {
        Keystroke::parse(s).unwrap()
    }

    #[test]
    fn plain_characters_go_to_text_path() {
        assert!(key_down_input(&ks("a"), false).is_none());
        assert!(key_down_input(&ks("shift-a"), false).is_none());
        assert!(key_down_input(&ks("space"), false).is_none());
    }

    #[test]
    fn control_and_named_keys_are_encoded() {
        let k = key_down_input(&ks("ctrl-c"), false).unwrap();
        assert_eq!(k.code, KeyCode::Char('c'));
        assert!(k.mods.ctrl);
        assert_eq!(
            key_down_input(&ks("enter"), false).unwrap().code,
            KeyCode::Enter
        );
        assert_eq!(
            key_down_input(&ks("f12"), false).unwrap().code,
            KeyCode::F(12)
        );
        assert_eq!(key_down_input(&ks("up"), true).unwrap().code, KeyCode::Up);
    }

    #[test]
    fn unknown_names_are_ignored() {
        assert_eq!(key_code("volumeup"), None);
        assert_eq!(key_code("fx"), None);
    }
}
