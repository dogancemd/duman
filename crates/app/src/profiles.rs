//! Tab profiles: a shell to run plus how its terminal looks. Until the user
//! edits the list, it is built from the shells found on this PC
//! (PowerShell 7, Windows PowerShell, Command Prompt and each WSL
//! distribution), so newly installed ones show up by themselves.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use terminal_core::{SpawnSpec, find_executable};

use crate::appearance::AppearanceOverrides;

/// What a profile runs. Stored as `{ "type": "wsl", "distribution": "Ubuntu" }`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(clippy::enum_variant_names)] // the products are called that
pub enum Shell {
    /// PowerShell 7 (`pwsh.exe`).
    #[serde(rename = "powershell")]
    PowerShell,
    /// Windows PowerShell 5.1 (`powershell.exe`).
    #[serde(rename = "windows_powershell")]
    WindowsPowerShell,
    /// Command Prompt (`cmd.exe`).
    Cmd,
    /// A WSL distribution; `None` is the one WSL marks as default.
    Wsl {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        distribution: Option<String>,
    },
    /// Any other program.
    Custom {
        command: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
    },
}

/// The kinds of shell, for pickers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellKind {
    PowerShell,
    WindowsPowerShell,
    Cmd,
    Wsl,
    Custom,
}

impl ShellKind {
    pub const ALL: [ShellKind; 5] = [
        ShellKind::PowerShell,
        ShellKind::WindowsPowerShell,
        ShellKind::Cmd,
        ShellKind::Wsl,
        ShellKind::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ShellKind::PowerShell => "PowerShell",
            ShellKind::WindowsPowerShell => "Windows PowerShell",
            ShellKind::Cmd => "Command Prompt",
            ShellKind::Wsl => "WSL",
            ShellKind::Custom => "Custom",
        }
    }

    /// Whether this PC can run it (a custom command is checked at launch).
    pub fn installed(self) -> bool {
        let found = |name: &str| find_executable(name).is_some();
        match self {
            ShellKind::PowerShell => found("pwsh.exe"),
            ShellKind::WindowsPowerShell => found("powershell.exe"),
            ShellKind::Cmd => found("cmd.exe"),
            ShellKind::Wsl => found("wsl.exe") && !wsl_distributions().is_empty(),
            ShellKind::Custom => true,
        }
    }

    /// A fresh shell of this kind, keeping what fits from `old`.
    pub fn shell(self, old: &Shell) -> Shell {
        match self {
            ShellKind::PowerShell => Shell::PowerShell,
            ShellKind::WindowsPowerShell => Shell::WindowsPowerShell,
            ShellKind::Cmd => Shell::Cmd,
            ShellKind::Wsl => match old {
                Shell::Wsl { .. } => old.clone(),
                _ => Shell::Wsl {
                    distribution: wsl_distributions().first().cloned(),
                },
            },
            ShellKind::Custom => match old {
                Shell::Custom { .. } => old.clone(),
                _ => {
                    let (command, args) = old.command_line();
                    Shell::Custom { command, args }
                }
            },
        }
    }
}

impl Shell {
    pub fn kind(&self) -> ShellKind {
        match self {
            Shell::PowerShell => ShellKind::PowerShell,
            Shell::WindowsPowerShell => ShellKind::WindowsPowerShell,
            Shell::Cmd => ShellKind::Cmd,
            Shell::Wsl { .. } => ShellKind::Wsl,
            Shell::Custom { .. } => ShellKind::Custom,
        }
    }

    /// Program and arguments, before the starting directory is added.
    pub fn command_line(&self) -> (String, Vec<String>) {
        let own = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect();
        match self {
            Shell::PowerShell => ("pwsh.exe".into(), own(&["-NoLogo"])),
            Shell::WindowsPowerShell => ("powershell.exe".into(), own(&["-NoLogo"])),
            Shell::Cmd => ("cmd.exe".into(), Vec::new()),
            Shell::Wsl { distribution } => (
                "wsl.exe".into(),
                match distribution {
                    Some(d) => vec!["-d".into(), d.clone()],
                    None => Vec::new(),
                },
            ),
            Shell::Custom { command, args } => (command.trim().to_owned(), args.clone()),
        }
    }

