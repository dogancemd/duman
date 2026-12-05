# Custom Rust Terminal Emulator — Implementation Plan

## 1. Mission and scope

Build an independent, native, GPU-accelerated, highly customizable terminal emulator, initially for Windows x64. Use Ghostty's `libghostty-vt` as the terminal emulation engine, Rust for application logic, GPUI for the user interface and drawing, and `portable-pty` for shell process communication. The result should feel like a minimal Ghostty-style terminal by default, but be configurable into a richer developer workspace.

This is **not** a full Ghostty GUI port. Do not fork Ghostty unless a demonstrated upstream limitation makes it unavoidable. The application must have its own name, branding and configuration schema. It must not require Electron, WebView, WSL, an account, an AI service or an existing Ghostty installation. WSL is an optional shell profile, not a runtime dependency.

Windows is the only required platform for the first release. Keep platform-specific code isolated so Linux and macOS can be added later. Prioritize a stable daily driver over feature count. The user should be able to disable every optional UI component. The working project name is `terminal`; do not treat it as final branding.

### Instructions for the implementation agent

- Read this entire specification before making architectural changes. Inspect the existing repository, if any, and preserve unrelated user changes.
- Start with Phase 0; do not scaffold the entire application before validating the dependency combination on Windows.
- Verify current upstream APIs, compatible versions, licensing, build flags and target triples using the official repositories. Pin exact versions or revisions and commit the lockfile. Do not invent upstream API methods or assume example code below compiles unchanged.
- Treat all interfaces and configuration examples in this document as proposed application-owned contracts, not verified upstream signatures.
- Work in small, reviewable increments. At the end of each phase, run the relevant checks and report results, outstanding failures and deviations from the plan. Record build instructions and decisions in the repository.
- Do not silently replace Ghostty or GPUI. If either is blocked, document the evidence, try the specified fallback and identify the trade-offs before proceeding with a material architectural substitution.
- Do not implement optional features until the core acceptance gates pass. Do not add placeholder UI controls that imply unsupported behavior.
- Never claim a Windows build or runtime test passed unless it actually ran on Windows. Cross-compilation alone does not validate ConPTY, DPI, GPU or shell behavior.

## 2. Requirements and priorities

| Area | MVP requirement |
|---|---|
| Shells | PowerShell 7 when available, Windows PowerShell fallback, CMD, configurable WSL and Git Bash profiles |
| Terminal | ANSI/VT processing, true color, alternate screen, Unicode, cursor, scrollback, terminal replies and resize |
| Input | Keyboard, modifiers, IME, mouse reporting, copy/paste, bracketed paste, selection |
| Rendering | Native GPU-backed drawing, fixed terminal cell grid, font fallback, high DPI, efficient invalidation |
| Layout | Tabs, nested horizontal/vertical splits, pane resizing and focus, optional sidebar/status bar |
| Customization | TOML configuration, themes, fonts, padding, cursor, keybindings, hot reload |
| Window | Native window controls, custom title bar, fullscreen and Zen mode with auto-reveal |
| Distribution | Portable Windows release, required runtime artifacts and licenses, no dev toolchain needed |
| Privacy | Local-first, no telemetry or network services by default |

Non-goals for MVP: full Ghostty feature parity, arbitrary plugins, a shell replacement, command-block inference, cross-platform releases, advanced visual effects, installer/auto-update infrastructure, and unsupported graphics protocols. See Section 10 for optional features.

## 3. Technology choices and validation

| Responsibility | Preferred technology | Notes |
|---|---|---|
| Application | Rust | Stable or documented pinned toolchain as required by dependencies |
| Emulation | `libghostty-vt` | Terminal state, VT parsing, render-state and input APIs where exposed |
| Rust bindings | Existing maintained Ghostty VT Rust bindings, e.g. `libghostty-rs` | Verify exact package names, supported revision, ownership guarantees and Windows support |
| UI and drawing | GPUI | Use a custom terminal element and existing GPU/text pipeline first |
| Font rendering | GPUI text system, Windows DirectWrite backend where supported | Validate glyph placement and fallback, do not assume full terminal compatibility |
| PTY | `portable-pty` | Windows ConPTY; avoid implementing Win32 PTY management prematurely |
| OS integration | `windows` / `windows-sys` crates | Only where GPUI or portable-pty do not provide the required functionality |
| Configuration | `serde`, `toml`, `notify` | Typed schema, validation, hot reload |
| Concurrency | Standard threads, bounded channels (`crossbeam-channel` if useful) | No async runtime requirement for MVP |
| Diagnostics | `tracing`, `thiserror`, `anyhow` | Structured local logging, no terminal contents by default |
| Build | Cargo, compatible Zig toolchain if required, MSVC Build Tools | Record exact tested versions and steps |
| CI | GitHub Actions Windows runner | Build, test, clippy, formatting, release packaging |

### Risk-first technical spike

1. Create the smallest GPUI application and run it on Windows x64.
2. Build/link `libghostty-vt` against the Rust Windows target. Exercise terminal initialization, feeding VT bytes, retrieving render data and cleanup.
3. Verify input encoding, terminal-generated replies, scrollback access and resize behavior against the exact chosen binding. Use a small private FFI extension if a needed public C API is not wrapped.
4. Spawn a PowerShell or CMD process through `portable-pty`, pass output through Ghostty and send input back.
5. Draw actual terminal cells in GPUI, including wide glyphs, styles and cursor. Verify keyboard focus, IME feasibility, high DPI and repeated resize.
6. Run an integrated executable on Windows and record a successful interactive session. Document actual dependency versions, build commands, limitations and licenses in `docs/architecture/0001-stack.md`.

Prefer a dynamically linked Ghostty library with a correctly matched import library if static linking is troublesome. Bundle the DLL beside the executable and constrain DLL loading to trusted locations. If GPUI's text or rendering APIs cannot support the required cell grid or integration, test whether a custom GPUI paint path can solve it. Only if that fails, evaluate a separate GPU renderer (e.g. wgpu with a compatible native host) or a different UI framework, and revise the architecture explicitly. Do not add two GPU rendering systems by default.

