//! Which command names in the editor the shell can run, so unknown ones
//! (typos) can be marked. As in Warp, names are looked up locally in lists
//! the shell sends instead of asking it about each name, so answers are
//! instant: once per session every alias, function and cmdlet (including
//! modules not imported yet), after each command what a command can change
//! (aliases, functions, imported modules, PATH), and the programs and
//! scripts on PATH, which the app lists itself. Until the lists arrive no
//! name counts as unknown.

use std::collections::HashSet;
use std::path::Path;

use terminal_core::CommandNames;

use super::highlight::Token;

/// Names are compared case-insensitively, as PowerShell does.
#[derive(Debug, Default)]
pub struct CommandSet {
    /// Every alias, function and cmdlet when the session started.
    all: HashSet<String>,
    /// Aliases, functions and imported module commands at the latest prompt.
    session: HashSet<String>,
    /// Programs and scripts on PATH: file names with and without extension.
    path: HashSet<String>,
    /// PATH and PATHEXT that `path` was listed from.
    path_listed: Option<(String, String)>,
    /// PATH and PATHEXT of the shell's latest list.
    path_wanted: Option<(String, String)>,
    has_all: bool,
    /// A command ran since the last request: the lists may be out of date.
    stale: bool,
    requested: bool,
}

fn key(name: &str) -> String {
    name.to_lowercase()
}

impl CommandSet {
    /// What to ask the shell for, if anything: `Some(true)` for every name,
    /// `Some(false)` for an update. Marks the request as sent.
    pub fn request(&mut self) -> Option<bool> {
        if self.requested || (self.has_all && !self.stale) {
            return None;
        }
        self.requested = true;
        self.stale = false;
        Some(!self.has_all)
    }

    /// A command started: it may define or remove commands or change PATH.
    /// The current lists stay in use until the update arrives.
    pub fn command_ran(&mut self) {
        self.stale = true;
        self.requested = false;
    }

    /// Take the shell's reply. Returns the PATH and PATHEXT whose programs
    /// should be listed (see [`list_path`] and [`CommandSet::set_path`]).
    pub fn apply(&mut self, list: &CommandNames) -> (String, String) {
        let names: HashSet<String> = list.names.iter().map(|n| key(n)).collect();
        if list.full {
            self.all = names.clone();
            self.has_all = true;
        }
        self.session = names;
        self.requested = false;
        let wanted = (list.path.clone(), list.pathext.clone());
        self.path_wanted = Some(wanted.clone());
        wanted
    }

    /// Programs on PATH, listed for `path_and_ext`. Ignored if the shell
    /// has since reported a different PATH.
    pub fn set_path(&mut self, path_and_ext: (String, String), names: HashSet<String>) {
        if self.path_wanted.as_ref() == Some(&path_and_ext) {
            self.path = names;
            self.path_listed = Some(path_and_ext);
        }
    }

    /// Whether every list has arrived, so a missing name means unknown.
    pub fn ready(&self) -> bool {
        self.has_all && self.path_listed.is_some()
    }

    /// The shell cannot run `name`.
    pub fn is_unknown(&self, name: &str) -> bool {
        // Paths (`.\build.ps1`, `C:\tools\x.exe`, `~/bin/x`) are not looked
        // up by name; never mark them.
        if !self.ready() || name.is_empty() || is_path(name) {
            return false;
        }
        let k = key(name);
        let known =
            |k: &str| self.session.contains(k) || self.all.contains(k) || self.path.contains(k);
        // PowerShell also runs `Get-<name>` for an unknown `<name>` (`date`).
        !known(&k) && !known(&format!("get-{k}"))
    }
}

/// A path to run (`.\build.ps1`, `C:\x.exe`, `~/bin/x`) rather than a
/// name to look up (`git`, `git.exe`).
fn is_path(name: &str) -> bool {
    name.contains(['\\', '/', ':', '~']) || name.starts_with('.')
}

/// Programs and scripts in the directories of `path` (the shell's PATH):
/// files whose extension is in `pathext` or is `.ps1`, by name with and
/// without the extension, lowercase. Slow (reads directories): run it in
/// the background.
pub fn list_path(path: &str, pathext: &str) -> HashSet<String> {
    let mut exts: Vec<String> = pathext
        .split(';')
        .map(|e| e.trim().to_lowercase())
        .filter(|e| e.starts_with('.') && e.len() > 1)
        .collect();
    exts.push(".ps1".into());
    let mut names = HashSet::new();
    for dir in std::env::split_paths(path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        list_dir(&dir, &exts, &mut names);
    }
    names
}

fn list_dir(dir: &Path, exts: &[String], names: &mut HashSet<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_lowercase) else {
            continue;
        };
        let Some(dot) = name.rfind('.') else {
            continue;
        };
        if dot == 0 || !exts.iter().any(|e| *e == name[dot..]) {
            continue;
        }
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        names.insert(name[..dot].to_owned());
        names.insert(name);
    }
}

/// Mark command names the shell cannot run as [`Token::UnknownCommand`].
/// A name ending at `typing_at` (the caret, while the user is typing) is
/// left alone: it is probably not finished.
pub fn mark_unknown(text: &str, tokens: &mut [Token], set: &CommandSet, typing_at: Option<usize>) {
    if !set.ready() {
        return;
    }
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i] != Token::Command {
            i += 1;
            continue;
        }
        let start = i;
        while i < tokens.len() && tokens[i] == Token::Command {
            i += 1;
        }
        if typing_at == Some(i) {
            continue;
        }
        if text.get(start..i).is_some_and(|n| set.is_unknown(n)) {
            tokens[start..i].fill(Token::UnknownCommand);
        }
    }
}

