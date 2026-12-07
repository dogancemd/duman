//! Configurable keyboard shortcuts. Every action has default chords; the
//! settings file stores only the actions the user changed, as
//! `"keybindings": { "new_tab": ["ctrl+t"], "split_left": [] }` (an empty
//! list unbinds the action). Unknown actions and unparsable chords are
//! skipped with a warning so a hand-edited file still loads.

use std::collections::BTreeMap;
use std::fmt;

use gpui::Keystroke;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use terminal_core::{KeyCode, Modifiers};

use crate::keys;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    General,
    Tabs,
    Panes,
    Terminal,
}

impl Group {
    pub const ALL: [Group; 4] = [Group::General, Group::Tabs, Group::Panes, Group::Terminal];

    pub fn name(self) -> &'static str {
        match self {
            Group::General => "General",
            Group::Tabs => "Tabs",
            Group::Panes => "Panes",
            Group::Terminal => "Terminal",
        }
    }
}

macro_rules! actions {
    ($( $variant:ident = $id:literal, $group:ident, $label:literal, [$($chord:literal),*]; )*) => {
        /// Something a shortcut can do.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum Action {
            $( $variant, )*
        }

        impl Action {
            /// In the order the settings page lists them.
            pub const ALL: &'static [Action] = &[$( Action::$variant, )*];

            /// Name in the settings file.
            pub fn id(self) -> &'static str {
                match self { $( Action::$variant => $id, )* }
            }

            pub fn label(self) -> &'static str {
                match self { $( Action::$variant => $label, )* }
            }

            pub fn group(self) -> Group {
                match self { $( Action::$variant => Group::$group, )* }
            }

            fn default_chords(self) -> &'static [&'static str] {
                match self { $( Action::$variant => &[$($chord),*], )* }
            }
        }
    };
}

actions! {
    ToggleSettings = "toggle_settings", General, "Open or close settings", ["ctrl+,"];
    ToggleCursorStyle = "toggle_cursor_style", General, "Switch between block and line cursor", ["ctrl+shift+k"];

    NewTab = "new_tab", Tabs, "New tab", ["ctrl+shift+t"];
    NewTabMenu = "new_tab_menu", Tabs, "New tab with another shell (menu)", ["ctrl+shift+space"];
    ClosePane = "close_pane", Tabs, "Close pane (or tab)", ["ctrl+shift+w"];
    NextTab = "next_tab", Tabs, "Next tab", ["ctrl+tab"];
    PrevTab = "previous_tab", Tabs, "Previous tab", ["ctrl+shift+tab"];
    SelectTab1 = "select_tab_1", Tabs, "Go to tab 1", ["ctrl+1"];
    SelectTab2 = "select_tab_2", Tabs, "Go to tab 2", ["ctrl+2"];
    SelectTab3 = "select_tab_3", Tabs, "Go to tab 3", ["ctrl+3"];
    SelectTab4 = "select_tab_4", Tabs, "Go to tab 4", ["ctrl+4"];
    SelectTab5 = "select_tab_5", Tabs, "Go to tab 5", ["ctrl+5"];
    SelectTab6 = "select_tab_6", Tabs, "Go to tab 6", ["ctrl+6"];
    SelectTab7 = "select_tab_7", Tabs, "Go to tab 7", ["ctrl+7"];
    SelectTab8 = "select_tab_8", Tabs, "Go to tab 8", ["ctrl+8"];
    SelectLastTab = "select_last_tab", Tabs, "Go to last tab", ["ctrl+9"];
    ToggleSidebar = "toggle_sidebar", Tabs, "Show or hide the tab sidebar", ["ctrl+b"];

    SplitRight = "split_right", Panes, "Split pane right", ["ctrl+shift+d"];
    SplitDown = "split_down", Panes, "Split pane down", ["ctrl+shift+e"];
    SplitLeft = "split_left", Panes, "Split pane left", [];
    SplitUp = "split_up", Panes, "Split pane up", [];
    ToggleZoom = "toggle_zoom", Panes, "Maximize or restore pane", ["ctrl+shift+enter"];
    FocusPaneLeft = "focus_pane_left", Panes, "Focus pane on the left", ["ctrl+alt+left"];
    FocusPaneRight = "focus_pane_right", Panes, "Focus pane on the right", ["ctrl+alt+right"];
    FocusPaneUp = "focus_pane_up", Panes, "Focus pane above", ["ctrl+alt+up"];
    FocusPaneDown = "focus_pane_down", Panes, "Focus pane below", ["ctrl+alt+down"];
    ResizePaneLeft = "resize_pane_left", Panes, "Move divider left", ["ctrl+alt+shift+left"];
    ResizePaneRight = "resize_pane_right", Panes, "Move divider right", ["ctrl+alt+shift+right"];
    ResizePaneUp = "resize_pane_up", Panes, "Move divider up", ["ctrl+alt+shift+up"];
    ResizePaneDown = "resize_pane_down", Panes, "Move divider down", ["ctrl+alt+shift+down"];

    Copy = "copy", Terminal, "Copy", ["ctrl+shift+c", "ctrl+insert"];
    Paste = "paste", Terminal, "Paste", ["ctrl+shift+v", "shift+insert"];
    SelectAll = "select_all", Terminal, "Select all", ["ctrl+shift+a"];
    ScrollPageUp = "scroll_page_up", Terminal, "Scroll up one page", ["ctrl+shift+pageup"];
    ScrollPageDown = "scroll_page_down", Terminal, "Scroll down one page", ["ctrl+shift+pagedown"];
    ScrollLineUp = "scroll_line_up", Terminal, "Scroll up one line", ["ctrl+shift+up"];
    ScrollLineDown = "scroll_line_down", Terminal, "Scroll down one line", ["ctrl+shift+down"];
}

