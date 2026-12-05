# ADR 0002: Input editor for integrated shells

Status: accepted (2026-12-03), PowerShell only.

## Context

In a classic terminal the command line belongs to the shell's line editor
(PSReadLine). The terminal only sees a grid of cells, so mouse selection,
clicking to place the cursor and familiar text-editing keys can only be
approximated (e.g. click-to-move by sending arrow keys). Warp instead edits
the command in the terminal itself and hands the shell only finished
commands. We studied Warp's documentation and public source to learn its
approach; no code was taken (it is AGPL-3.0).

## Decision

The app owns the command line while an integrated shell waits at its prompt.

- **Activation.** The app starts PowerShell with
  `-NoExit -EncodedCommand <crates/terminal/shell/pwsh.ps1>`. The script runs
  after the user's profile, wraps `prompt`, and ends each prompt with
  `ESC ] 7777 ; terminal ; prompt BEL`. The session worker scans PTY output
  for these private OSC messages (`shell_integration::ShellScanner`, split
  reads and both terminators handled) and feeds the emulator up to each one
  before acting. The editor is active only between that marker and the next
  submit, so programs, nested shells, `cmd.exe` and WSL keep raw input. The
  encoded command avoids writing a file and the execution policy.
- **Requests to the shell.** The app writes the request into a per-session
  inbox file (`%TEMP%\terminal-editor-*.txt`, path passed in
  `TERMINAL_EDITOR_INBOX`, removed from the shell's environment so children
  do not inherit it) and types a key chord bound by the script:
  Alt+1 runs the inbox command (`Replace` + `AcceptLine`, so the command is
  echoed and saved to history as if typed), Alt+2 completes
  (`TabExpansion2`), Alt+3 returns typeahead. An earlier design typed a
  base64 payload into PSReadLine; it flashed on screen and could scroll the
  screen when it wrapped on the last row, so it was replaced.
- **Replies.** `complete;<index>;<length>;<b64 text>.<b64 label>,...`
  (UTF-16 offsets), `typeahead;<b64>`, `history;<b64 path>` and
  `incomplete` (the parser reports `IncompleteInput`; nothing ran and the
  editor adds a line).
- **Drawing.** The editor is composed into a copy of the grid at the shell's
  cursor (`editor::compose`), so the normal cell painter draws it with
  correct wide-character and font handling. Selection, IME composition and
  the completion list are cell styles. If the text needs more rows than are
  left, the view shifts up; the caret always stays visible. The last known
  prompt position is kept while the shell briefly hides its cursor.
- **Typeahead.** Text typed while a command runs is buffered by the console;
  on the next prompt the worker sends Alt+3 and the script hands it back.
  Text that reaches the worker after the prompt marker but before the UI saw
  it is redirected to the editor too.

## Consequences

- Editing is consistent with other text editors, independent of the user's
  PSReadLine key bindings. PSReadLine still executes commands and keeps
  history, so profiles, prompts (oh-my-posh etc.) and history files work.
- PSReadLine's prediction is turned off (the editor replaces it) and Vi edit
  mode is switched to Windows mode because Vi would intercept the chords.
- Not yet: Ctrl+R search, syntax colors, other shells (bash/zsh via WSL would
  need their own script). The wrapped prompt sees `$?` as
  true. Commands containing characters outside the console code page are
  echoed with best-fit substitutes by PSReadLine (the command itself is
  correct).
- Tests: protocol units in `shell_integration`, editor/layout/history/
  compose units in the app crate, and `tests/input_editor_shell.rs` drives a
  real PowerShell through ConPTY (prompt, submit with quotes and non-ASCII,
  multi-line, incomplete input, completion, typeahead).