## 4. Architecture

```mermaid
flowchart TD
    A[GPUI application / window / actions] --> B[Terminal view and layout]
    A --> C[Session manager]
    B -->|Input and resize commands| C
    C --> D[Session worker / Ghostty adapter]
    D --> E[libghostty-vt]
    D -->|Owned snapshots and events| B
    D -->|Encoded input and terminal replies| F[PTY writer]
    G[PTY reader] -->|Ordered raw bytes| D
    F --> H[ConPTY / portable-pty]
    H --> G
    H <--> I[PowerShell / CMD / WSL / Git Bash]
    J[Configuration / themes / actions] --> A
    J --> C
```

The UI owns presentation and layout; the session layer owns terminal state and process lifecycle. Ghostty's C API is isolated behind a Rust adapter. The renderer consumes Rust-owned snapshots, never borrowed FFI memory. The terminal crate has no GPUI dependency. The PTY layer has no dependency on the UI or Ghostty. Avoid a generic abstraction for every dependency: introduce only boundaries that isolate FFI, OS APIs or independently testable logic.

### Suggested repository structure

```text
terminal/
├── Cargo.toml
├── Cargo.lock
├── rust-toolchain.toml
├── README.md
├── crates/
│   ├── app/          # main, window, actions, application state
│   ├── terminal/     # engine, ghostty adapter, session, snapshot, events
│   ├── pty/          # spawn, reader, writer, shutdown
│   ├── ui/           # terminal view, drawing, selection, tabs, splits, title bar
│   ├── config/       # schema, defaults, loader, watcher, themes, keybindings
│   └── platform/     # OS paths, native window integration, Windows APIs
├── assets/
│   ├── icons/
│   └── themes/
├── config/default.toml
├── docs/architecture/
├── tests/fixtures/
├── benchmarks/
├── scripts/
│   ├── setup.ps1
│   ├── build.ps1
│   └── package.ps1
└── .github/workflows/
    ├── ci.yml
    └── release.yml
```

A smaller workspace is acceptable for the initial spike. Split crates when the ownership boundaries become useful, not merely to create empty directories. Add `ghostty-sys` only if existing bindings are inadequate.

## 5. Core implementation contracts

### 5.1 Ghostty adapter

Proposed interface (illustrative, define actual types and error handling in the implementation):

```rust
pub trait TerminalEngine {
    fn write(&mut self, bytes: &[u8]) -> Result<()>;
    fn resize(&mut self, size: GridSize) -> Result<()>;
    fn snapshot(&mut self) -> Result<RenderSnapshot>;
    fn encode_key(&mut self, event: KeyEvent) -> Result<Vec<u8>>;
    fn encode_mouse(&mut self, event: MouseEvent) -> Result<Vec<u8>>;
    fn encode_paste(&mut self, text: &str) -> Result<Vec<u8>>;
    fn scroll(&mut self, lines: i32) -> Result<()>;
    fn drain_events(&mut self) -> Vec<TerminalEvent>;
}
```

Create and destroy the engine on the same owning worker thread unless upstream explicitly guarantees otherwise. Do not add unsafe `Send`/`Sync` implementations merely to satisfy the compiler. Bound FFI allocations and handle errors. Copy any borrowed data before a subsequent upstream call invalidates it. Keep callbacks alive for their required lifetime, avoid unwinding across FFI, and deliver terminal-generated replies (e.g. device status requests) to the PTY writer, not the UI. Track current terminal modes when encoding keys, mouse and paste. If an API is missing, identify the gap and implement the smallest safe adapter or explicitly defer the feature.

### 5.2 Render snapshots and viewport

```rust
pub struct RenderSnapshot {
    pub size: GridSize,
    pub lines: Vec<RenderLine>,
    pub cursor: Option<Cursor>,
    pub generation: u64,
    pub layout_epoch: u64,
    pub viewport: ViewportState,
    pub damage: Damage,
}

pub struct RenderLine {
    pub cells: Vec<Cell>,
    pub wrapped: bool,
}

pub struct Cell {
    pub text: String,
    pub foreground: Color,
    pub background: Color,
    pub style: CellStyle,
    pub width: CellWidth,
}

pub enum CellWidth {
    Single,
    WideLeading,
    WideContinuation,
}
```

Include cursor visibility/style, default colors, reverse video, viewport position and stable line identifiers if available. Treat a cell's text as a grapheme or upstream cell content, not one Rust `char`. Wide continuation cells must not draw an extra glyph. Use Ghostty's cell occupancy and width decisions rather than independently recomputing Unicode widths. Keep scrollback in the engine where practical; extract the visible viewport and requested ranges rather than copying the entire history per frame. Selection/search may need history access, line mapping and wrap handling; validate these capabilities early.

Start with full visible snapshots. Later use compact storage and dirty-row caching. If the UI skips generations, do not apply a relative dirty-row list against an older base; use full invalidation or an explicit compatible base generation. Invalidate on resize, font/theme/DPI changes and viewport movement.

### 5.3 Concurrency and I/O

```mermaid
flowchart LR
    U[UI thread] -->|SessionCommand| S[Session worker]
    S -->|Latest immutable snapshot / events| U
    R[Blocking PTY reader] -->|Bounded ordered bytes| S
    S -->|Bounded ordered writes| W[Blocking PTY writer]
    P[Shell / ConPTY] --> R
    W --> P
```

