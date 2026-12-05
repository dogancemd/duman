# ADR 0001 — Confirmed Phase 0 stack

Status: accepted (Phase 0), 2026-12-03

## Context

The plan (`terminal_implementation_plan.md`, §3) proposes Rust + `libghostty-vt`
+ GPUI + `portable-pty` on Windows x64, and requires the combination to be
proven on Windows before any further scaffolding.

## Decision

| Piece | Choice | Pinned version |
|---|---|---|
| Toolchain | Rust stable, MSVC target | `1.100.0` (`rust-toolchain.toml`), `x86_64-pc-windows-msvc` |
| Native build tool | Zig (required by libghostty-vt) | `0.17.0` |
| C/C++ linker | MSVC Build Tools | VS 2022 Community (also VS 18 present on dev machine) |
| VT engine | `libghostty-vt` via `uzaaft/libghostty-rs` | git rev `f48321cb8444223098ab8b9a0d54cb4d529def88` (crate `0.2.1`), which pins Ghostty `vt-1.0.2` = `573c4a21e02311ae87844af26b6a7a179f82858e` |
| UI / GPU | `gpui` (crates.io, Zed) | `0.2.2` — DirectX 11 renderer + DirectWrite text on Windows |
| PTY | `portable-pty` (ConPTY) | `0.9.0` |
| Wake-ups UI ← worker | `async-channel` | `2.x` (lockfile) |
| Worker channels | `crossbeam-channel` | `0.5.x` (lockfile) |

All versions are locked in `Cargo.lock`.

### Why the git revision instead of crates.io `libghostty-vt 0.2.2`

The crates.io release pins a July 2026 Ghostty commit whose `build.zig.zon`
requires Zig `0.15.2`, and its build script only looks for `zig` on `PATH`.
Upstream `master` at the pinned revision builds the tagged `vt-1.0.2`
release with Zig `0.17.0`, is covered by upstream's own Windows MSVC CI, and
has a substantially newer safe API (effect handlers, `Snapshot::cursor`,
`Snapshot::clean`, `CellWide`, mode helpers). Revisit when a crates.io
release catches up.

Linking: default static link (`ghostty-vt-static.lib`), no DLL to ship.
The Ghostty source is fetched by the build script at build time (network
required on first build; `GHOSTTY_SOURCE_DIR` can point at a local
checkout for offline builds).

## Architecture as built

```
crates/pty       terminal-pty   ConPTY spawn, blocking reader/writer threads,
                                bounded channels, executable lookup (no shell)
crates/terminal  terminal-core  Ghostty adapter (Engine, !Send), owned
                                RenderSnapshot, SessionHandle + worker thread.
                                No GPUI dependency.
crates/app       terminal-app   GPUI window, TerminalView, custom
                                TerminalElement, key/IME routing. Binary: terminal.exe
```

- The session worker thread creates **and** owns the Ghostty engine and the
  PTY; all engine mutation is serialized there. Terminal query replies
  (DSR, DA, DECRQM, XTVERSION, size) go engine → PTY writer, never to the UI.
- Snapshots are published to a latest-value slot (`Arc<RenderSnapshot>`),
  throttled to ≥ 8 ms apart while output streams; the UI is woken through a
  1-slot coalescing channel and draws only when a new generation arrives.
- PTY output is processed in ≤ 256 KiB batches between command checks so
  floods cannot starve input. Raw bytes are never dropped (bounded queues
  apply backpressure to the reader).
- OSC 52 clipboard callbacks are intentionally not registered (denied).
  Titles/directories from the stream are stripped of control characters and
  capped at 256 chars.

## Validation evidence (Windows 11, Intel GPU, actually run)

- `cargo test --workspace`: 19 headless VT fixtures, 4 raw ConPTY tests,
  4 session integration tests (real PowerShell `echo hello`, `2 + 2`,
  resize, flood of ~1.6 MB, exit code, missing executable), 5 unit tests —
  all pass.