    /// A custom command that is really WSL gets WSL's directory handling.
    fn is_wsl(&self) -> bool {
        match self {
            Shell::Wsl { .. } => true,
            Shell::Custom { command, .. } => Path::new(command.trim())
                .file_stem()
                .is_some_and(|s| s.eq_ignore_ascii_case("wsl")),
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    /// Stable name for the settings file (`default_profile`) and the open
    /// terminals; the shown name can change.
    #[serde(default)]
    pub id: String,
    /// Shown in the new-tab menu and as the tab label's fallback.
    pub name: String,
    pub shell: Shell,
    /// Starting directory, overriding "New tabs open in". `~` is the home
    /// directory (for WSL, the Linux one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
    #[serde(default, skip_serializing_if = "AppearanceOverrides::is_empty")]
    pub appearance: AppearanceOverrides,
}

impl Profile {
    pub fn new(id: &str, name: &str, shell: Shell) -> Self {
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            shell,
            directory: None,
            appearance: AppearanceOverrides::default(),
        }
    }

    /// What to run, starting in the profile's own directory, else in
    /// `directory`, else in the home directory.
    pub fn spawn_spec(&self, directory: Option<&Path>) -> SpawnSpec {
        let (program, args) = self.shell.command_line();
        let own_dir = self
            .directory
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty());
        let mut spec = SpawnSpec::new(program);
        if self.shell.is_wsl() {
            // wsl.exe would start in the Windows directory mapped under
            // /mnt; `--cd` takes a Windows or a Linux path, and `~`.
            let explicit = args.iter().any(|a| a == "--cd" || a == "~");
            if !explicit {
                let dir = match (own_dir, directory) {
                    (Some(own), _) => own.to_owned(),
                    (None, Some(dir)) => dir.display().to_string(),
                    (None, None) => "~".to_owned(),
                };
                spec = spec.arg("--cd").arg(dir);
            }
        } else {
            spec.cwd = match own_dir {
                Some(own) => expand_home(own),
                None => directory.map(Path::to_path_buf),
            }
            .filter(|d| d.is_dir());
        }
        for arg in args {
            spec = spec.arg(arg);
        }
        spec
    }
}

/// `~` and `~\...` relative to `%USERPROFILE%`.
fn expand_home(dir: &str) -> Option<PathBuf> {
    let dir = dir.trim();
    match dir.strip_prefix('~') {
        Some(rest) => {
            let home = PathBuf::from(std::env::var_os("USERPROFILE")?);
            let rest = rest.trim_start_matches(['\\', '/']);
            Some(if rest.is_empty() {
                home
            } else {
                home.join(rest)
            })
        }
        None if dir.is_empty() => None,
        None => Some(PathBuf::from(dir)),
    }
}

/// Arguments typed on one line: split at spaces, `"..."` keeps spaces.
pub fn split_args(line: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut started = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    args.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            c => {
                current.push(c);
                started = true;
            }
        }
    }
    if started {
        args.push(current);
    }
    args
}

/// The opposite of [`split_args`], for showing arguments in a text field.
pub fn join_args(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            if a.is_empty() || a.chars().any(char::is_whitespace) {
                format!("\"{a}\"")
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Lower-case letters, digits and dashes.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-').to_owned();
    if out.is_empty() {
        "profile".into()
    } else {
        out
    }
}

/// `base`, or `base-2`, `base-3`, ... whichever is not taken.
pub fn unique_id(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_owned();
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|id| !taken(id))
        .expect("an unused id")
}

/// `name`, or `name 2`, `name 3`, ... whichever no profile has.
pub fn unique_name(name: &str, profiles: &[Profile]) -> String {
    let taken = |n: &str| profiles.iter().any(|p| p.name.eq_ignore_ascii_case(n));
    if !taken(name) {
        return name.to_owned();
    }
    (2..)
        .map(|n| format!("{name} {n}"))
        .find(|n| !taken(n))
        .expect("an unused name")
}

/// The shells found on this PC, found once.
pub fn detected() -> &'static [Profile] {
    static DETECTED: OnceLock<Vec<Profile>> = OnceLock::new();
    DETECTED.get_or_init(|| {
        let found = detect();
        tracing::info!(
            profiles = ?found.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            "detected shells"
        );
        found
    })
}

fn detect() -> Vec<Profile> {
    let mut found = Vec::new();
    for kind in [
        ShellKind::PowerShell,
        ShellKind::WindowsPowerShell,
        ShellKind::Cmd,
    ] {
        if kind.installed() {
            let shell = kind.shell(&Shell::Cmd);
            found.push(Profile::new(&slug(kind.label()), kind.label(), shell));
        }
    }
    if find_executable("wsl.exe").is_some() {
        for distro in wsl_distributions() {
            let shell = Shell::Wsl {
                distribution: Some(distro.clone()),
            };
            found.push(Profile::new(
                &format!("wsl-{}", slug(distro)),
                distro,
                shell,
            ));
        }
    }
    if found.is_empty() {
        found.push(Profile::new("cmd", "Command Prompt", Shell::Cmd));
    }
    found
}