- UI thread: GPUI events, layout, drawing, clipboard and native window calls. Never block on PTY I/O or engine locks.
- Session worker: exclusive Ghostty ownership, serialized engine mutations, terminal replies, input encoding and snapshot generation.
- PTY reader/writer: dedicated blocking I/O paths (or equivalent proven nonblocking implementation). Maintain byte order, handle partial writes, EOF and cancellation. Use bounded queues for backpressure, not dropping raw bytes.
- Coalesce render notifications and keep the newest complete snapshot available; intermediate display updates can be skipped. Lifecycle/error events and terminal data must not be silently discarded. Prevent output floods from starving user commands; process finite batches while preserving input ordering semantics.
- When a pane closes, stop accepting commands, terminate or gracefully close the process according to policy, unblock I/O, reap child processes, close handles and join workers without blocking the UI indefinitely. Verify behavior for descendants and ConPTY teardown on Windows.
- Keep sessions independent; a blocked or exited shell should not freeze the entire app. Avoid drawing hidden tabs unless needed, but continue processing their PTY output.

```rust
pub enum SessionCommand {
    KeyInput(KeyEvent),
    TextInput(String),
    MouseInput(MouseEvent),
    Paste(String),
    Resize { size: GridSize, layout_epoch: u64 },
    Scroll(i32),
    ApplyTerminalConfig(TerminalConfig),
    Close,
}

pub enum SessionEvent {
    RenderUpdated(std::sync::Arc<RenderSnapshot>),
    TitleChanged(String),
    DirectoryChanged(String),
    ProcessExited(Option<i32>),
    Bell,
    Error(String),
}
```

The event mechanism may use a latest-value slot for snapshots and a separate reliable event queue. A remote or WSL working directory is not necessarily a valid native Windows path; represent shell-reported directories with appropriate context.

### 5.4 Rendering and input

Use a custom GPUI terminal element, not one UI element per cell. Compute grid dimensions from content size, cell metrics, padding and DPI. Use consistent logical-to-physical pixel conversions, align cells and clamp grid sizes. Keep the PTY and engine resize coordinated by the session worker; tag snapshots with layout epochs so stale geometry is not drawn after a resize.

Rendering layers: window background; cell backgrounds; selection and overlays (with appropriate foreground contrast); shaped glyphs and decorations; cursor. Group contiguous cells with compatible styling where possible. Preserve terminal cell positions when shaping text; ligatures must fit the intended cells. Support true color, inverse video, bold/italic, underlines, strikethrough, wide CJK characters, combining marks and emoji. Handle DPI changes and font fallback without corrupting the grid. Cache font metrics and shaped runs by relevant style/font/scale keys, then optimize based on profiles.

Use GPUI's text input/IME path for committed text and composition. Separate physical key events from text input to avoid double insertion. Resolve application shortcuts first only when they are intentionally bound; otherwise forward keys through Ghostty's mode-aware encoder. Do not consume ordinary shell shortcuts such as Ctrl+C as copy by default. Support mouse protocol modes, an explicit selection override (e.g. Shift), scrollback navigation, bracketed paste and multiline paste confirmation (configurable). Clipboard access is mediated by UI/platform services.

### 5.5 Sessions, tabs and pane tree

```rust
pub enum Pane {
    Terminal { session_id: SessionId },
    Split {
        direction: SplitDirection,
        ratio: f32,
        first: Box<Pane>,
        second: Box<Pane>,
    },
}

pub enum SplitDirection {
    Horizontal, // children stacked top/bottom
    Vertical,   // children side-by-side
}

pub struct Tab {
    pub id: TabId,
    pub title: String,
    pub root: Pane,
    pub focused_session: SessionId,
}
```

Use stable IDs; each leaf refers to exactly one live session (or explicit exited state). Splitting replaces a leaf; closing collapses its parent and focuses a valid neighbor. Clamp ratios and enforce minimum grid sizes. Handle last-pane/tab closure consistently, with configurable confirmation for running processes. Write pure unit tests for tree operations, focus transitions, nested splits and layout bounds.

### 5.6 Action system

Define typed actions such as `NewTab`, `ClosePane`, `SplitVertical`, `SplitHorizontal`, `FocusNextPane`, `ToggleSidebar`, `ToggleStatusbar`, `ToggleZenMode`, `ToggleFullscreen`, `IncreaseFontSize`, `DecreaseFontSize`, `Copy`, `Paste`, `Search`, `ReloadConfig`. Route shortcuts, menus and buttons through the same dispatcher. Later, the command palette and scripting can call the same action system. Define global/window/pane contexts, shortcut precedence and enabled conditions. Keep unsupported actions out of the visible UI.

## 6. Configuration and theming

Use `%APPDATA%\TerminalName\config.toml` on Windows, with an explicit command-line configuration path override useful for testing and portable use. Store defaults in the application and distribute a documented example. Use typed configuration, validation, clear errors and default values for missing fields. A schema version or migration policy should be introduced before breaking public configuration changes.

Example target configuration (some sections are optional later features, not promises of MVP support):

```toml
[general]
default_profile = "powershell"
confirm_close = true

[window]
decorations = "custom"
opacity = 1.0       # advanced transparency is optional
blur = false       # optional
padding = 12
remember_size = true

[font]
family = "Cascadia Mono"
size = 13.0
ligatures = false
line_height = 1.15

[theme]
name = "catppuccin-mocha"

[tabs]
position = "top"    # top, left, hidden
show_icons = true
auto_hide = true
show_close_button = true

[sidebar]
enabled = false
position = "left"
auto_hide = true

[statusbar]
enabled = false
widgets = ["shell"] # additional widgets are optional

[cursor]
style = "block"     # block, beam, underline
blink = true

[terminal]
scrollback = 10000  # bounded default; 100000 can be configured and benchmarked
copy_on_select = false
confirm_multiline_paste = true
bell = false

[security]
allow_osc52_write = false
allow_osc52_read = false
confirm_external_links = true

[zen_mode]
hide_titlebar = true
hide_tabs = true
hide_sidebar = true
hide_statusbar = true
reveal_on_hover = true

[profiles.powershell]
command = "pwsh.exe"
args = []

[profiles.windows_powershell]
command = "powershell.exe"
args = []

[profiles.cmd]
command = "cmd.exe"
args = []

[profiles.ubuntu]
command = "wsl.exe"
args = ["-d", "Ubuntu"]

[keybindings]
"Ctrl+Shift+T" = "new_tab"
"Ctrl+Shift+W" = "close_pane"
"Ctrl+Shift+D" = "split_vertical"
"Ctrl+Shift+E" = "split_horizontal"
"Ctrl+Shift+F" = "toggle_zen_mode"
"Ctrl+Shift+C" = "copy"
"Ctrl+Shift+V" = "paste"
"Ctrl+Shift+H" = "search"
```