impl Action {
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|a| a.id() == id)
    }

    pub fn defaults(self) -> Vec<KeyChord> {
        self.default_chords()
            .iter()
            .map(|s| KeyChord::parse(s).expect("default chords parse"))
            .collect()
    }
}

/// A key with its modifiers, e.g. Ctrl+Shift+T.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyChord {
    pub code: KeyCode,
    pub mods: Modifiers,
}

/// Why a chord cannot be a shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChordError {
    /// Without Ctrl or Alt, the key would stop typing or editing text.
    NeedsModifier,
}

impl fmt::Display for ChordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChordError::NeedsModifier => f.write_str(
                "That key types or edits text; add Ctrl or Alt (function keys work alone).",
            ),
        }
    }
}

impl KeyChord {
    pub fn from_keystroke(k: &Keystroke) -> Option<Self> {
        Some(Self {
            code: keys::key_code(&k.key)?,
            mods: keys::modifiers(k),
        })
    }

    /// `ctrl+shift+t`, `ctrl+alt+left`, `shift+insert`, `ctrl++`, `f11`.
    /// Case and spaces around the parts are ignored.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().to_ascii_lowercase();
        // The key itself may be `+`.
        let (mods_part, key) = if text == "+" {
            ("", "+")
        } else if let Some(rest) = text.strip_suffix("++") {
            (rest, "+")
        } else {
            match text.rsplit_once('+') {
                Some((m, k)) => (m, k),
                None => ("", text.as_str()),
            }
        };
        let mut mods = Modifiers::default();
        for part in mods_part
            .split('+')
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            let flag = match part {
                "ctrl" | "control" => &mut mods.ctrl,
                "shift" => &mut mods.shift,
                "alt" => &mut mods.alt,
                "super" | "win" | "meta" | "cmd" => &mut mods.super_key,
                _ => return None,
            };
            *flag = true;
        }
        let key = match key.trim() {
            "esc" => "escape",
            "return" => "enter",
            "pgup" => "pageup",
            "pgdn" => "pagedown",
            "del" => "delete",
            "ins" => "insert",
            "plus" => "+",
            k => k,
        };
        let code = keys::key_code(key)?;
        if let KeyCode::F(n) = code
            && !(1..=24).contains(&n)
        {
            return None;
        }
        Some(Self { code, mods })
    }

    /// Can this chord be bound without breaking typing?
    pub fn check(&self) -> Result<(), ChordError> {
        let m = self.mods;
        if m.ctrl || m.alt || m.super_key || matches!(self.code, KeyCode::F(_)) {
            return Ok(());
        }
        // Shift alone works only with keys that do not type or edit.
        let editing = matches!(
            self.code,
            KeyCode::Char(_)
                | KeyCode::Space
                | KeyCode::Enter
                | KeyCode::Tab
                | KeyCode::Backspace
                | KeyCode::Escape
                | KeyCode::Delete
        );
        if m.shift && !editing {
            Ok(())
        } else {
            Err(ChordError::NeedsModifier)
        }
    }

    fn key_name(&self) -> (String, String) {
        let named = |s: &str, shown: &str| (s.to_owned(), shown.to_owned());
        match self.code {
            KeyCode::Char(c) => (c.to_string(), c.to_ascii_uppercase().to_string()),
            KeyCode::F(n) => (format!("f{n}"), format!("F{n}")),
            KeyCode::Space => named("space", "Space"),
            KeyCode::Enter => named("enter", "Enter"),
            KeyCode::Tab => named("tab", "Tab"),
            KeyCode::Backspace => named("backspace", "Backspace"),
            KeyCode::Escape => named("escape", "Esc"),
            KeyCode::Up => named("up", "Up"),
            KeyCode::Down => named("down", "Down"),
            KeyCode::Left => named("left", "Left"),
            KeyCode::Right => named("right", "Right"),
            KeyCode::Home => named("home", "Home"),
            KeyCode::End => named("end", "End"),
            KeyCode::PageUp => named("pageup", "PageUp"),
            KeyCode::PageDown => named("pagedown", "PageDown"),
            KeyCode::Insert => named("insert", "Insert"),
            KeyCode::Delete => named("delete", "Delete"),
        }
    }

    fn join(&self, names: [&str; 4], key: &str) -> String {
        let m = self.mods;
        let mut out = String::new();
        for (on, name) in [m.ctrl, m.alt, m.shift, m.super_key].into_iter().zip(names) {
            if on {
                out.push_str(name);
                out.push('+');
            }
        }
        out.push_str(key);
        out
    }

    /// The settings-file form, e.g. `ctrl+shift+t`.
    pub fn config_text(&self) -> String {
        self.join(["ctrl", "alt", "shift", "win"], &self.key_name().0)
    }

    /// For people, e.g. `Ctrl+Shift+T`.
    pub fn label(&self) -> String {
        self.join(["Ctrl", "Alt", "Shift", "Win"], &self.key_name().1)
    }
}