/// Installed WSL distributions, the default one first, found once. Read
/// from the registry (as Windows Terminal does) rather than
/// `wsl.exe --list`, which is slow and may start the WSL service.
pub fn wsl_distributions() -> &'static [String] {
    static DISTROS: OnceLock<Vec<String>> = OnceLock::new();
    DISTROS.get_or_init(read_wsl_distributions)
}

#[cfg(windows)]
fn read_wsl_distributions() -> Vec<String> {
    const LXSS: &str = r"Software\Microsoft\Windows\CurrentVersion\Lxss";
    let Ok(root) = windows_registry::CURRENT_USER.open(LXSS) else {
        return Vec::new();
    };
    let default = root.get_string("DefaultDistribution").ok();
    let Ok(keys) = root.keys() else {
        return Vec::new();
    };
    let mut distros: Vec<(bool, String)> = keys
        .filter_map(|guid| {
            let key = root.open(&guid).ok()?;
            let name = key.get_string("DistributionName").ok()?;
            // 1 = installed; others are being installed or removed.
            let installed = key.get_u32("State").map_or(true, |s| s == 1);
            let is_default = default
                .as_deref()
                .is_some_and(|d| d.eq_ignore_ascii_case(&guid));
            (installed && !is_hidden_distro(&name)).then_some((is_default, name))
        })
        .collect();
    // Default first; the rest keep the registry order.
    distros.sort_by_key(|(is_default, _)| !is_default);
    distros.into_iter().map(|(_, name)| name).collect()
}

#[cfg(not(windows))]
fn read_wsl_distributions() -> Vec<String> {
    Vec::new()
}

/// Docker Desktop's internal distributions are not shells to open.
fn is_hidden_distro(name: &str) -> bool {
    name.trim().is_empty() || name.to_ascii_lowercase().starts_with("docker-desktop")
}

