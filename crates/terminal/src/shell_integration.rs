//! Shell integration for the input editor (PowerShell only for now).
//!
//! The app injects `shell/pwsh.ps1` at startup. The script marks prompts and
//! talks to the app over a private OSC (`ESC ] 7777 ; terminal ; ...`), and
//! adds PSReadLine key handlers the app triggers with Alt+digit chords after
//! writing the request into a per-session [`Inbox`] file. See the script
//! header for the protocol.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use terminal_pty::SpawnSpec;

/// The PowerShell integration script.
pub const POWERSHELL_SCRIPT: &str = include_str!("../shell/pwsh.ps1");

/// Environment variable that disables the input editor when set to `0`.
pub const DISABLE_ENV: &str = "TERMINAL_INPUT_EDITOR";

const OSC_PREFIX: &[u8] = b"7777;terminal;";
/// Upper bound for one integration message (completion lists).
const MAX_MESSAGE: usize = 4 * 1024 * 1024;

/// Ask the shell to report (and drop) text typed before the prompt.
pub const TYPEAHEAD_REQUEST: &[u8] = b"\x1b3";

/// Completion candidates. Indices are UTF-16 code units into the text that
/// was sent with the request (PowerShell strings are UTF-16).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Completions {
    pub replacement_index: usize,
    pub replacement_length: usize,
    pub items: Vec<CompletionItem>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompletionItem {
    /// Text that replaces the completed range.
    pub text: String,
    /// Short label for the list (e.g. a file name without its path).
    pub label: String,
}

impl CompletionItem {
    pub fn new(text: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            label: label.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellMessage {
    /// The shell is idle at an empty prompt; the editor owns input.
    Prompt,
    /// Path of the shell's history file.
    History(PathBuf),
    /// Text typed before the prompt appeared.
    Typeahead(String),
    Completions(Completions),
    /// The submitted command is unfinished (open block); nothing ran and
    /// the shell is still at its prompt.
    Incomplete,
    /// Reply to a command name request: the list is in
    /// [`Inbox::names_path`] (see [`CommandNames::parse`]).
    CommandNames,
}

/// Environment variable naming the session's inbox file.
pub const INBOX_ENV: &str = "TERMINAL_EDITOR_INBOX";

/// Key chord (Alt+1) that runs the command in the inbox.
pub const SUBMIT_KEY: &[u8] = b"\x1b1";
/// Key chord (Alt+2) that completes the `<cursor>\n<text>` in the inbox.
pub const COMPLETE_KEY: &[u8] = b"\x1b2";
/// Key chord (Alt+4) that lists the command names the shell knows.
pub const NAMES_KEY: &[u8] = b"\x1b4";

/// Per-session file the app writes requests into before sending the key
/// chord that makes the shell read it. Requests never pass through the
/// shell's line editor, so nothing flashes on screen and no length limit
/// applies. Removed when dropped.
#[derive(Debug)]
pub struct Inbox {
    path: PathBuf,
}

impl Inbox {
    pub fn create() -> std::io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "terminal-editor-{}-{}-{nanos:08x}.txt",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        std::fs::write(&path, b"")?;
        remove_stale_inboxes();
        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Request that the shell run `command`; returns the bytes to type.
    pub fn submit(&self, command: &str) -> std::io::Result<&'static [u8]> {
        std::fs::write(&self.path, command.as_bytes())?;
        Ok(SUBMIT_KEY)
    }

    /// Request completions for `text` with the cursor at `cursor_utf16`
    /// (UTF-16 code units); returns the bytes to type.
    pub fn complete(&self, text: &str, cursor_utf16: usize) -> std::io::Result<&'static [u8]> {
        std::fs::write(&self.path, format!("{cursor_utf16}\n{text}"))?;
        Ok(COMPLETE_KEY)
    }

    /// Second request file, for command name requests. They are sent while
    /// the user types, so sharing the inbox would let one overwrite a pending
    /// completion or submit before the shell reads it.
    pub fn check_path(&self) -> PathBuf {
        let mut p = self.path.clone().into_os_string();
        p.push(".cmd");
        PathBuf::from(p)
    }

    /// Where the shell writes its command name list.
    pub fn names_path(&self) -> PathBuf {
        let mut p = self.path.clone().into_os_string();
        p.push(".names");
        PathBuf::from(p)
    }

    /// Ask for the command names the shell knows: all of them (`full`) or
    /// only those a command can change. The reply is
    /// [`ShellMessage::CommandNames`]. Returns the bytes to type.
    pub fn request_names(&self, full: bool) -> std::io::Result<&'static [u8]> {
        std::fs::write(self.check_path(), if full { "full" } else { "update" })?;
        Ok(NAMES_KEY)
    }

    /// Read the shell's reply to [`Inbox::request_names`].
    pub fn read_names(&self) -> std::io::Result<CommandNames> {
        let text = std::fs::read_to_string(self.names_path())?;
        CommandNames::parse(&text).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "malformed command name list",
            )
        })
    }
}

