//! Command history for the input editor: the shell's saved history plus
//! commands submitted in this session. Up/Down browse entries that start
//! with the text typed before browsing began (all entries when empty).

/// Most entries kept in memory.
pub const MAX_ENTRIES: usize = 10_000;

#[derive(Debug, Default)]
pub struct History {
    entries: Vec<String>,
    /// Entry currently shown, while browsing.
    index: Option<usize>,
    /// Text the user had typed before browsing; restored past the newest.
    draft: String,
}

/// Parse PSReadLine's history file: one command per line, multi-line
/// commands joined by a trailing backtick at each line end except the last.
pub fn parse_psreadline(content: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut continuing = false;
    for line in content.lines() {
        let (text, continues) = match line.strip_suffix('`') {
            Some(t) => (t, true),
            None => (line, false),
        };
        if continuing {
            current.push('\n');
        }
        current.push_str(text);
        continuing = continues;
        if !continues {
            let done = std::mem::take(&mut current);
            if !done.trim().is_empty() {
                out.push(done);
            }
        }
    }
    if !current.trim().is_empty() {
        out.push(current);
    }
    out
}

impl History {
    /// Add entries loaded from disk before the ones from this session.
    pub fn load(&mut self, mut older: Vec<String>) {
        older.dedup();
        older.append(&mut self.entries);
        self.entries = older;
        self.trim();
        self.index = None;
    }

    pub fn push(&mut self, command: &str) {
        self.index = None;
        if command.trim().is_empty() || self.entries.last().is_some_and(|l| l == command) {
            return;
        }
        self.entries.push(command.to_owned());
        self.trim();
    }

    /// Undo the last `push` (the shell did not accept the command).
    pub fn pop(&mut self, command: &str) {
        if self.entries.last().is_some_and(|l| l == command) {
            self.entries.pop();
        }
    }

    fn trim(&mut self) {
        if self.entries.len() > MAX_ENTRIES {
            let extra = self.entries.len() - MAX_ENTRIES;
            self.entries.drain(..extra);
        }
    }

    /// Stop browsing (the user edited the text).
    pub fn reset(&mut self) {
        self.index = None;
    }

    fn matches(&self, i: usize, current: &str) -> bool {
        let e = &self.entries[i];
        e.starts_with(&self.draft) && e != current
    }

    /// Older entry, or `None` at the oldest match.
    pub fn previous(&mut self, current: &str) -> Option<String> {
        if self.index.is_none() {
            self.draft = current.to_owned();
        }
        let end = self.index.unwrap_or(self.entries.len());
        let i = (0..end).rev().find(|&i| self.matches(i, current))?;
        self.index = Some(i);
        Some(self.entries[i].clone())
    }

    /// Newer entry; past the newest, the draft comes back.
    pub fn next(&mut self, current: &str) -> Option<String> {
        let start = self.index? + 1;
        match (start..self.entries.len()).find(|&i| self.matches(i, current)) {
            Some(i) => {
                self.index = Some(i);
                Some(self.entries[i].clone())
            }
            None => {
                self.index = None;
                Some(std::mem::take(&mut self.draft))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multiline_entries() {
        let file = "ls\nif ($x) {`\n  'y'`\n}\n\ngit status\n";
        assert_eq!(
            parse_psreadline(file),
            vec!["ls", "if ($x) {\n  'y'\n}", "git status"]
        );
        assert_eq!(parse_psreadline("a\r\nb\r\n"), vec!["a", "b"]);
    }

    #[test]
    fn browsing_skips_duplicates_and_restores_draft() {
        let mut h = History::default();
        h.load(vec!["ls".into(), "git log".into(), "ls".into()]);
        h.push("git status");
        assert_eq!(h.previous("").as_deref(), Some("git status"));
        assert_eq!(h.previous("git status").as_deref(), Some("ls"));
        assert_eq!(h.previous("ls").as_deref(), Some("git log"));
        // The older "ls" equals the text shown just before; it is skipped
        // only when identical to the current text.
        assert_eq!(h.previous("git log").as_deref(), Some("ls"));
        assert_eq!(h.previous("ls"), None);
        assert_eq!(h.next("ls").as_deref(), Some("git log"));
        assert_eq!(h.next("git log").as_deref(), Some("ls"));
        assert_eq!(h.next("ls").as_deref(), Some("git status"));
        assert_eq!(h.next("git status").as_deref(), Some(""));
        assert_eq!(h.next(""), None);
    }

    #[test]
    fn prefix_filter() {
        let mut h = History::default();
        h.load(vec!["git log".into(), "ls".into(), "git push".into()]);
        assert_eq!(h.previous("git").as_deref(), Some("git push"));
        assert_eq!(h.previous("git push").as_deref(), Some("git log"));
        assert_eq!(h.previous("git log"), None);
        assert_eq!(h.next("git log").as_deref(), Some("git push"));
        assert_eq!(h.next("git push").as_deref(), Some("git"));
    }

    #[test]
    fn session_entries_follow_loaded_ones() {
        let mut h = History::default();
        h.push("new");
        h.load(vec!["old".into()]);
        assert_eq!(h.previous("").as_deref(), Some("new"));
        assert_eq!(h.previous("new").as_deref(), Some("old"));
        h.pop("x");
        h.reset();
        h.pop("new");
        assert_eq!(h.previous("").as_deref(), Some("old"));
    }
}