/// The profile with this id (or, for hand-edited files, this name), else
/// the first one.
pub fn pick<'a>(all: &'a [Profile], key: Option<&str>) -> Option<&'a Profile> {
    key.and_then(|k| {
        all.iter()
            .find(|p| p.id == k)
            .or_else(|| all.iter().find(|p| p.name.eq_ignore_ascii_case(k)))
    })
    .or_else(|| all.first())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(spec: &SpawnSpec) -> Vec<String> {
        spec.args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    fn wsl(distro: &str) -> Profile {
        Profile::new(
            "u",
            distro,
            Shell::Wsl {
                distribution: Some(distro.into()),
            },
        )
    }

    #[test]
    fn command_lines() {
        let line = |s: Shell| s.command_line();
        assert_eq!(line(Shell::PowerShell).0, "pwsh.exe");
        assert_eq!(line(Shell::WindowsPowerShell).0, "powershell.exe");
        assert_eq!(line(Shell::Cmd), ("cmd.exe".into(), vec![]));
        assert_eq!(
            line(Shell::Wsl { distribution: None }),
            ("wsl.exe".into(), vec![])
        );
        assert_eq!(
            line(Shell::Custom {
                command: " bash.exe ".into(),
                args: vec!["-l".into()]
            }),
            ("bash.exe".into(), vec!["-l".into()])
        );
    }

    #[test]
    fn wsl_starts_in_the_linux_home_or_the_given_directory() {
        let ubuntu = wsl("Ubuntu");
        let spec = ubuntu.spawn_spec(None);
        assert_eq!(args(&spec), ["--cd", "~", "-d", "Ubuntu"]);
        assert_eq!(spec.cwd, None);

        let spec = ubuntu.spawn_spec(Some(Path::new(r"C:\work")));
        assert_eq!(args(&spec), ["--cd", r"C:\work", "-d", "Ubuntu"]);

        let own = Profile {
            directory: Some("/srv".into()),
            ..ubuntu.clone()
        };
        assert_eq!(
            args(&own.spawn_spec(Some(Path::new(r"C:\work")))),
            ["--cd", "/srv", "-d", "Ubuntu"]
        );

        // A custom wsl command line: its own `~` wins.
        let custom = Profile::new(
            "c",
            "root",
            Shell::Custom {
                command: "wsl.exe".into(),
                args: split_args("~ -d Ubuntu -u root"),
            },
        );
        assert_eq!(
            args(&custom.spawn_spec(None)),
            ["~", "-d", "Ubuntu", "-u", "root"]
        );
    }

    #[test]
    fn windows_shells_start_in_an_existing_directory() {
        let cmd = Profile::new("cmd", "Command Prompt", Shell::Cmd);
        let here = std::env::current_dir().unwrap();
        let spec = cmd.spawn_spec(Some(&here));
        assert_eq!(spec.cwd.as_deref(), Some(here.as_path()));
        assert!(args(&spec).is_empty());

        let spec = cmd.spawn_spec(Some(Path::new(r"C:\definitely\not\here")));
        assert_eq!(spec.cwd, None);

        let pwsh = Profile {
            directory: Some(here.display().to_string()),
            ..Profile::new("p", "PowerShell", Shell::PowerShell)
        };
        let spec = pwsh.spawn_spec(Some(Path::new(r"C:\elsewhere")));
        assert_eq!(spec.cwd.as_deref(), Some(here.as_path()));
        assert_eq!(args(&spec), ["-NoLogo"]);
    }

    #[test]
    fn home_expansion() {
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
        assert_eq!(expand_home("~"), home);
        assert_eq!(expand_home(r"~\src"), home.map(|h| h.join("src")));
        assert_eq!(expand_home(""), None);
        assert_eq!(expand_home(r"D:\x"), Some(PathBuf::from(r"D:\x")));
    }

    #[test]
    fn argument_lines() {
        assert_eq!(split_args(r#"-i  -l "a b" """#), ["-i", "-l", "a b", ""]);
        assert!(split_args("   ").is_empty());
        let args = split_args(r#"-d Ubuntu --cd "C:\My Files""#);
        assert_eq!(join_args(&args), r#"-d Ubuntu --cd "C:\My Files""#);
    }

    #[test]
    fn ids_and_names() {
        assert_eq!(slug("Windows PowerShell"), "windows-powershell");
        assert_eq!(slug("Ubuntu-22.04"), "ubuntu-22-04");
        assert_eq!(slug("!!"), "profile");
        let taken = ["cmd", "cmd-2"];
        assert_eq!(unique_id("cmd", |id| taken.contains(&id)), "cmd-3");
        assert_eq!(unique_id("x", |id| taken.contains(&id)), "x");
        let profiles = [Profile::new("a", "Ubuntu", Shell::Cmd)];
        assert_eq!(unique_name("ubuntu", &profiles), "ubuntu 2");
        assert_eq!(unique_name("Debian", &profiles), "Debian");
    }

    #[test]
    fn picking_by_id_or_name() {
        let all = [
            Profile::new("powershell", "PowerShell", Shell::PowerShell),
            Profile::new("cmd", "Command Prompt", Shell::Cmd),
        ];
        assert_eq!(pick(&all, Some("cmd")).unwrap().id, "cmd");
        assert_eq!(pick(&all, Some("command prompt")).unwrap().id, "cmd");
        assert_eq!(pick(&all, Some("missing")).unwrap().id, "powershell");
        assert_eq!(pick(&all, None).unwrap().id, "powershell");
        assert!(pick(&[], None).is_none());
    }

    #[test]
    fn switching_kind_keeps_what_fits() {
        let custom = ShellKind::Custom.shell(&Shell::Cmd);
        assert_eq!(
            custom,
            Shell::Custom {
                command: "cmd.exe".into(),
                args: vec![]
            }
        );
        let ubuntu = Shell::Wsl {
            distribution: Some("Ubuntu".into()),
        };
        assert_eq!(ShellKind::Wsl.shell(&ubuntu), ubuntu);
        assert_eq!(ShellKind::Cmd.shell(&ubuntu), Shell::Cmd);
    }

    #[test]
    fn docker_distributions_are_hidden() {
        assert!(is_hidden_distro("docker-desktop"));
        assert!(is_hidden_distro("docker-desktop-data"));
        assert!(!is_hidden_distro("Ubuntu"));
    }

    #[test]
    fn serde_shape() {
        let p: Profile = serde_json::from_str(
            r#"{ "name": "Git Bash", "shell": { "type": "custom", "command": "bash.exe" } }"#,
        )
        .unwrap();
        assert_eq!(p.id, "");
        assert!(p.appearance.is_empty());
        assert_eq!(
            serde_json::to_string(&p).unwrap(),
            r#"{"id":"","name":"Git Bash","shell":{"type":"custom","command":"bash.exe"}}"#
        );
        let p: Profile = serde_json::from_str(
            r#"{ "name": "U", "shell": { "type": "wsl" }, "appearance": { "font_size": 16 } }"#,
        )
        .unwrap();
        assert_eq!(p.shell, Shell::Wsl { distribution: None });
        assert_eq!(p.appearance.font_size, Some(16.));
    }
}