/// Command names the shell can run, as listed by the shell.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandNames {
    /// Every alias, function and cmdlet (also of modules not imported yet).
    /// Otherwise only what a command can change: aliases, functions and
    /// imported module commands.
    pub full: bool,
    /// The shell's `PATH`, whose programs and scripts are commands too.
    pub path: String,
    /// The shell's `PATHEXT`: extensions that make a file on PATH runnable.
    pub pathext: String,
    pub names: Vec<String>,
}

impl CommandNames {
    /// `full|update`, PATH and PATHEXT lines, then one name per line.
    pub fn parse(text: &str) -> Option<Self> {
        let mut lines = text.split('\n').map(|l| l.trim_end_matches('\r'));
        let full = match lines.next()? {
            "full" => true,
            "update" => false,
            _ => return None,
        };
        let path = lines.next()?.to_owned();
        let pathext = lines.next().unwrap_or("").to_owned();
        let names = lines.filter(|n| !n.is_empty()).map(str::to_owned).collect();
        Some(Self {
            full,
            path,
            pathext,
            names,
        })
    }
}

/// Remove inbox files left behind by sessions that did not shut down
/// cleanly. A live session rewrites its file before every request, so
/// removing an idle one is harmless.
fn remove_stale_inboxes() {
    const STALE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
    let Ok(dir) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for entry in dir.flatten() {
        let name = entry.file_name();
        let stale = name.to_string_lossy().starts_with("terminal-editor-")
            && entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > STALE));
        if stale {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

impl Drop for Inbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(self.check_path());
        let _ = std::fs::remove_file(self.names_path());
    }
}

/// Whether `program` is PowerShell (7 or Windows PowerShell).
pub fn is_powershell(program: &Path) -> bool {
    program
        .file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("pwsh") || s.eq_ignore_ascii_case("powershell"))
}

/// Whether the user turned the editor off (`TERMINAL_INPUT_EDITOR=0`).
pub fn editor_disabled() -> bool {
    std::env::var(DISABLE_ENV).is_ok_and(|v| v.trim() == "0")
}

/// Add the integration script to a PowerShell spawn spec. Other shells (or
/// `TERMINAL_INPUT_EDITOR=0`) are returned unchanged, without an inbox, and
/// keep raw input.
///
/// The script is passed inline with `-NoExit -EncodedCommand`: the profile
/// loads first, the script then wraps its prompt, and no `.ps1` file is run,
/// so the execution policy (Restricted by default in Windows PowerShell)
/// does not block it.
pub fn with_integration(spec: SpawnSpec) -> (SpawnSpec, Option<Inbox>) {
    if !is_powershell(&spec.program) || editor_disabled() {
        return (spec, None);
    }
    let inbox = match Inbox::create() {
        Ok(i) => i,
        Err(e) => {
            tracing::warn!("input editor disabled: cannot create inbox: {e}");
            return (spec, None);
        }
    };
    let mut spec = spec
        .arg("-NoExit")
        .arg("-EncodedCommand")
        .arg(encoded_command(POWERSHELL_SCRIPT));
    spec.env
        .push((INBOX_ENV.into(), inbox.path().as_os_str().to_owned()));
    (spec, Some(inbox))
}

/// PowerShell `-EncodedCommand` form: base64 of UTF-16LE.
pub fn encoded_command(script: &str) -> String {
    let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    B64.encode(utf16)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ground,
    Escape,
    /// Inside an OSC body that may be ours.
    Collecting,
    /// Inside an OSC body that is not ours (or too long): wait for the end.
    Skipping,
}

/// Finds integration messages in PTY output without modifying it. Handles
/// sequences split across reads and both BEL and ST terminators.
#[derive(Debug)]
pub struct ShellScanner {
    state: State,
    body: Vec<u8>,
    /// Saw ESC inside an OSC body (possible ST).
    body_escape: bool,
}

impl Default for ShellScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl ShellScanner {
    pub fn new() -> Self {
        Self {
            state: State::Ground,
            body: Vec::new(),
            body_escape: false,
        }
    }