/// The shortcuts in effect: defaults plus the user's changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keybindings {
    /// Only actions whose chords differ from the defaults.
    overrides: BTreeMap<Action, Vec<KeyChord>>,
}

impl Keybindings {
    pub fn chords(&self, action: Action) -> Vec<KeyChord> {
        self.overrides
            .get(&action)
            .cloned()
            .unwrap_or_else(|| action.defaults())
    }

    /// The action bound to `chord`; the first in [`Action::ALL`] order if a
    /// hand-edited file binds it twice.
    pub fn lookup(&self, chord: KeyChord) -> Option<Action> {
        Action::ALL
            .iter()
            .copied()
            .find(|&a| self.chords(a).contains(&chord))
    }

    pub fn lookup_keystroke(&self, k: &Keystroke) -> Option<Action> {
        self.lookup(KeyChord::from_keystroke(k)?)
    }

    /// The first chord, for menus and hints.
    pub fn label(&self, action: Action) -> Option<String> {
        self.chords(action).first().map(KeyChord::label)
    }

    pub fn is_default(&self, action: Action) -> bool {
        !self.overrides.contains_key(&action)
    }

    pub fn is_all_default(&self) -> bool {
        self.overrides.is_empty()
    }

    pub fn set(&mut self, action: Action, mut chords: Vec<KeyChord>) {
        let mut seen = Vec::new();
        chords.retain(|c| {
            let new = !seen.contains(c);
            seen.push(*c);
            new
        });
        if chords == action.defaults() {
            self.overrides.remove(&action);
        } else {
            self.overrides.insert(action, chords);
        }
    }

    /// Bind `chord` to `action`, taking it from any other action. Returns
    /// the action that lost it.
    pub fn add(&mut self, action: Action, chord: KeyChord) -> Option<Action> {
        let previous = self.lookup(chord).filter(|&a| a != action);
        if let Some(other) = previous {
            self.remove(other, chord);
        }
        let mut chords = self.chords(action);
        if !chords.contains(&chord) {
            chords.push(chord);
            self.set(action, chords);
        }
        previous
    }

    pub fn remove(&mut self, action: Action, chord: KeyChord) {
        let mut chords = self.chords(action);
        chords.retain(|c| *c != chord);
        self.set(action, chords);
    }

    /// Restore the action's defaults, taking them back from actions they
    /// were moved to.
    pub fn reset(&mut self, action: Action) {
        self.overrides.remove(&action);
        for chord in action.defaults() {
            for other in Action::ALL.iter().copied().filter(|&a| a != action) {
                if self.chords(other).contains(&chord) {
                    self.remove(other, chord);
                }
            }
        }
    }

    pub fn reset_all(&mut self) {
        self.overrides.clear();
    }
}