- `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check`: clean.
- `terminal.exe` launched: GPUI created a D3D11.1 device, resolved
  Cascadia Mono, computed a 118×32 grid from the 960×600 window, resized
  the session to match, and painted the PowerShell prompt (debug frame log:
  1 glyph run, cursor at column 19 = `PS C:\Users\dogan> `). Idle redraws
  stop after the last snapshot (5 frames in a 10 s idle run).
- Manual smoke test (2026-12-03, user at the keyboard, debug build):
  launch, typing `echo hello` / `2 + 2`, and resizing the window worked;
  closing the window exited the app. Not yet reported: Up-arrow history,
  Ctrl+C, `exit`, wide glyphs, IME, DPI changes. See `docs/smoke-test.md`.

## Findings / upstream limitations discovered

1. **ConPTY + `PSEUDOCONSOLE_INHERIT_CURSOR`.** portable-pty sets this flag,
   so conhost sends `ESC[6n` on startup and stalls the child until it is
   answered. Ghostty answers it automatically in the real session; raw PTY
   tests must answer it themselves.
2. **ConPTY output after exit.** The child can exit before its last output
   has been delivered, and ConPTY does not signal EOF until the
   pseudo-console is closed. The worker polls `try_wait` and then drains
   until the pipe is idle for 100 ms (max 2 s) before reporting exit.
3. **GPUI re-entrancy.** Creating the pseudo-console on the UI thread
   (inside or right after window construction) produced
   `RefCell already borrowed` errors from GPUI's Windows window procedure.
   PTY creation now happens on the session worker thread.
4. **GPUI redraw loop.** Calling `Entity::update` during prepaint marks the
   view dirty and schedules another frame indefinitely; the element now only
   updates the view when grid geometry actually changes.
5. GPUI's `shape_line(force_width)` corrects glyph positions per *glyph
   index*, so only runs of single-width, single-codepoint cells are shaped
   together; wide cells, combining sequences and the cursor cell are shaped
   individually at their own cell origin.
6. GPUI's `TextSystem::font_id` is private in 0.2.2; font availability is
   checked through `all_font_names()`.
7. DXGI debug layer is absent on a normal machine. Debug builds of GPUI
   (`#[cfg(debug_assertions)]` in `platform/windows/directx_devices.rs`)
   call `DXGIGetDebugInterface1`, which fails with `HRESULT(0x887A002D)`
   `DXGI_ERROR_SDK_COMPONENT_MISSING`; GPUI logs it once and creates a
   normal (non-debug) device. Harmless, but it looked like a failure, so
   `Cargo.toml` now builds GPUI without debug assertions in the dev profile
   (`[profile.dev.package.gpui]`, plus `[profile.dev.build-override]`
   because GPUI's build script uses the same cfg to precompile shaders).
   Debug builds therefore no longer probe the debug layer, use precompiled
   shaders instead of reading `shaders.hlsl` from the cargo registry at
   runtime, and need `fxc.exe` like release builds. GPUI's own internal
   debug assertions are off in debug builds as a result.
   Closing the window also logs GPUI teardown noise ("window not found",
   `0x80040102` invalid window handle) and the shell reports exit code 1
   because it is killed on close.
8. GPUI release builds precompile HLSL with `fxc.exe` and only search
   `PATH` or the hardcoded SDK `10.0.26100.0`; this machine has
   `10.0.28000.0`. `scripts/build.ps1` sets `GPUI_FXC_PATH` to the newest
   installed x64 `fxc.exe` (CI does the same); since finding 7 this
   applies to debug builds too.

## Licensing

| Component | License |
|---|---|
| Ghostty / libghostty-vt | MIT |
| libghostty-rs | MIT OR Apache-2.0 (repository LICENSE: MIT) |
| gpui | Apache-2.0 |
| portable-pty | MIT |

Static linking means Ghostty's MIT notice must be shipped with binaries
(Phase 9 packaging). No Ghostty branding is used.

## Consequences

- Building requires Zig 0.17.x and network access on first build.
- The engine type is `!Send` by construction; it must stay on its worker.
- GPUI is the crates.io `0.2.2` release, which can lag Zed's in-tree GPUI;
  newer APIs may differ. Upgrades should be deliberate.