Do not require the example WSL distribution or font to be installed. Detect missing executables, provide actionable errors, and fall back to Windows PowerShell when the default PowerShell 7 executable is unavailable. Spawn profiles using structured executable/argument APIs, not by concatenating strings into shell commands. Provide a theme schema with foreground/background, cursor, selection, 16 ANSI palette colors, UI chrome and accents; ship a small set of properly licensed themes and document creating custom ones. Ghostty theme import is optional, not full config compatibility.

### Hot-reload policy

Watch the configuration directory (editors often save by replacing files); debounce bursts, parse and validate atomically, keep the last valid configuration on errors, surface a nonmodal diagnostic, and avoid leaking watchers. Rebuild affected UI/render caches when font, colors or layout change. Apply new keybindings immediately. Apply shell command, arguments and environment changes to future sessions only; do not restart running shells. If a running terminal cannot change a setting safely, label it as new-session-only. Avoid writing secrets into configuration or diagnostics.

### Layout modes

- Minimal: native/custom title bar, one terminal, little or no chrome.
- Developer workspace: top or vertical tabs, split panes, optional status bar/sidebar, profile launcher.
- Zen: hide selected UI elements, reveal via hover or shortcut, preserve focus and provide an obvious escape shortcut. Use one UI component system, not separate apps. Distinguish fullscreen from Zen mode; support both independently. Avoid oscillating terminal resize when chrome appears: reserve an overlay for hover reveal if practical.

## 7. Ordered implementation milestones

### Phase 0 — Windows build and feasibility (hard gate)

- [ ] Validate the stack as described in Section 3, including actual native GPUI drawing and Ghostty FFI use.
- [ ] Create minimal workspace, lockfile, toolchain pin and documented setup/build commands.
- [ ] Add Windows CI for compilation and headless tests.
- [ ] Record dependency revisions, licensing and unresolved upstream limitations.

**Acceptance:** Clean Windows checkout builds; a native window displays actual Ghostty-parsed shell output and can send input. If a physical/interactive Windows session is unavailable, explicitly mark runtime validation blocked; do not call this gate complete.

### Phase 1 — Headless terminal engine

- [ ] Implement safe engine adapter, lifecycle, callbacks, mode-aware input and replies.
- [ ] Implement owned snapshots, grid resize, visible viewport and scrollback access.
- [ ] Add deterministic VT fixtures: colors, cursor positioning, alternate screen, erased cells, Unicode, wide cells, split UTF-8 byte sequences and terminal queries.
- [ ] Test invalid/malformed input and error paths.

**Acceptance:** Headless tests demonstrate correct terminal state and expected response bytes without a graphical window.

### Phase 2 — PTY and session lifecycle

- [ ] Implement portable-pty spawn, profile resolution and background I/O workers.
- [ ] Wire input, output, resize and generated replies through the session worker.
- [ ] Implement bounded buffers, cancellation, exit status and cleanup.
- [ ] Test shell I/O, missing executables, output floods, EOF, close and repeated spawn/exit.

**Acceptance:** PowerShell and CMD interactive sessions work; tests show no unbounded buffer growth or hung shutdown under defined workloads.

### Phase 3 — GPU terminal view

- [ ] Implement custom GPUI element, grid calculation and layered rendering.
- [ ] Render ANSI/true colors, styles, cursor, wide and combining characters, font fallback.
- [ ] Add resize, DPI and focus handling; ensure correct grid alignment.
- [ ] Add event-driven redraw and snapshot coalescing; optimize dirty rows only after correctness.

**Acceptance:** A real shell renders in a native GPU-backed window at different sizes and DPI scales without obvious glyph/grid corruption.

### Phase 4 — Interactive terminal behavior

- [ ] Complete keyboard, text/IME, modifier and function key handling.
- [ ] Implement text selection, clipboard, bracketed paste and multiline warning.
- [ ] Implement mouse reporting, scrollback and history search with wrapping-aware selection.
- [ ] Validate alternate-screen apps and terminal capability/TERM policy for WSL and remote sessions. Do not advertise unsupported capabilities.

**Acceptance:** PowerShell editing, Neovim, SSH and interactive TUIs work; manual input/selection/IME cases pass on Windows.

### Phase 5 — Tabs, splits and profiles

- [ ] Session manager with stable IDs and independent lifecycle.
- [ ] Create/close/reorder tabs and select profiles.
- [ ] Nested split tree, drag resizing, keyboard focus/navigation and pane closure.
- [ ] Validate profiles for CMD, WSL and Git Bash when installed.

**Acceptance:** Multiple concurrent sessions operate independently, pane operations preserve valid layout/focus, and closing tabs releases resources.

### Phase 6 — Config, themes and customizability

- [ ] Implement schema/defaults, user path, validation, theme loading and configuration documentation.
- [ ] Implement hot reload with last-valid fallback, action dispatcher and keybindings.
- [ ] Implement fonts, padding, cursor, colors, profile settings and layout preferences.
- [ ] Test malformed files, atomic file replacement, unavailable fonts and conflicting shortcuts.

**Acceptance:** Supported appearance and shortcut settings update live; errors do not crash the app or reset valid state; process config affects new sessions only.

### Phase 7 — Native window polish and Zen mode

