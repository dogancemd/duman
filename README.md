# duman

<img src="duman.png" alt="duman logo" width="96">

**A fast, native terminal for Windows.**

I built duman because I wanted one fast terminal on Windows: quick to open,
quick to draw, with the tabs, splits and command line editing I use every
day. It is written in Rust and renders on the GPU.

![duman with two tabs and a split pane](docs/images/screenshot.png)

## Features

- **GPU rendering**: DirectX 11 and DirectWrite through [GPUI](https://gpui.rs);
  the first frame is up in about half a second.
- **Accurate terminal emulation** from
  [`libghostty-vt`](https://github.com/ghostty-org/ghostty), over ConPTY.
- **Tabs and split panes**: horizontal tab strip or a vertical sidebar that
  collapses to a numbered rail; new tabs and panes open in the current folder.
- **Profiles**: PowerShell, Windows PowerShell, Command Prompt and every
  WSL distribution are found automatically; each profile can have its own
  font, colors and wallpaper. Pick one from the `▾` menu next to `+`, and
  edit or add them under *Settings → Profiles*.
- **Command line editor for PowerShell**: edit the prompt like a text box
  (click to place the caret, select, copy/paste, undo, multi-line), with
  PowerShell completion and history. Programs like `vim` or `ssh` still get
  raw keys.
- **Git status bar**: inside a repository, the bar under the terminal shows
  the branch, ahead/behind counts, changed files and stashes. Click the
  branch to list the other branches and switch to one; when local changes
  are in the way, stash them, bring them along or commit first.
- **Mouse and clipboard**: selection (including rectangular), mouse
  reporting, bracketed paste.
- **Settings page** with live preview: color themes (Tokyo Night, Dracula,
  Catppuccin, Nord, Gruvbox and more), fonts, cursor style, background
  image, and rebindable shortcuts. Saved to `%APPDATA%\duman\settings.json`.

Status: early prototype. See [docs/usage.md](docs/usage.md) for every key,
setting and known limitation.

## Build

Windows x64 only. You need Rust (MSVC; the version is pinned in
`rust-toolchain.toml`), Visual Studio Build Tools with "Desktop development
with C++", Zig 0.17 and the Windows SDK. The setup script checks these and
installs Zig if it is missing:

```powershell
.\scripts\setup.ps1
```

Build and run a release build:

```powershell
.\scripts\build.ps1 -Release
```

```powershell
.\target\release\duman.exe
```

`.\scripts\build.ps1 -Check` runs fmt, clippy and the tests. The first build
downloads the pinned Ghostty source.

## Common keys

| Keys | Action |
|---|---|
| Ctrl+Shift+T | New tab |
| Ctrl+Shift+D / Ctrl+Shift+E | Split right / down |
| Ctrl+Alt+Arrow | Move focus between panes |
| Ctrl+Shift+W | Close pane |
| Ctrl+Tab, Ctrl+1 … Ctrl+9 | Switch tabs |
| Ctrl+B | Collapse or expand the tab sidebar |
| Ctrl+, | Settings |
| Ctrl+Shift+C / Ctrl+Shift+V | Copy / paste |

All of them can be changed in Settings → Shortcuts.

## Project layout

```
crates/pty       ConPTY process and I/O
crates/terminal  libghostty-vt adapter, sessions, shell integration
crates/app       GPUI window, tabs, panes, settings -> duman.exe
docs/            usage guide, architecture notes, smoke test
```

Not affiliated with Ghostty. Licensed under MIT or Apache-2.0.
