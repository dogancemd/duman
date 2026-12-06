# terminal (working name)

<img src="Terminal_logo.png" alt="terminal logo" width="96">

A native, GPU-accelerated terminal emulator for Windows x64, built in Rust on
[`libghostty-vt`](https://github.com/ghostty-org/ghostty) (terminal
emulation), [GPUI](https://gpui.rs) (window, GPU drawing, text) and
`portable-pty` (ConPTY). Not affiliated with Ghostty.

**Status: early prototype** — tabs, split panes, a settings page,
selection, clipboard, mouse reporting and a Warp-style command line editor
for PowerShell work (Phase 4, in progress). See `terminal_implementation_plan.md` for the roadmap and
`docs/architecture/0001-stack.md` for the confirmed stack, versions and known
limitations.

## Requirements (Windows x64)

| Tool | Version | Notes |
|---|---|---|
| Rust | 1.100.0, MSVC host | pinned by `rust-toolchain.toml` |
| Visual Studio Build Tools | 2022+ | "Desktop development with C++" |
| Zig | 0.17.x | required by libghostty-vt's build script |
| Windows SDK | 10/11 (any version with `fxc.exe`) | GPUI's shaders are precompiled in debug and release builds; `build.ps1` finds it, or set `GPUI_FXC_PATH` |
| Git, network | — | first build fetches the pinned Ghostty source |

```powershell
.\scripts\setup.ps1
```

## Build and run

```powershell
.\scripts\build.ps1
```

```powershell
.\target\debug\terminal.exe
```

Release build (GUI subsystem, no console window):

```powershell
.\scripts\build.ps1 -Release
```

Manual equivalent: put `zig` 0.17 on `PATH`, set `GPUI_FXC_PATH` to an
x64 `fxc.exe` (unless the SDK is 10.0.26100.0), then
`cargo build -p terminal-app`.

## Checks

```powershell
.\scripts\build.ps1 -Check
```

runs `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`
and `cargo test --workspace`. The test suite includes headless VT fixtures
(no window, no PTY) and real ConPTY integration tests that start `cmd.exe`
and PowerShell.

Interactive smoke test: [docs/smoke-test.md](docs/smoke-test.md).

## Layout

```
crates/pty       ConPTY spawn and blocking I/O threads (no UI, no Ghostty)
crates/terminal  Ghostty adapter, owned render snapshots, session worker (no UI)
crates/app       GPUI window, terminal view/element, input routing -> terminal.exe
docs/            ADRs and test procedures
scripts/         setup / build helpers
```

## Input editor (PowerShell)

While PowerShell waits at its prompt, the command line is edited by the
terminal itself, like a text box: click to place the caret, drag or
Shift+arrows to select, Ctrl+C/X/V to copy, cut and paste, Ctrl+Z to undo.
Only the finished command is sent to the shell. As soon as a command runs,
keys go to it unchanged again, so `vim`, `ssh`, `python`, nested shells and
`cmd.exe` behave exactly as in any terminal.

| Key | Action |
|---|---|
| Enter | Run the command (an unfinished block such as `if ($x) {` gets a new line instead) |
| Shift+Enter | New line |
| Tab, Ctrl+Space | Complete (PowerShell's own completion); Tab / Shift+Tab or Up / Down cycle, Enter accepts, Escape reverts |
| Left / Right, Ctrl+Left / Ctrl+Right | Move by character / word (add Shift to select) |
| Home / End, Ctrl+Home / Ctrl+End | Line start/end, text start/end (add Shift to select) |
| Up / Down | Move between lines; on the first/last line, browse history (filtered by what you typed) |
| Backspace / Delete (+Ctrl) | Delete a character (word) or the selection |
| Ctrl+A | Select all of the command |
| Ctrl+C | Copy the selection; without one, clear the line |
| Ctrl+X / Ctrl+V | Cut / paste |
| Ctrl+Z, Ctrl+Y / Ctrl+Shift+Z | Undo, redo |
| Escape | Close the completion list, clear the selection, or clear the line |
| Ctrl+L | Clear the screen (handled by PowerShell) |
| PageUp / PageDown | Scroll the terminal |
| Mouse | Click places the caret, drag selects, double-click selects a word, triple-click all, Shift+click extends |

History comes from PSReadLine's history file, and commands you run are
saved there as usual. Text typed while a command is still running is
picked up by the editor when the prompt returns.

How it works: the app starts PowerShell with a small integration script
(`crates/terminal/shell/pwsh.ps1`, passed with `-EncodedCommand`, so no file
is run and the execution policy does not apply). The script marks the prompt
with a private escape sequence and adds PSReadLine key handlers that run or
complete a command the app has written to a per-session file in `%TEMP%`.
See [ADR 0002](docs/architecture/0002-input-editor.md).

Set `TERMINAL_INPUT_EDITOR=0` to turn the editor off and use PSReadLine
directly. Other shells (`cmd.exe`, WSL) always get raw input.

## Tabs

Each tab runs its own shell. A new tab starts in the directory of the tab
you opened it from (PowerShell with the integration reports it at each
prompt). When a tab's shell exits, the tab closes; closing the last tab
quits.

| Input | Action |
|---|---|
| Ctrl+Shift+T, `+` button | New tab |
| Ctrl+Shift+W | Close the focused pane (the tab, if it has one pane) |
| `×` on a tab, middle click on a tab | Close the tab with all its panes |
| Ctrl+Shift+D / Ctrl+Shift+E | Split the focused pane right / down |
| Ctrl+Alt+Arrow, click a pane | Focus the pane in that direction |
| Ctrl+Alt+Shift+Arrow | Move the nearest divider that way |
| Drag a divider | Resize the panes on either side; double-click it to even them out |
| Ctrl+Shift+Enter | Show the focused pane alone, and back |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous tab |
| Ctrl+1 … Ctrl+8, Ctrl+9 | Go to tab 1–8, last tab |
| Click a tab | Switch to it |
| Ctrl+, or the gear button | Open / close settings (Esc also closes) |
| Ctrl+B | Collapse the tab sidebar to a narrow rail of numbered tab buttons, or expand it again (vertical layout only; otherwise Ctrl+B goes to the shell) |
| Drag the sidebar's right edge | Resize the sidebar; double-click the edge to reset |

These are the default keys; every shortcut can be changed (see
[Shortcuts](#shortcuts)). By default, tab shortcuts never fire with Alt
held, so AltGr combinations (Ctrl+Alt on Windows) still type characters;
only the arrow keys use Ctrl+Alt. In a tab with one pane, the pane
shortcuts (Ctrl+Shift+Enter, Ctrl+Alt(+Shift)+Arrow) go to the shell.

A tab can be split into panes, each running its own shell (like Warp).
A new pane starts where the focused one is (per *New tabs open in*), the
tab shows the focused pane's title, and unfocused panes are dimmed. When a
pane's shell exits, the pane closes and its neighbour takes the space.

## Settings

Settings open in place of the terminal and take effect as you click; there
is no Apply button. They are saved to `%APPDATA%\terminal\settings.json`
(the page has a button that opens it). Unknown keys are ignored and missing
ones take their defaults; if the file is not valid JSON, the defaults are
used and the next change overwrites it.

| Setting | Key | Values | Applies |
|---|---|---|---|
| Tab layout | `tab_layout` | `"horizontal"` (strip on top), `"vertical"` (sidebar on the left) | Immediately |
| Tab sidebar | `sidebar_visible` | `true` (full) / `false` (collapsed to a rail; Ctrl+B) | Immediately |
| Sidebar width | `sidebar_width` | 120–600 (drag the edge) | Immediately |
| New tabs open in | `new_tab_directory` | `"current"` (the tab you opened it from), `"home"` | Next new tab |
| Font | `font_family` | An installed family, or `null` for the first of Cascadia Mono, Consolas, Courier New | Immediately |
| Font size | `font_size` | 8–32 | Immediately |
| Input editor | `input_editor` | `true` / `false` (`TERMINAL_INPUT_EDITOR=0` still turns it off) | New tabs |
| Scrollback | `scrollback_lines` | 1,000–100,000 | New tabs |
| Shortcuts | `keybindings` | Changed shortcuts only (see below) | Immediately |

### Shortcuts

The settings page has a **Shortcuts** tab listing every action with its
keys. Press `+` next to an action and then the keys to add one (Esc
cancels); `×` on a key removes it; *Reset* restores an action's defaults
and *Reset all* restores them all. A key already used by another action
moves to the new one, and the page says so. Keys that type or edit text
(letters, Enter, Tab, arrows…) need Ctrl or Alt; function keys work alone.
Keys not bound to an action go to the shell, and the context menu shows
the current keys.

The file stores only the actions you changed. An empty list unbinds an
action; unknown action names and keys that cannot be read are skipped:

```json
"keybindings": {
  "new_tab": ["ctrl+t"],
  "split_left": ["ctrl+shift+l"],
  "toggle_sidebar": []
}
```

Keys are written as modifiers (`ctrl`, `alt`, `shift`, `win`) and a key
joined by `+`: a letter, digit or punctuation (`ctrl+,`, `ctrl++`), `f1`–`f24`,
`enter`, `tab`, `space`, `backspace`, `escape`, `up`/`down`/`left`/`right`,
`home`, `end`, `pageup`, `pagedown`, `insert`, `delete`. Action names:
`toggle_settings`, `new_tab`, `close_pane`, `next_tab`, `previous_tab`,
`select_tab_1` … `select_tab_8`, `select_last_tab`, `toggle_sidebar`,
`split_right`, `split_down`, `split_left`, `split_up`, `toggle_zoom`,
`focus_pane_left`/`right`/`up`/`down`, `resize_pane_left`/`right`/`up`/`down`,
`copy`, `paste`, `select_all`, `scroll_page_up`, `scroll_page_down`,
`scroll_line_up`, `scroll_line_down`. The input editor's own keys (Ctrl+A,
Ctrl+Space, …) are not configurable.

## Mouse and clipboard

| Input | Action |
|---|---|
| Click in the command you are typing | Move the cursor there (input editor; without it, sends arrow keys) |
| Drag | Select text (drag past the top/bottom edge to scroll) |
| Double / triple click | Select word / line |
| Alt + drag | Rectangular selection |
| Ctrl+Shift+C, Ctrl+Insert | Copy selection |
| Ctrl+Shift+V, Shift+Insert | Paste |
| Right click (Shift+right click in apps that use the mouse) | Menu: Copy, Paste, Select all, Split pane right / left / down / up, Maximize pane, Close pane; Esc or a click elsewhere closes it |
| Ctrl+Shift+A | Select all |
| Escape (with a selection) | Clear the selection (not sent to the shell) |
| Wheel, Ctrl+Shift+PageUp/PageDown/Up/Down | Scroll through scrollback |
| Right edge | A scrollbar appears while scrolling or when the pointer is near the edge, and fades out after about a second; drag the thumb, or click the track to jump there |

Without the input editor (other shells, or inside a running program),
click-to-move works on the cursor's line (and lines it wrapped onto) on the
normal screen. The terminal cannot tell typed input from other text without
shell integration, so a click there also sends arrows to a running program.
Moving right stops at the end of the text and before dim text, so clicking
PSReadLine's grey suggestion does not accept it.

Outside the input editor, Ctrl+C is never copy; it always reaches the
program. When a program enables
mouse reporting (e.g. `htop`, `vim` with `mouse=a`), clicks, drags and the
wheel go to the program; hold Shift to select instead. On the alternate
screen without mouse reporting, the wheel sends arrow keys (mode 1007).
Pasting text with line breaks asks first unless the program enabled
bracketed paste. Focus changes are reported to programs that ask (mode 1004).

## Current limitations (known, not hidden)

- No scrollback search yet.
- The multiline paste warning is always on (configuration arrives in a later
  phase).
- Bold is drawn with the bold face of the same family; faint is 60% alpha;
  underline variants other than curly draw as single lines.
- Output does not rejoin when a pane gets wider if the program ended its
  lines itself (PowerShell tables are formatted for the width at the time
  they ran). While a pane is being resized, the shell is told the new size
  only once it has stayed the same for 150 ms, because each ConPTY resize
  reflows its buffer and can smear colored backgrounds.
- Input editor: PowerShell only; no Ctrl+R history search yet; no syntax
  colors. Characters outside the console code page (e.g. `✓`) are echoed in
  the scrollback as PSReadLine draws them (best-fit substitutes) unless the
  console output encoding is UTF-8; the command itself receives them
  correctly. A custom prompt sees `$?` as true (its exit-status color may be
  wrong).
- Interactive behavior (typing, IME, live resize, DPI changes) has not yet
  been signed off by a person on the keyboard — see the smoke test.