- [ ] Implement custom title bar with correct native hit testing, dragging, system buttons, minimize/maximize/restore, snap behavior and DPI changes; prefer framework-native functionality where possible.
- [ ] Add top/vertical/hidden tabs, optional basic sidebar and status bar.
- [ ] Add fullscreen and Zen mode, hover reveal and keyboard escape; keep all chrome independently configurable.
- [ ] Add accessibility labels, focus indicators, keyboard navigation and reasonable contrast. Validate available accessibility APIs and disclose limitations.

**Acceptance:** All three layout modes work without trapping focus, breaking native window interactions or interrupting running sessions.

### Phase 8 — Hardening and profiling

- [ ] Run the test matrix in Section 8 and document results.
- [ ] Benchmark startup, latency, output throughput, scrolling, memory, idle CPU and GPU usage.
- [ ] Profile before optimizing; reduce allocation churn, redraws, memory and resource leaks.
- [ ] Audit terminal-triggered side effects, process spawning, configuration paths and diagnostics.

**Acceptance:** Core workflows are stable under realistic use and stress tests; unresolved bugs and measured performance are documented. No known data-loss, deadlock or critical security issues for supported workflows.

### Phase 9 — Windows packaging and release

- [ ] Build release binaries for Windows x64, bundle matching Ghostty runtime if needed, defaults, themes and licenses.
- [ ] Create portable ZIP, checksums and reproducible packaging script/CI workflow.
- [ ] Test on a clean supported Windows machine without Rust, Zig, Ghostty or WSL installed.
- [ ] Write usage, configuration, keybinding, troubleshooting and build documentation.

**Acceptance:** A clean Windows user can extract the release, launch it and use a supported native shell without developer tools. Document any redistributable runtime requirements.

## 8. Testing and performance

### Test matrix

| Test | Examples |
|---|---|
| Unit | Config validation, shortcut resolution, pane tree invariants, grid math, damage tracking |
| VT fixtures | SGR true color, cursor positioning, alternate screen, OSC handling, split UTF-8, malformed sequences |
| PTY integration | Real shell spawn, echoed marker, command response, resize, EOF, process exit, repeated close |
| Rendering | Wide CJK, emoji, combining marks, font fallback, selection, cursor, DPI, screenshots where practical |
| Input | Ctrl+C, Alt/function keys, IME composition, key repeats, mouse reporting, paste, keyboard layout |
| Stress | Large output, rapid resize, many sessions, bounded queues, long scrollback, exit during output |
| Config | Invalid TOML, atomic saves, reload during active session, missing profiles, shortcut conflicts |
| Security | OSC52, remote hyperlinks, titles/control characters, suspicious paths, untrusted output |
| Windows manual | Snap/maximize/restore, multi-monitor DPI, sleep/resume, accessibility, clean installation |

Smoke-test PowerShell/PSReadLine, CMD, Git and its pager, Python REPL, Neovim, SSH, tmux and btop through WSL/remote Linux where needed. Test a complex interactive CLI/TUI as well. Use deterministic fixtures for automation; manual tests are not substitutes for the headless suite. Standard checks: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and the documented Windows release build (adjust features for actual workspace).

### Initial performance goals (aspirational, not verified)

| Metric | Target |
|---|---|
| Warm startup to usable window | < 300 ms, separately measure shell startup |
| Idle memory, single session | < 100 MB app working set if practical; record child process memory separately |
| Idle CPU/GPU | Near zero apart from cursor blink and intentional animations |
| Rendering | Smooth at 60 Hz; support 120/144 Hz where hardware permits |
| 144 Hz frame budget | 6.94 ms |
| Key-to-render latency | < 16 ms under light load (define measurement, distinguish shell latency) |
| Scrollback | 10k bounded default initially; support and benchmark 100k configured lines |
| Concurrent sessions | 20 without UI stalls or leaking resources |

Record OS, hardware, power mode, GPU, resolution, font, viewport, shell, sample count and release revision. Compare equivalent workloads against Windows Terminal and WezTerm, reporting medians and tail latency when possible. Do not optimize by dropping terminal bytes or disabling correctness. Avoid continuous redraws and unnecessary discrete-GPU wakeups; prefer the system's low-power GPU where supported. Targets can be revised based on measured trade-offs.

## 9. Security, reliability and packaging constraints

Terminal output is untrusted, including output from local files, remote hosts and programs. Treat escape-sequence requests as data; only implement explicit supported side effects. Deny OSC52 clipboard reads/writes by default, and never silently open external links or execute commands from terminal output. Sanitize titles and displayed paths. Restrict URI schemes, use confirmation or explicit gestures for opening links, and do not automatically retrieve remote resources. Cap resource-intensive escape sequences, image allocations if supported, output buffers and scrollback. Avoid logging raw terminal output, clipboard contents, passwords, or environment secrets. Configuration is local trusted user input, but profiles should still use structured process spawning. No auto-running untrusted workspace scripts by default.

Package initially as:

```text
terminal-windows-x64/
├── terminal.exe
├── ghostty-vt.dll        # only if required; actual name from build
├── config.default.toml
├── themes/
├── README.txt
└── licenses/
```

Include upstream notices for all redistributed code and assets, and check font/theme/icon redistribution permissions. Do not imply official Ghostty affiliation. Use a trusted DLL search policy and avoid loading libraries from current working directories. Keep user configuration separate from the executable by default. No auto-update or signing claims until implemented and verified.

## 10. Optional features and long-term roadmap

All features below are opt-in or independently configurable. Implement them after the core release gates, in small increments. Each feature must use existing session, layout, action and configuration abstractions. Do not introduce a new dependency or continuous background task unless its benefit justifies the performance and maintenance cost.

### 10.1 Quake-style dropdown terminal (high priority)

A Quake terminal is a terminal window that can slide down from the top of the screen (like the console in the Quake games) when a system-wide keyboard shortcut is pressed. Pressing the shortcut again hides it without terminating the shell. It is useful for quickly running commands while working in another application.