/// The words the highlighter treats as command names.
#[cfg(test)]
pub fn command_names(text: &str) -> Vec<&str> {
    let tokens = super::highlight::highlight(text);
    let mut names = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i] == Token::Command {
            let start = i;
            while i < tokens.len() && tokens[i] == Token::Command {
                i += 1;
            }
            names.extend(text.get(start..i));
        } else {
            i += 1;
        }
    }
    names
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::editor::highlight;

    /// A set as if the shell had answered with `names` and PATH held `programs`.
    pub(crate) fn ready_set(names: &[&str], programs: &[&str]) -> CommandSet {
        let mut set = CommandSet::default();
        assert_eq!(set.request(), Some(true));
        let wanted = set.apply(&CommandNames {
            full: true,
            path: "C:\\bin".into(),
            pathext: ".EXE".into(),
            names: names.iter().map(|n| n.to_string()).collect(),
        });
        set.set_path(wanted, programs.iter().map(|p| p.to_string()).collect());
        set
    }

    #[test]
    fn finds_command_names() {
        let names = command_names("git status | % { ls -r } ; $x = Get-Date");
        assert_eq!(names, ["git", "%", "ls", "Get-Date"]);
        assert!(command_names("").is_empty());
    }

    #[test]
    fn nothing_is_unknown_before_the_lists_arrive() {
        let mut set = CommandSet::default();
        assert!(!set.is_unknown("asd"));
        assert_eq!(set.request(), Some(true));
        assert_eq!(set.request(), None, "already asked");
        let wanted = set.apply(&CommandNames {
            full: true,
            path: "C:\\bin".into(),
            pathext: ".EXE".into(),
            names: vec!["ls".into()],
        });
        assert!(!set.is_unknown("asd"), "PATH not listed yet");
        set.set_path(("C:\\other".into(), String::new()), HashSet::new());
        assert!(!set.ready(), "a stale PATH listing is ignored");
        set.set_path(wanted, HashSet::new());
        assert!(set.is_unknown("asd"));
    }

    #[test]
    fn looks_names_up_like_powershell() {
        let set = ready_set(
            &["Get-ChildItem", "ls", "%", "Get-Date"],
            &["git", "git.exe"],
        );
        for known in ["ls", "LS", "%", "get-childitem", "git", "Git.exe", "date"] {
            assert!(!set.is_unknown(known), "{known}");
        }
        for unknown in ["asd", "gti", "notepad.exe"] {
            assert!(set.is_unknown(unknown), "{unknown}");
        }
        // Paths are never marked.
        for path in [
            ".\\build.ps1",
            "C:\\tools\\x.exe",
            "~/bin/x",
            "./x",
            "..\\x",
        ] {
            assert!(!set.is_unknown(path), "{path}");
        }
    }

    #[test]
    fn updates_follow_commands() {
        let mut set = ready_set(&["ls", "Get-Item"], &[]);
        assert_eq!(set.request(), None, "up to date");
        set.command_ran();
        assert_eq!(set.request(), Some(false), "update after a command");
        let wanted = set.apply(&CommandNames {
            full: false,
            path: "C:\\bin;C:\\new".into(),
            pathext: ".EXE".into(),
            names: vec!["ls".into(), "Test-Mine".into()],
        });
        assert_eq!(wanted.0, "C:\\bin;C:\\new");
        assert!(!set.is_unknown("Test-Mine"), "defined by the command");
        assert!(!set.is_unknown("Get-Item"), "from the full list");
        assert_eq!(set.request(), None);
    }

    #[test]
    fn marks_unknown_names_except_the_one_being_typed() {
        let set = ready_set(&["git"], &[]);
        let text = "asd x | git; gti";
        let mut tokens = highlight::highlight(text);
        mark_unknown(text, &mut tokens, &set, None);
        assert_eq!(tokens[0], Token::UnknownCommand);
        assert_eq!(tokens[8], Token::Command);
        assert_eq!(tokens[13], Token::UnknownCommand);

        let mut tokens = highlight::highlight(text);
        mark_unknown(text, &mut tokens, &set, Some(text.len()));
        assert_eq!(tokens[0], Token::UnknownCommand, "finished word");
        assert_eq!(tokens[13], Token::Command, "still typing");
    }

    #[test]
    fn lists_programs_on_path() {
        let dir = std::env::temp_dir().join(format!("terminal-path-test-{}", std::process::id()));
        let a = dir.join("a");
        let b = dir.join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(b.join("folder.exe")).unwrap();
        for f in ["Tool.EXE", "run.cmd", "notes.txt", "deploy.ps1", "noext"] {
            std::fs::write(a.join(f), "").unwrap();
        }
        std::fs::write(b.join("other.exe"), "").unwrap();
        let path = std::env::join_paths([&a, &b, &dir.join("missing")]).unwrap();
        let names = list_path(path.to_str().unwrap(), ".EXE; .CMD");
        let mut names: Vec<_> = names.into_iter().collect();
        names.sort();
        assert_eq!(
            names,
            [
                "deploy",
                "deploy.ps1",
                "other",
                "other.exe",
                "run",
                "run.cmd",
                "tool",
                "tool.exe"
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
