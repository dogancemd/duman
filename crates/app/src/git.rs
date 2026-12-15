//! Git state of a terminal's working directory, for the status bar: the
//! branch, how far it is from its upstream and how many files changed.
//!
//! [`probe`] runs `git status` and blocks; call it off the UI thread. When
//! git is not installed (or refuses the repository) the branch is still read
//! from `HEAD`, without the counts.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Head {
    Branch(String),
    /// Detached HEAD at this (abbreviated) commit.
    Detached(String),
    /// A new repository or orphan branch with no commits yet.
    Unborn(String),
}

impl Head {
    pub fn name(&self) -> &str {
        match self {
            Head::Branch(n) | Head::Detached(n) | Head::Unborn(n) => n,
        }
    }
}

/// Files that differ, by where they differ. A file can count as both staged
/// and modified.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub staged: u32,
    pub modified: u32,
    pub untracked: u32,
    pub conflicted: u32,
}

impl Changes {
    pub fn is_clean(&self) -> bool {
        *self == Changes::default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitStatus {
    /// Top of the working tree.
    pub root: PathBuf,
    pub head: Head,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// `None` when git could not be run; only the branch is known.
    pub changes: Option<Changes>,
    /// Entries in the stash.
    pub stashes: u32,
}

impl GitStatus {
    /// `dir` relative to the working tree, under the repository's name:
    /// `repo/sub/dir`.
    pub fn location(&self, dir: &Path) -> String {
        let name = self.root.file_name().map_or_else(
            || self.root.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        match dir.strip_prefix(&self.root) {
            Ok(rel) if rel.as_os_str().is_empty() => name,
            Ok(rel) => format!("{name}/{}", rel.to_string_lossy().replace('\\', "/")),
            Err(_) => name,
        }
    }
}

/// The git state of `dir`, or `None` when it is not inside a working tree.
pub fn probe(dir: &Path) -> Option<GitStatus> {
    let (root, git_dir) = find_repo(dir)?;
    if let Some(status) = run_git_status(dir).and_then(|out| parse_porcelain(&out, root.clone())) {
        return Some(status);
    }
    Some(GitStatus {
        head: read_head(&git_dir)?,
        root,
        upstream: None,
        ahead: 0,
        behind: 0,
        changes: None,
        stashes: 0,
    })
}

/// The working tree containing `dir` and its git directory. `.git` is a
/// directory, or in worktrees and submodules a file naming the directory.
fn find_repo(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    for root in dir.ancestors() {
        let dot_git = root.join(".git");
        if dot_git.is_dir() {
            return Some((root.to_owned(), dot_git));
        }
        if dot_git.is_file() {
            let text = std::fs::read_to_string(&dot_git).ok()?;
            let target = text.trim().strip_prefix("gitdir:")?.trim();
            return Some((root.to_owned(), root.join(target)));
        }
    }
    None
}

fn read_head(git_dir: &Path) -> Option<Head> {
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim();
    Some(match head.strip_prefix("ref:") {
        Some(r) => {
            let r = r.trim();
            Head::Branch(r.strip_prefix("refs/heads/").unwrap_or(r).to_owned())
        }
        None => Head::Detached(head.chars().take(7).collect()),
    })
}

fn run_git_status(dir: &Path) -> Option<String> {
    match git(
        dir,
        &["status", "--porcelain=v2", "--branch", "--show-stash"],
    ) {
        Ok(out) => Some(out),
        Err(e) => {
            tracing::debug!(dir = %dir.display(), "git status failed: {e}");
            None
        }
    }
}

/// Run git in `dir` without a console window or prompts. The error is
/// git's own message.
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("--no-optional-locks")
        .args(args)
        .current_dir(dir)
        // Never wait for a credential or pager prompt.
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // This is a GUI process: without this, each run flashes a console.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().map_err(|e| format!("Cannot run git: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(match err.is_empty() {
            true => format!("git failed ({})", out.status),
            false => err,
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A branch for the branch list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    /// `main`, or `origin/main` for a remote one.
    pub name: String,
    pub remote: bool,
    /// Checked out here.
    pub current: bool,
    /// Last commit, relative: "3 days ago".
    pub when: String,
}

/// The repository's branches, most recently committed first: local ones,
/// then remote ones that no local branch tracks. Blocks; run it off the UI
/// thread.
pub fn list_branches(dir: &Path) -> Result<Vec<Branch>, String> {
    let out = git(
        dir,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(HEAD)%00%(refname)%00%(upstream:short)%00%(committerdate:relative)",
            "refs/heads",
            "refs/remotes",
        ],
    )?;
    Ok(parse_branches(&out))
}

/// What to do with uncommitted changes when switching branches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchMode {
    /// Keep them if they do not collide with the other branch; otherwise
    /// git refuses.
    Plain,
    /// Stash them (untracked files too) first; they stay in the stash.
    Stash,
    /// Carry them over, merging where the branches differ
    /// (`git switch --merge`); collisions become conflicts.
    Merge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitchError {
    /// Git's message.
    pub message: String,
    /// The working tree has changes, so stashing or carrying them over may
    /// let the switch go through.
    pub dirty: bool,
}

/// Check out `branch` in the repository at `dir`. A remote branch gets a
/// local branch that tracks it. Blocks; run it off the UI thread.
pub fn switch(dir: &Path, branch: &Branch, mode: SwitchMode) -> Result<(), SwitchError> {
    let fail = |message: String| SwitchError {
        message,
        dirty: false,
    };
    let mut args = vec!["switch"];
    if mode == SwitchMode::Merge {
        args.push("--merge");
    }
    if branch.remote {
        args.push("--track");
    }
    args.push(&branch.name);
    let stashed = match mode {
        SwitchMode::Stash => {
            let before = stash_top(dir);
            let note = format!("duman: before switching to {}", branch.name);
            git(dir, &["stash", "push", "--include-untracked", "-m", &note]).map_err(fail)?;
            // Nothing to stash leaves the stash as it was.
            stash_top(dir) != before
        }
        _ => false,
    };
    let Err(mut message) = git(dir, &args) else {
        return Ok(());
    };
    if stashed && let Err(e) = git(dir, &["stash", "pop"]) {
        message +=
            &format!("\nRestoring the stashed changes failed; they are still in the stash.\n{e}");
    }
    let dirty = git(dir, &["status", "--porcelain"]).is_ok_and(|out| !out.trim().is_empty());
    Err(SwitchError { message, dirty })
}

/// The newest stash entry's commit, `None` when the stash is empty.
fn stash_top(dir: &Path) -> Option<String> {
    git(dir, &["rev-parse", "--quiet", "--verify", "refs/stash"]).ok()
}

fn parse_branches(out: &str) -> Vec<Branch> {
    let mut local = Vec::new();
    let mut remote = Vec::new();
    let mut tracked = Vec::new();
    for line in out.lines() {
        let mut f = line.split('\0');
        let (Some(head), Some(refname), Some(upstream), Some(when)) =
            (f.next(), f.next(), f.next(), f.next())
        else {
            continue;
        };
        if let Some(name) = refname.strip_prefix("refs/heads/") {
            if !upstream.is_empty() {
                tracked.push(upstream.to_owned());
            }
            local.push(Branch {
                name: name.to_owned(),
                remote: false,
                current: head == "*",
                when: when.to_owned(),
            });
        } else if let Some(name) = refname.strip_prefix("refs/remotes/") {
            // `origin/HEAD` only names the remote's default branch.
            if name.ends_with("/HEAD") {
                continue;
            }
            remote.push(Branch {
                name: name.to_owned(),
                remote: true,
                current: false,
                when: when.to_owned(),
            });
        }
    }
    remote.retain(|b| !tracked.contains(&b.name));
    local.extend(remote);
    local
}

/// Parse `git status --porcelain=v2 --branch`.
fn parse_porcelain(out: &str, root: PathBuf) -> Option<GitStatus> {
    let mut oid = None;
    let mut head = None;
    let mut status = GitStatus {
        root,
        head: Head::Detached(String::new()),
        upstream: None,
        ahead: 0,
        behind: 0,
        changes: Some(Changes::default()),
        stashes: 0,
    };
    let mut changes = Changes::default();
    for line in out.lines() {
        if let Some(header) = line.strip_prefix("# ") {
            let (key, value) = header.split_once(' ').unwrap_or((header, ""));
            match key {
                "branch.oid" => oid = Some(value.to_owned()),
                "branch.head" => head = Some(value.to_owned()),
                "branch.upstream" => status.upstream = Some(value.to_owned()),
                "stash" => status.stashes = value.parse().unwrap_or(0),
                "branch.ab" => {
                    for part in value.split_whitespace() {
                        if let Some(n) = part.strip_prefix('+') {
                            status.ahead = n.parse().unwrap_or(0);
                        } else if let Some(n) = part.strip_prefix('-') {
                            status.behind = n.parse().unwrap_or(0);
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        let mut fields = line.splitn(3, ' ');
        match (fields.next(), fields.next()) {
            (Some("1" | "2"), Some(xy)) => {
                let mut xy = xy.chars();
                if xy.next().is_some_and(|c| c != '.') {
                    changes.staged += 1;
                }
                if xy.next().is_some_and(|c| c != '.') {
                    changes.modified += 1;
                }
            }
            (Some("u"), _) => changes.conflicted += 1,
            (Some("?"), _) => changes.untracked += 1,
            _ => {}
        }
    }
    let head = head?;
    let oid = oid.unwrap_or_default();
    status.head = if head == "(detached)" {
        Head::Detached(oid.chars().take(7).collect())
    } else if oid == "(initial)" {
        Head::Unborn(head)
    } else {
        Head::Branch(head)
    };
    status.changes = Some(changes);
    Some(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_branch_and_counts() {
        let out = "\
# branch.oid 0123456789abcdef0123456789abcdef01234567
# branch.head main
# branch.upstream origin/main
# branch.ab +2 -1
# stash 3
1 M. N... 100644 100644 100644 aaa bbb src/a.rs
1 .M N... 100644 100644 100644 aaa bbb src/b.rs
1 MM N... 100644 100644 100644 aaa bbb src/c.rs
2 R. N... 100644 100644 100644 aaa bbb R100 new.rs\told.rs
u UU N... 100644 100644 100644 100644 aaa bbb ccc both.rs
? notes.txt
? scratch/
! target/
";
        let s = parse_porcelain(out, PathBuf::from("/r")).unwrap();
        assert_eq!(s.head, Head::Branch("main".into()));
        assert_eq!(s.upstream.as_deref(), Some("origin/main"));
        assert_eq!((s.ahead, s.behind), (2, 1));
        assert_eq!(s.stashes, 3);
        assert_eq!(
            s.changes,
            Some(Changes {
                staged: 3,
                modified: 2,
                untracked: 2,
                conflicted: 1,
            })
        );
    }

    #[test]
    fn porcelain_detached_and_unborn() {
        let detached = "# branch.oid 0123456789abcdef\n# branch.head (detached)\n";
        let s = parse_porcelain(detached, PathBuf::from("/r")).unwrap();
        assert_eq!(s.head, Head::Detached("0123456".into()));
        assert!(s.changes.unwrap().is_clean());
        assert_eq!(s.upstream, None);

        let unborn = "# branch.oid (initial)\n# branch.head master\n? a\n";
        let s = parse_porcelain(unborn, PathBuf::from("/r")).unwrap();
        assert_eq!(s.head, Head::Unborn("master".into()));
        assert_eq!(s.changes.unwrap().untracked, 1);
        assert_eq!(parse_porcelain("", PathBuf::from("/r")), None);
    }

    #[test]
    fn branch_list() {
        let out = "\
 \x00refs/heads/feature\x00\x004 hours ago
*\x00refs/heads/main\x00origin/main\x002 days ago
 \x00refs/remotes/origin/HEAD\x00\x002 days ago
 \x00refs/remotes/origin/main\x00\x002 days ago
 \x00refs/remotes/origin/old-idea\x00\x003 weeks ago
";
        let names: Vec<_> = parse_branches(out)
            .into_iter()
            .map(|b| (b.name, b.remote, b.current))
            .collect();
        assert_eq!(
            names,
            [
                ("feature".to_owned(), false, false),
                ("main".to_owned(), false, true),
                ("origin/old-idea".to_owned(), true, false),
            ]
        );
    }

    #[test]
    fn location_in_repo() {
        let s = GitStatus {
            root: PathBuf::from(r"C:\src\repo"),
            head: Head::Branch("main".into()),
            upstream: None,
            ahead: 0,
            behind: 0,
            changes: None,
            stashes: 0,
        };
        assert_eq!(s.location(Path::new(r"C:\src\repo")), "repo");
        assert_eq!(
            s.location(Path::new(r"C:\src\repo\crates\app")),
            "repo/crates/app"
        );
    }

    /// The switch modes against a real repository (skipped without git):
    /// a local change that the other branch also touches blocks a plain
    /// switch; stashing or carrying it over gets through.
    #[test]
    fn switch_modes() {
        if git(&std::env::temp_dir(), &["--version"]).is_err() {
            eprintln!("git not installed; skipped");
            return;
        }
        let base = std::env::temp_dir().join(format!("duman-switch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let repo = base.join("repo");
        std::fs::create_dir_all(&base).unwrap();
        let run = |dir: &Path, args: &[&str]| {
            git(dir, args).unwrap_or_else(|e| panic!("git {args:?}: {e}"));
        };
        let file = |name: &str, text: &str| std::fs::write(repo.join(name), text).unwrap();
        let read = |name: &str| std::fs::read_to_string(repo.join(name)).unwrap();
        let commit = |msg: &str| {
            run(&repo, &["add", "-A"]);
            run(
                &repo,
                &[
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "commit",
                    "-qm",
                    msg,
                ],
            );
        };
        let branch = |name: &str, remote: bool| Branch {
            name: name.into(),
            remote,
            current: false,
            when: String::new(),
        };
        let head = || probe(&repo).unwrap().head;

        run(&base, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
        run(&base, &["clone", "-q", "remote.git", "repo"]);
        run(&repo, &["config", "core.autocrlf", "false"]);
        file("a.txt", "base\n");
        file("b.txt", "base\n");
        commit("base");
        run(&repo, &["push", "-q", "origin", "main"]);
        run(&repo, &["switch", "-qc", "upstream-only"]);
        commit_empty(&repo);
        run(&repo, &["push", "-q", "origin", "upstream-only"]);
        run(&repo, &["switch", "-q", "main"]);
        run(&repo, &["branch", "-qD", "upstream-only"]);
        run(&repo, &["switch", "-qc", "feature"]);
        file("a.txt", "feature\n");
        commit("feature");
        run(&repo, &["switch", "-q", "main"]);

        // a.txt differs on feature, so the change to it is in the way.
        file("a.txt", "mine\n");
        let err = switch(&repo, &branch("feature", false), SwitchMode::Plain).unwrap_err();
        assert!(err.dirty, "{err:?}");
        assert_eq!(head(), Head::Branch("main".into()));

        // b.txt is the same on both branches: carried over cleanly.
        file("a.txt", "base\n");
        file("b.txt", "mine\n");
        switch(&repo, &branch("feature", false), SwitchMode::Merge).unwrap();
        assert_eq!(head(), Head::Branch("feature".into()));
        assert_eq!(read("b.txt"), "mine\n");

        // Stashed, untracked files too; the stash keeps them.
        file("new.txt", "untracked\n");
        switch(&repo, &branch("main", false), SwitchMode::Stash).unwrap();
        assert_eq!(head(), Head::Branch("main".into()));
        assert_eq!(read("b.txt"), "base\n");
        assert!(!repo.join("new.txt").exists());
        assert_eq!(probe(&repo).unwrap().stashes, 1);

        // A remote branch gets a local one that tracks it.
        switch(
            &repo,
            &branch("origin/upstream-only", true),
            SwitchMode::Plain,
        )
        .unwrap();
        let status = probe(&repo).unwrap();
        assert_eq!(status.head, Head::Branch("upstream-only".into()));
        assert_eq!(status.upstream.as_deref(), Some("origin/upstream-only"));

        let _ = std::fs::remove_dir_all(&base);
    }

    fn commit_empty(repo: &Path) {
        git(
            repo,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "x",
            ],
        )
        .unwrap();
    }

    /// Without git, the branch comes from `HEAD`; worktrees point to their
    /// git directory from a `.git` file.
    #[test]
    fn head_file_fallback() {
        let base = std::env::temp_dir().join(format!("duman-git-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let main_git = base.join("main").join(".git");
        std::fs::create_dir_all(&main_git).unwrap();
        std::fs::write(main_git.join("HEAD"), "ref: refs/heads/feature/x\n").unwrap();
        let sub = base.join("main").join("deep").join("er");
        std::fs::create_dir_all(&sub).unwrap();
        let (root, git_dir) = find_repo(&sub).unwrap();
        assert_eq!(root, base.join("main"));
        assert_eq!(read_head(&git_dir), Some(Head::Branch("feature/x".into())));

        let wt_git = base.join("wt-gitdir");
        std::fs::create_dir_all(&wt_git).unwrap();
        std::fs::write(wt_git.join("HEAD"), "0123456789abcdef\n").unwrap();
        let wt = base.join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_git.display())).unwrap();
        let (root, git_dir) = find_repo(&wt).unwrap();
        assert_eq!(root, wt);
        assert_eq!(read_head(&git_dir), Some(Head::Detached("0123456".into())));

        std::fs::remove_dir_all(&base).unwrap();
    }
}