- Create a dedicated dropdown window controlled by the existing application/session manager. Register a configurable Windows global hotkey using `RegisterHotKey` or a suitable framework API; handle registration conflicts and unregister during shutdown.
- On invocation, select the active or configured monitor, respect its work area and DPI, position the window at the top edge, reveal and focus it. On a second invocation, hide it and optionally restore the previous foreground window where Windows allows.
- Preserve tabs, running processes, scrollback and focus while hidden. If invoked during a running command, reveal that same session rather than spawning another one.
- Support an optional slide animation, configurable height/width/edge, always-on-top behavior and hide-on-focus-loss. Avoid redraws when hidden. Do not hijack ordinary key input; provide a fallback menu/action if the hotkey is unavailable.
- Keep normal windows usable independently. Decide whether closing the dropdown hides it or exits its sessions; default to explicit close/exit actions for destructive behavior.

```toml
[quake]
enabled = false
hotkey = "Ctrl+Alt+Space"
edge = "top"
monitor = "active"
height_fraction = 0.45
width_fraction = 1.0
animation_ms = 140
always_on_top = true
hide_on_focus_loss = false
```

**Acceptance:** Toggle the dropdown from another application; run a long-lived process, hide it and reveal the same session; verify monitor switching, DPI, hotkey conflicts, focus and cleanup. No idle GPU activity attributable to the hidden view. Windows foreground activation restrictions may require a documented fallback.

### 10.2 Command palette (high priority)

A keyboard-first overlay for searching and executing application actions, switching tabs/panes, launching profiles, finding settings and opening saved commands. Similar in concept to the command palette in Zed or VS Code.

- Build an action registry with title, description, keywords, shortcut, scope, enabled predicate and typed action payload.
- Add fuzzy matching, recent actions, keyboard navigation, enter-to-execute and Escape-to-dismiss. Restore terminal focus after closing.
- Display the palette above the current view without sending typed search text to the shell. Avoid rebuilding all terminal state while filtering.
- Separate application actions from saved shell commands; clearly label actions with side effects and require explicit execution for commands that may affect files or processes.

**Acceptance:** Open via a shortcut, find and run a split action, switch sessions, launch a profile and toggle Zen mode entirely from the keyboard. Disabled actions cannot be executed.

### 10.3 Persistent workspaces and session layouts (high priority)

Save named workspaces with window geometry, tabs, nested splits, shell profiles, pane ratios and last known working directories. Example: a project workspace with PowerShell on the left, WSL on the right and a third pane for logs.

- Serialize a versioned workspace model to JSON or TOML using stable identifiers. Reuse the pane tree and profile resolver; write atomically and validate on restore.
- Restore layouts with newly spawned shells and valid working directories. Handle missing profiles, drives and WSL distributions gracefully.
- Support a named workspace picker and optional restore-on-launch. Never automatically rerun command history or startup commands unless the user explicitly configured that behavior.
- Clearly distinguish layout restoration from true process persistence. Processes generally cannot survive a full application exit merely by saving a JSON file; detached server-backed sessions or tmux would be a separate feature.
- Do not persist sensitive environment values, shell output or clipboard history by default.

**Acceptance:** Save a three-pane workspace, restart the app, restore its structure and working directories, and handle a missing directory without crashing. Verify no command is replayed unintentionally.

### 10.4 Transparency, acrylic, Mica and animations

Offer a configurable appearance beyond solid-color terminal backgrounds, including window opacity, translucent backgrounds, supported Windows compositor materials, rounded corners, and subtle transitions.

- Integrate supported Windows composition APIs through the platform crate; distinguish whole-window opacity from a transparent background with opaque text. Validate GPUI surface/composition compatibility before committing to a particular technique.
- Add native backdrop support where available, with solid-color fallback on unsupported Windows versions, remote desktop or disabled transparency.
- Provide settings for opacity, blur/material, background tint and animation duration. Respect reduced-motion preferences and a power-saving mode.
- Animate only during transitions; avoid an always-running frame timer. Maintain contrast and predictable selection/cursor visibility.

**Acceptance:** Effects toggle without crashing, text remains readable, switching monitors or minimizing/restoring works, and unsupported effects degrade gracefully. Benchmark power and frame cost.

### 10.5 Shell integration and command blocks

Optional integration with PowerShell, Bash and Zsh can provide structured command boundaries, working-directory updates, exit status and prompt metadata. Command blocks present a command and its associated output as a visual group, enabling navigation between commands, copying a command's output or collapsing completed output.

- Start with explicit shell integration scripts and a documented escape protocol (evaluate OSC 7 and OSC 133 support in the chosen engine). Validate shell-specific behavior before enabling automatic integration.
- Track command boundaries, exit status and stable history positions without altering the underlying VT grid or breaking TUIs. Full-screen applications, nested SSH sessions and unsupported shells must fall back to normal terminal behavior.
- Add jump-to-previous/next-command and copy-command-output first. Collapsible blocks and richer visuals are later experiments; do not hide output unintentionally or make interactive applications unusable.
- Shell-reported metadata can be spoofed by arbitrary terminal output; treat it as a convenience signal, not proof of authorization or provenance. Scripts must be opt-in, inspectable and uninstallable.

**Acceptance:** Run a successful and a failing command, navigate boundaries and copy the expected output; verify ordinary prompt editing, multiline commands, alternate-screen apps and sessions without integration still work.

### 10.6 Custom status bar and widgets

A configurable status bar can show contextual information such as active shell, working directory, Git branch, battery, CPU, RAM, GPU usage, time, encoding or session status. The default terminal should remain minimal.

- Create a widget registry and typed data-provider interface. Allow left/center/right groups, ordering, visibility and per-widget update intervals.
- Sample system metrics asynchronously and at a low rate (e.g. 1–5 seconds when visible). Cache results, pause unnecessary polling when hidden, and avoid launching a process for every frame.
- Derive Git status only from known local working directories. Rate-limit subprocesses or use a suitable local library; remote/WSL directory handling requires an explicit provider. Avoid leaking repository paths or other private data to external services.
- Clicking a widget should dispatch a normal action when applicable; otherwise it should be a non-interactive display.