impl Serialize for Keybindings {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        // In the settings page's order.
        let mut map = s.serialize_map(Some(self.overrides.len()))?;
        for (action, chords) in &self.overrides {
            let chords: Vec<String> = chords.iter().map(KeyChord::config_text).collect();
            map.serialize_entry(action.id(), &chords)?;
        }
        map.end()
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

impl<'de> Deserialize<'de> for Keybindings {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = BTreeMap::<String, OneOrMany>::deserialize(d)?;
        let mut out = Keybindings::default();
        for (id, chords) in raw {
            let Some(action) = Action::from_id(&id) else {
                tracing::warn!("unknown keybinding action {id:?} ignored");
                continue;
            };
            let chords = match chords {
                OneOrMany::One(s) => vec![s],
                OneOrMany::Many(v) => v,
            };
            let chords = chords
                .iter()
                .filter_map(|s| {
                    let chord = KeyChord::parse(s);
                    if chord.is_none() {
                        tracing::warn!("invalid key {s:?} for {id} ignored");
                    }
                    chord
                })
                .collect();
            out.set(action, chords);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(s: &str) -> KeyChord {
        KeyChord::parse(s).unwrap()
    }

    fn lookup(s: &str) -> Option<Action> {
        Keybindings::default().lookup(c(s))
    }

    #[test]
    fn ids_are_unique_and_defaults_parse() {
        for (i, a) in Action::ALL.iter().enumerate() {
            assert_eq!(Action::from_id(a.id()), Some(*a));
            assert!(Action::ALL[..i].iter().all(|b| b.id() != a.id()));
            for chord in a.defaults() {
                assert_eq!(chord.check(), Ok(()), "{}", a.id());
                // No default chord is bound twice.
                assert_eq!(lookup(&chord.config_text()), Some(*a));
            }
        }
    }

    #[test]
    fn parse_and_format() {
        let k = c(" Ctrl + Shift + T ");
        assert_eq!(k.code, KeyCode::Char('t'));
        assert!(k.mods.ctrl && k.mods.shift && !k.mods.alt);
        assert_eq!(k.label(), "Ctrl+Shift+T");
        assert_eq!(k.config_text(), "ctrl+shift+t");
        assert_eq!(c("shift+ctrl+t"), k);
        assert_eq!(c("ctrl++").code, KeyCode::Char('+'));
        assert_eq!(c("ctrl++").label(), "Ctrl++");
        assert_eq!(c("ctrl+,").code, KeyCode::Char(','));
        assert_eq!(c("alt+shift+ctrl+pgup").label(), "Ctrl+Alt+Shift+PageUp");
        assert_eq!(c("f11").label(), "F11");
        for s in [
            "ctrl+shift+t",
            "ctrl+alt+left",
            "shift+insert",
            "f5",
            "ctrl++",
        ] {
            assert_eq!(c(s).config_text(), s);
        }
        assert_eq!(KeyChord::parse("hyper+t"), None);
        assert_eq!(KeyChord::parse("ctrl+volumeup"), None);
        assert_eq!(KeyChord::parse("f99"), None);
        assert_eq!(KeyChord::parse(""), None);
    }

    #[test]
    fn typing_keys_need_a_modifier() {
        assert_eq!(c("a").check(), Err(ChordError::NeedsModifier));
        assert_eq!(c("shift+a").check(), Err(ChordError::NeedsModifier));
        assert_eq!(c("enter").check(), Err(ChordError::NeedsModifier));
        assert_eq!(c("shift+tab").check(), Err(ChordError::NeedsModifier));
        assert_eq!(c("up").check(), Err(ChordError::NeedsModifier));
        assert_eq!(c("shift+pageup").check(), Ok(()));
        assert_eq!(c("f11").check(), Ok(()));
        assert_eq!(c("alt+x").check(), Ok(()));
    }

    #[test]
    fn default_window_shortcuts() {
        assert_eq!(lookup("ctrl+shift+t"), Some(Action::NewTab));
        assert_eq!(lookup("ctrl+shift+w"), Some(Action::ClosePane));
        assert_eq!(lookup("ctrl+tab"), Some(Action::NextTab));
        assert_eq!(lookup("ctrl+shift+tab"), Some(Action::PrevTab));
        assert_eq!(lookup("ctrl+1"), Some(Action::SelectTab1));
        assert_eq!(lookup("ctrl+8"), Some(Action::SelectTab8));
        assert_eq!(lookup("ctrl+9"), Some(Action::SelectLastTab));
        assert_eq!(lookup("ctrl+,"), Some(Action::ToggleSettings));
        assert_eq!(lookup("ctrl+b"), Some(Action::ToggleSidebar));
        assert_eq!(lookup("ctrl+shift+d"), Some(Action::SplitRight));
        assert_eq!(lookup("ctrl+shift+e"), Some(Action::SplitDown));
        assert_eq!(lookup("ctrl+alt+left"), Some(Action::FocusPaneLeft));
        assert_eq!(lookup("ctrl+alt+shift+down"), Some(Action::ResizePaneDown));
        assert_eq!(lookup("ctrl+shift+enter"), Some(Action::ToggleZoom));
    }

    #[test]
    fn default_terminal_shortcuts() {
        assert_eq!(lookup("ctrl+shift+c"), Some(Action::Copy));
        assert_eq!(lookup("ctrl+insert"), Some(Action::Copy));
        assert_eq!(lookup("ctrl+shift+v"), Some(Action::Paste));
        assert_eq!(lookup("shift+insert"), Some(Action::Paste));
        assert_eq!(lookup("ctrl+shift+up"), Some(Action::ScrollLineUp));
    }

    #[test]
    fn shell_keys_are_left_alone() {
        // Ctrl+C/V/T/W/D/E belong to the shell (SIGINT, readline, EOF).
        for s in [
            "ctrl+c",
            "ctrl+v",
            "ctrl+t",
            "ctrl+w",
            "ctrl+d",
            "ctrl+e",
            "ctrl+enter",
        ] {
            assert_eq!(lookup(s), None, "{s}");
        }
        assert_eq!(lookup("tab"), None);
        assert_eq!(lookup("ctrl+shift+b"), None);
        // AltGr (Ctrl+Alt) + letters and digits types characters.
        assert_eq!(lookup("ctrl+alt+2"), None);
        assert_eq!(lookup("ctrl+alt+shift+t"), None);
    }

    #[test]
    fn rebinding() {
        let mut k = Keybindings::default();
        assert!(k.is_all_default());
        // Moving Ctrl+Shift+T to another action unbinds it from New tab.
        assert_eq!(
            k.add(Action::SplitLeft, c("ctrl+shift+t")),
            Some(Action::NewTab)
        );
        assert_eq!(k.lookup(c("ctrl+shift+t")), Some(Action::SplitLeft));
        assert!(k.chords(Action::NewTab).is_empty());
        assert!(!k.is_default(Action::NewTab));
        // Resetting New tab takes it back.
        k.reset(Action::NewTab);
        assert_eq!(k.lookup(c("ctrl+shift+t")), Some(Action::NewTab));
        assert!(k.chords(Action::SplitLeft).is_empty());
        // ...which leaves Split left at its default again.
        assert!(k.is_all_default());

        k.add(Action::NewTab, c("ctrl+alt+n"));
        assert_eq!(k.label(Action::NewTab).as_deref(), Some("Ctrl+Shift+T"));
        k.remove(Action::NewTab, c("ctrl+shift+t"));
        assert_eq!(k.label(Action::NewTab).as_deref(), Some("Ctrl+Alt+N"));
        k.reset_all();
        assert!(k.is_all_default());
    }

    #[test]
    fn settings_file_form() {
        let mut k = Keybindings::default();
        k.add(Action::NewTab, c("ctrl+alt+n"));
        k.set(Action::Copy, vec![]);
        let text = serde_json::to_string(&k).unwrap();
        assert_eq!(
            text,
            r#"{"new_tab":["ctrl+shift+t","ctrl+alt+n"],"copy":[]}"#
        );
        assert_eq!(serde_json::from_str::<Keybindings>(&text).unwrap(), k);

        // Lenient: a single string, unknown actions and bad keys.
        let k: Keybindings = serde_json::from_str(
            r#"{ "split_left": "Ctrl+Shift+L", "teleport": ["ctrl+q"],
                 "paste": ["ctrl+shift+v", "ctrl+nope"] }"#,
        )
        .unwrap();
        assert_eq!(k.lookup(c("ctrl+shift+l")), Some(Action::SplitLeft));
        assert_eq!(k.chords(Action::Paste), vec![c("ctrl+shift+v")]);
        // Writing the defaults out explicitly is the same as leaving them out.
        let k: Keybindings = serde_json::from_str(r#"{ "new_tab": ["ctrl+shift+t"] }"#).unwrap();
        assert!(k.is_all_default());
    }
}