    /// Scan a chunk. Each message is returned with the offset just past its
    /// terminator, so the caller can feed the emulator up to that point
    /// before acting on it.
    pub fn scan(&mut self, chunk: &[u8]) -> Vec<(usize, ShellMessage)> {
        let mut out = Vec::new();
        for (i, &b) in chunk.iter().enumerate() {
            match self.state {
                State::Ground => {
                    if b == 0x1b {
                        self.state = State::Escape;
                    }
                }
                State::Escape => {
                    self.state = match b {
                        b']' => {
                            self.body.clear();
                            self.body_escape = false;
                            State::Collecting
                        }
                        0x1b => State::Escape,
                        _ => State::Ground,
                    };
                }
                State::Collecting | State::Skipping => {
                    let end = if self.body_escape {
                        self.body_escape = false;
                        if b == b'\\' {
                            true
                        } else {
                            // ESC not followed by `\` aborts the OSC.
                            self.state = if b == b']' {
                                self.body.clear();
                                State::Collecting
                            } else {
                                State::Ground
                            };
                            continue;
                        }
                    } else if b == 0x07 {
                        true
                    } else if b == 0x1b {
                        self.body_escape = true;
                        continue;
                    } else {
                        false
                    };
                    if end {
                        if self.state == State::Collecting
                            && let Some(m) = parse(&self.body)
                        {
                            out.push((i + 1, m));
                        }
                        self.body.clear();
                        self.state = State::Ground;
                    } else if self.state == State::Collecting {
                        self.body.push(b);
                        let n = self.body.len();
                        let prefix_ok = if n <= OSC_PREFIX.len() {
                            OSC_PREFIX.starts_with(&self.body)
                        } else {
                            true
                        };
                        if !prefix_ok || n > MAX_MESSAGE {
                            self.body.clear();
                            self.state = State::Skipping;
                        }
                    }
                }
            }
        }
        out
    }
}

fn unb64(s: &str) -> Option<String> {
    B64.decode(s.trim())
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

fn parse_item(item: &str) -> Option<CompletionItem> {
    let (text, label) = item.split_once('.').unwrap_or((item, ""));
    let text = unb64(text)?;
    let label = unb64(label)
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| text.clone());
    Some(CompletionItem { text, label })
}