```toml
[statusbar]
enabled = true
left = ["shell", "cwd", "git"]
right = ["cpu", "ram", "battery", "clock"]
refresh_seconds = 2
```

**Acceptance:** Add/remove/reorder widgets through config, observe updates without UI stalls, hide the status bar and verify associated polling stops when no other component needs it.

### 10.7 Visual settings editor and theme management

Provide a native settings interface for appearance, keybindings, profiles, layouts, optional features and accessibility. Include a live preview and a theme gallery with user-authored palettes.

- Keep the TOML configuration as the source of truth. Reuse the same typed schema and validation; do not create a second independent settings database.
- Preview visual changes without restarting shells. Support Apply/Cancel or an explicitly documented live-save model.
- When editing TOML programmatically, preserve comments and formatting where practical (e.g. evaluate `toml_edit`); use atomic writes and detect external modification conflicts.
- Add import/export of themes and optionally convert Ghostty theme files into the application's schema. Do not claim arbitrary Ghostty configuration compatibility. Include license metadata for bundled themes.

**Acceptance:** Change font, palette and chrome visibility from the GUI, restart and see the saved values; invalid external edits preserve the last valid config; canceled changes do not persist.

### 10.8 Saved commands, snippets and searchable history

Create a local library of frequently used commands, with categories, tags and optional keyboard shortcuts. Optionally use shell integration to expose structured command history. This is distinct from terminal scrollback.

- Keep history capture opt-in, with a clear privacy policy, storage limits, deletion and per-profile exclusions. Never record secrets intentionally; heuristic redaction is not a guarantee.
- Saved commands may support template parameters. Preview the fully expanded command before execution; insert into the prompt by default rather than submitting automatically. Avoid unsafe string expansion or assuming shell quoting is universal.
- Allow keyboard search via the command palette. Keep the data local unless the user explicitly requests synchronization.

**Acceptance:** Save, search, edit and insert a command; verify that insertion does not execute it until the user requests execution; delete history and verify it is no longer available through the app.

### 10.9 Advanced pane and tab features

Add detachable tabs, drag-and-drop panes between windows, pane zoom, broadcast input, custom tab labels, tab groups and workspace switching.

- Keep live sessions in the central session manager, independent of the view/window that displays them. Transfer ownership of the view without destroying the session; maintain one authoritative resize source per displayed session.
- For broadcast input, explicitly select recipient panes and show a persistent visual indicator. Default off; require confirmation for potentially destructive multi-session input and disable on incompatible input modes.
- Preserve focus, unique IDs and tree invariants across moves. Support an undo or recovery path for non-destructive layout edits.

**Acceptance:** Move a running shell between windows without losing its process or output, zoom/unzoom a pane without corrupting its layout, and verify broadcast input reaches only intentionally selected panes.

### 10.10 Remote SSH profiles and optional persistent backends

Add configurable remote profiles that use the system SSH client initially. Support host aliases from SSH config, connection-specific labels and remote working-directory metadata where available.

- Prefer existing OpenSSH authentication and host-key verification; never bypass host-key checks or store plaintext credentials. Do not require a bundled SSH client for MVP.
- Later, consider tmux integration or a separate trusted local session server for detach/reattach. A server-backed approach needs a threat model, authenticated IPC, resource limits and explicit session lifecycle rules.

**Acceptance:** Connect to a configured test host, use an interactive TUI, disconnect cleanly and surface authentication/host-key errors without concealing them. Persistent sessions, if implemented, have a separate reattachment and authorization test suite.

### 10.11 GPU effects, graphics protocols and advanced typography

Potential additions include animated backgrounds, user-defined shaders, Kitty graphics/Sixel image rendering, ligatures, font feature settings and richer cursor effects.

- Verify the engine's exact graphics protocol APIs and supported features first; VT parsing alone does not implement image drawing. Expose only capabilities actually supported end to end.
- Enforce image dimensions, decoded memory and resource limits; keep images local and do not automatically fetch network resources from escape sequences.
- Use shaders only after establishing a compatible GPUI rendering integration. Avoid arbitrary untrusted shader code by default; provide fallback and power-saving settings.
- Ensure typography preserves terminal cell geometry and selection semantics, particularly for wide glyphs and ligatures.

**Acceptance:** Supported protocol test fixtures render correctly, malformed/oversized content fails safely, effects can be disabled, and text alignment/performance does not regress.

### 10.12 Lua scripting and plugin API (late-stage)

Expose the terminal's actions and events so users can define custom commands, automations, keybindings, widgets and layout behavior without recompiling the application.

- Evaluate an embedded Lua runtime such as `mlua`. Begin with a small versioned API: dispatch approved actions, query session metadata, subscribe to lifecycle events and register palette commands.
- Do not expose Ghostty pointers, native handles or unrestricted shell input as part of the initial API. Separate trusted user scripts from third-party plugins; design permission boundaries for filesystem, network, subprocesses, clipboard and terminal content.
- Never assume an in-process Lua VM is a complete security sandbox. Untrusted plugins may require process isolation and a restricted IPC API. Add execution/resource budgets and prevent scripts from blocking the UI thread.
- Provide an explicit enable/disable mechanism, API documentation, compatibility policy and plugin error reporting. No automatic execution of repository-local scripts by default.

**Acceptance:** A trusted local script registers a palette action, reacts to a new session and toggles a UI component; script errors are isolated and the terminal remains responsive. Third-party plugin loading remains disabled until its security model is validated.

### 10.13 Cross-platform support

After Windows is stable, add Linux and macOS targets using the same Ghostty adapter, session manager, pane tree, configuration and action system.

- Keep OS-specific paths, PTYs, global hotkeys, clipboard, native chrome and compositor effects behind narrow platform services. Use portable-pty's platform backends and verify GPUI support on each target.
- Add target-specific CI, shell defaults, packaging, capability flags and OS-specific keybinding conventions. Avoid assuming Win32 behavior on other platforms.
- Test Linux Wayland/X11 and macOS separately where applicable; optional features may differ by platform.