fn parse(body: &[u8]) -> Option<ShellMessage> {
    let rest = body.strip_prefix(OSC_PREFIX)?;
    let text = std::str::from_utf8(rest).ok()?;
    let (kind, args) = text.split_once(';').unwrap_or((text, ""));
    Some(match kind {
        "prompt" => ShellMessage::Prompt,
        "incomplete" => ShellMessage::Incomplete,
        "history" => ShellMessage::History(PathBuf::from(unb64(args)?)),
        "typeahead" => ShellMessage::Typeahead(unb64(args).unwrap_or_default()),
        "names" => ShellMessage::CommandNames,
        "complete" => {
            let mut parts = args.splitn(3, ';');
            let replacement_index = parts.next()?.trim().parse().ok()?;
            let replacement_length = parts.next()?.trim().parse().ok()?;
            let items = parts
                .next()
                .unwrap_or("")
                .split(',')
                .filter(|s| !s.is_empty())
                .filter_map(parse_item)
                .collect();
            ShellMessage::Completions(Completions {
                replacement_index,
                replacement_length,
                items,
            })
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn osc(body: &str) -> Vec<u8> {
        format!("\x1b]{body}\x07").into_bytes()
    }

    #[test]
    fn finds_messages_and_offsets() {
        let mut s = ShellScanner::new();
        let mut data = b"PS> ".to_vec();
        data.extend(osc("133;B"));
        data.extend(osc("7777;terminal;prompt"));
        let end = data.len();
        data.extend(b"tail");
        let found = s.scan(&data);
        assert_eq!(found, vec![(end, ShellMessage::Prompt)]);
    }

    #[test]
    fn parses_command_name_lists() {
        let mut s = ShellScanner::new();
        let found = s.scan(&osc("7777;terminal;names"));
        assert_eq!(found[0].1, ShellMessage::CommandNames);

        let list =
            CommandNames::parse("full\r\nC:\\a;C:\\b\n.EXE;.CMD\nls\n\n%\nGet-Item\n").unwrap();
        assert_eq!(
            list,
            CommandNames {
                full: true,
                path: "C:\\a;C:\\b".into(),
                pathext: ".EXE;.CMD".into(),
                names: vec!["ls".into(), "%".into(), "Get-Item".into()],
            }
        );
        let update = CommandNames::parse("update\n\n").unwrap();
        assert!(!update.full && update.path.is_empty() && update.names.is_empty());
        assert_eq!(CommandNames::parse("bogus\nx"), None);
        assert_eq!(CommandNames::parse(""), None);
    }

    #[test]
    fn name_requests_use_their_own_files() {
        let inbox = Inbox::create().unwrap();
        inbox.complete("ls", 2).unwrap();
        assert_eq!(inbox.request_names(true).unwrap(), NAMES_KEY);
        assert_eq!(std::fs::read_to_string(inbox.path()).unwrap(), "2\nls");
        let request = inbox.check_path();
        assert_eq!(std::fs::read_to_string(&request).unwrap(), "full");
        inbox.request_names(false).unwrap();
        assert_eq!(std::fs::read_to_string(&request).unwrap(), "update");

        let reply = inbox.names_path();
        assert!(inbox.read_names().is_err(), "no reply yet");
        std::fs::write(&reply, "update\nC:\\bin\n.EXE\nls").unwrap();
        assert_eq!(inbox.read_names().unwrap().names, ["ls"]);
        drop(inbox);
        assert!(
            !request.exists() && !reply.exists(),
            "removed with the inbox"
        );
    }

    #[test]
    fn handles_split_reads_and_st_terminator() {
        let mut s = ShellScanner::new();
        let msg = format!("\x1b]7777;terminal;typeahead;{}\x1b\\", B64.encode("ls -l"));
        let bytes = msg.as_bytes();
        let mut found = Vec::new();
        for chunk in bytes.chunks(3) {
            found.extend(s.scan(chunk).into_iter().map(|(_, m)| m));
        }
        assert_eq!(found, vec![ShellMessage::Typeahead("ls -l".into())]);
    }

    #[test]
    fn parses_completions_and_history() {
        let mut s = ShellScanner::new();
        let items = format!(
            "{}.{},{}",
            B64.encode("Get-ChildItem"),
            B64.encode("gci"),
            B64.encode("Get-Content")
        );
        let mut data = osc(&format!("7777;terminal;complete;0;5;{items}"));
        data.extend(osc(&format!(
            "7777;terminal;history;{}",
            B64.encode(r"C:\h.txt")
        )));
        let found: Vec<_> = s.scan(&data).into_iter().map(|(_, m)| m).collect();
        assert_eq!(
            found,
            vec![
                ShellMessage::Completions(Completions {
                    replacement_index: 0,
                    replacement_length: 5,
                    items: vec![
                        CompletionItem::new("Get-ChildItem", "gci"),
                        CompletionItem::new("Get-Content", "Get-Content"),
                    ],
                }),
                ShellMessage::History(PathBuf::from(r"C:\h.txt")),
            ]
        );
    }

    #[test]
    fn ignores_other_osc_and_garbage() {
        let mut s = ShellScanner::new();
        let mut data = osc("0;title 7777;terminal;prompt");
        data.extend(osc("7777;other;prompt"));
        data.extend(b"\x1b]7777;terminal;pro\x1b[0mmpt\x07");
        data.extend(osc("7777;terminal;unknown"));
        assert!(s.scan(&data).is_empty());
        // The scanner recovers afterwards.
        assert_eq!(s.scan(&osc("7777;terminal;prompt")).len(), 1);
    }

    #[test]
    fn empty_completion_reply() {
        let mut s = ShellScanner::new();
        assert_eq!(
            s.scan(&osc("7777;terminal;incomplete"))[0].1,
            ShellMessage::Incomplete
        );
        let found = s.scan(&osc("7777;terminal;complete;0;0;"));
        assert_eq!(
            found[0].1,
            ShellMessage::Completions(Completions::default())
        );
    }

    #[test]
    fn inbox_requests() {
        let inbox = Inbox::create().unwrap();
        let path = inbox.path().to_owned();
        assert_eq!(inbox.submit("echo ü").unwrap(), b"\x1b1");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "echo ü");
        assert_eq!(inbox.complete("Get-Ch", 6).unwrap(), b"\x1b2");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "6\nGet-Ch");
        drop(inbox);
        assert!(!path.exists());
    }

    #[test]
    fn powershell_gets_encoded_script() {
        let (spec, inbox) = with_integration(SpawnSpec::new(r"C:\x\pwsh.exe").arg("-NoLogo"));
        let inbox = inbox.expect("inbox");
        assert_eq!(spec.env, vec![(INBOX_ENV.into(), inbox.path().into())]);
        let args: Vec<_> = spec
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args[..3], ["-NoLogo", "-NoExit", "-EncodedCommand"]);
        // Windows limits a whole command line to 32767 characters.
        assert!(args[3].len() < 30_000, "script too long: {}", args[3].len());
        assert_eq!(encoded_command("ls"), "bABzAA==");

        let (cmd, inbox) = with_integration(SpawnSpec::new("cmd.exe"));
        assert!(cmd.args.is_empty() && inbox.is_none());
        assert!(is_powershell(Path::new(r"C:\x\PowerShell.EXE")));
        assert!(!is_powershell(Path::new("cmd.exe")));
    }
}