**Acceptance:** Each supported OS builds, launches a native shell, passes the core terminal tests and documents unsupported features.

### 10.14 Installer, updates and OS integration

After portable distribution is reliable, add an installer (MSI/MSIX or another appropriate Windows format), Winget publication, file/folder context-menu integration, single-instance routing, and optional default-terminal integration where the platform allows it.

- Confirm Windows requirements and registration mechanisms; default-terminal registration may require capabilities beyond normal installation.
- Use signed releases and verified update metadata/artifacts before introducing automatic updates. Keep manual/offline installation supported; never silently replace user configuration.
- Ensure uninstall removes application files and registrations but preserves user configuration by default or asks before deletion.

**Acceptance:** Install, upgrade and uninstall in a clean test environment, verify configuration preservation, and ensure all registered integrations are removed on uninstall.

### Suggested optional feature order

| Order | Feature | Reason |
|---|---|---|
| 1 | Command palette | Reuses actions and improves every subsequent feature's discoverability |
| 2 | Quake dropdown | High daily-use value with limited changes to terminal core |
| 3 | Persistent workspaces | Reuses existing pane tree and profiles |
| 4 | Visual effects and settings editor | Improves personal customization after core rendering is stable |
| 5 | Widgets and snippets | Builds on config, actions and session metadata |
| 6 | Shell integration / command blocks | More complex terminal semantics; requires careful compatibility testing |
| 7 | Advanced panes and SSH | Extends session lifecycle and layout management |
| 8 | Graphics and advanced typography | Requires renderer-specific feasibility work |
| 9 | Lua/plugins | Requires mature API contracts and a security model |
| 10 | Cross-platform and broader distribution | Expand after the Windows application is proven; can be prioritized earlier if desired |

## 11. Risks and decision log

| Risk | Mitigation |
|---|---|
| Rust/MSVC and Zig linkage | Prove actual Windows link/runtime early; pin compatible build; bundle DLL if needed |
| Evolving Ghostty APIs | Isolate adapter; maintain fixtures; upgrade deliberately |
| GPUI rendering/IME/Windows limits | Test real terminal view first; use custom paint; document any necessary alternative |
| Unicode/cell alignment | Use engine occupancy, shape with grid constraints, maintain rendering fixtures |
| PTY deadlocks and process leaks | Independent I/O, bounded queues, explicit cancellation and real Windows shutdown tests |
| Stale snapshots | Generation/layout epoch validation and full invalidation fallback |
| GPU/power usage | Event-driven drawing, hidden-view throttling, measured power policy |
| Untrusted terminal output | Explicit side-effect policy and bounded resources |
| Feature creep | MVP gates; optional features tracked independently |

Record architectural decisions as short ADRs (context, options, decision, consequences, validation evidence). Update this plan when a verified upstream limitation changes the implementation strategy.

## 12. Reference repositories

Consult upstream documentation and code at implementation time; these are starting points, not claims that a particular revision or API has been tested in this project.

- Ghostty: <https://github.com/ghostty-org/ghostty> — `libghostty-vt`, C API, build configuration, terminal behavior.
- Ghostty documentation: <https://ghostty.org/docs> — supported features and configuration reference.
- Rust bindings: <https://github.com/uzaaft/libghostty-rs> — evaluate safe wrappers, build integration and version compatibility.
- Ghostling: <https://github.com/ghostty-org/ghostling> — minimal terminal using Ghostty's library; integration reference.
- GPUI / Zed: <https://github.com/zed-industries/zed> — GPUI platform/rendering APIs and terminal view; study rather than copy incompatible code.
- GPUI: <https://www.gpui.rs/> — framework information.
- WezTerm: <https://github.com/wezterm/wezterm> — portable-pty, configuration and terminal features.
- Microsoft ConPTY documentation: <https://learn.microsoft.com/en-us/windows/console/creating-a-pseudoconsole-session> — Windows pseudoconsole lifecycle and I/O.
- Windows Terminal: <https://github.com/microsoft/terminal> — native Windows terminal integration reference.
- Alacritty: <https://github.com/alacritty/alacritty> — rendering and performance reference.

## 13. First agent task and definition of done

Begin with Phase 0 only. Create a minimal application that launches one native window and one PowerShell session, sends real ConPTY output through `libghostty-vt`, draws it using GPUI, forwards typed input and resizes the session. Use the system title bar and no settings, tabs or animations yet. The prototype is allowed to have limited rendering correctness, but record the limitations and do not conceal them.

Expected first-task deliverables:

1. Source code, pinned dependency versions and lockfile.
2. Exact Windows setup and build commands in the README.
3. Automated headless test demonstrating Ghostty VT parsing and state extraction.
4. An interactive smoke test procedure: launch, type `echo hello`, evaluate `2 + 2` in PowerShell, resize the window and close it cleanly.
5. Windows CI build/test configuration and a report of commands actually run, results, blockers and remaining platform validation.
6. A short architecture decision record for the confirmed stack or a clearly justified fallback proposal.

Do not advance to elaborate UI scaffolding until this integration is proven. The eventual MVP is done when all Phase 0–9 acceptance gates are satisfied, the portable package runs on a clean Windows machine, configuration is documented, and known limitations are disclosed. No optional feature is required to declare the MVP complete.

## 14. Planning assumptions and unverified items

This specification is a design/implementation plan, not an existing implementation or a verified build. Exact dependency versions, library target names, FFI signatures, GPUI rendering behavior, Windows build compatibility and performance require Phase 0 verification. The earlier design used a 100,000-line default scrollback; this plan deliberately starts with 10,000 configurable lines for a bounded-memory baseline, retaining 100,000 as a tested capacity goal. Windows x64, local-first privacy, portable ZIP distribution, and a conservative security policy are proposed defaults; adjust them if the project owner requests a different scope. The optional-feature order is a recommendation, not a fixed release schedule.
