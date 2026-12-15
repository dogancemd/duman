# Interactive smoke test (Windows)

Run on a real Windows desktop session. Record date, Windows build, GPU,
display scale and results in the table at the bottom.

1. Build: `.\scripts\build.ps1` (or `cargo build -p duman`).
2. Launch: `.\target\debug\duman.exe` (logs go to the console; set
   `RUST_LOG=info,terminal=debug` for per-frame logs).
3. Expect a window titled **terminal** showing the PowerShell 7 prompt
   (Windows PowerShell if `pwsh.exe` is not installed), with a block cursor.
4. Type `echo hello` and press Enter → the next line shows `hello`.
5. Type `2 + 2` and press Enter → `4`.
6. Press Up → the previous command is recalled (PSReadLine, encoded cursor key).
7. Type `sleep 30`, press Ctrl+C → the command is interrupted.
8. Resize the window by dragging an edge several times, then maximize and
   restore → text reflows, no garbage cells, prompt still usable.
   Run `$Host.UI.RawUI.WindowSize` to confirm the reported size changes.
9. Optional: `Write-Output "漢字 😀 e`u{0301}"` → wide glyphs take two cells,
   the next character is not overlapped.
10. Optional (IME): switch to a CJK IME, compose a word → composition text is
    shown at the cursor, committed text appears once.
11. Close the window with the X button → the app exits within ~2 s, and no
    stray `pwsh.exe`/`OpenConsole.exe` remains (`Get-Process pwsh`).
12. Launch again and type `exit` → the window closes by itself.

Selection, clipboard and mouse (Phase 4 increment):

13. Run `Get-ChildItem C:\Windows | Select-Object -First 40`. Drag across a
    few names → they highlight; Ctrl+Shift+C, then paste into Notepad → same
    text, rows separated by line breaks, no trailing spaces.
14. Double-click a word → only the word highlights; triple-click → the whole
    line. Type any key → the highlight disappears.
15. Drag from the middle of the screen up past the top edge and hold → the
    view scrolls into history and the selection keeps growing; release stops it.
16. Right-click → a menu opens at the pointer (Copy greyed out without a
    selection). With a selection, Copy copies it; Paste pastes at the prompt.
17. Copy two lines of text (e.g. `echo one` / `echo two`) from Notepad and
    press Ctrl+Shift+V in **cmd.exe** (run `cmd` first) → a "Paste 2 lines?"
    dialog appears; Cancel pastes nothing, Paste runs both. In PowerShell 7
    (bracketed paste) no dialog appears and both lines land in the prompt.
18. Run `wsl htop` or any mouse-aware TUI if available → clicks act inside the
    program; Shift+drag still selects text. Optional if no such program.
19. In a git repository run `git log` (its pager uses the alternate screen)
    → the wheel scrolls the log, not the terminal scrollback. Press `q`.
20. Run `ping -n 30 127.0.0.1` and press Ctrl+C → it stops (never copies).
21. Type `echo world` (no Enter), click on the `w` → the cursor jumps there;
    type `hello ` → the line reads `echo hello world`. Click far right of the
    text → the cursor goes to the end, not past it.

Input editor (PowerShell; see the README):

22. Type `echo one two`, double-click `one` → it highlights; type `1` →
    `echo 1 two`. Shift+Home selects to the start, Ctrl+C copies it, Ctrl+Z
    undoes the last edit, Escape clears the line.
23. Type `Get-ChildI` and press Tab → `Get-ChildItem`. Type ` C:\Win` and
    press Tab → a list of matches opens; Tab or Down cycles, Enter accepts,
    Escape reverts.
24. Type `if ($true) {` and press Enter → a new line opens and nothing runs;
    type `'ok'`, Shift+Enter, `}`, Enter → `ok` is printed.
25. Press Up → the last command comes back. Clear it, type `git`, press Up
    → only commands starting with `git`.
26. Run `Start-Sleep 3` and type `dir` while it runs → when the prompt
    returns, `dir` is in the editor, not lost.
27. Run `cmd`, type `echo hi` → raw input (no editor); `exit` returns to
    PowerShell and the editor is back. `python` or `vim` behave as usual.
28. On the bottom row, type a command longer than the window is wide → it
    wraps onto new rows, the view shifts up, the caret stays visible.
29. With `$env:TERMINAL_INPUT_EDITOR = '0'` set before launching, the editor
    is off and PSReadLine works as before.

Scrollbar:

30. Run `1..300` so there is history. No scrollbar is visible. Scroll with the
    wheel → a thin bar appears at the right edge, then fades out about a
    second after you stop. New output while at the bottom does not show it.
31. Move the pointer to the right edge → the bar appears and the pointer is an
    arrow; drag the thumb → the view follows; click the track above or below
    → the view jumps there. Move away → it fades.
32. Run `git log` or `vim` (alternate screen) → no scrollbar.

Tabs:

33. A tab bar shows one tab. Run `cd C:\Windows` → the tab label becomes
    `Windows`, and so does the window title.
34. Ctrl+Shift+T (or `+`) → a second tab opens to the right, focused, with a
    prompt in `C:\Windows`. Typing goes to it.
35. Run `1..100` in tab 2, Ctrl+Tab → tab 1 shows its own output, unchanged.
    Ctrl+Shift+Tab, Ctrl+1, Ctrl+2, Ctrl+9 and clicking tabs all switch.
36. Resize the window while on tab 1, then switch to tab 2 → tab 2 reflows to
    the new size.
37. In tab 2, Ctrl+W and Ctrl+T still reach the shell (no tab closes or opens).
    On a layout with AltGr, AltGr+digit still types its character.
38. `exit` in one tab → only that tab closes. Middle click or `×` closes
    another. Closing the last tab quits the app; Task Manager shows no
    leftover `pwsh`/`conhost` from closed tabs.

Settings and vertical tabs:

39. Ctrl+, (or the gear at the right of the tab bar) → the settings page
    replaces the terminal; the window title is `Settings`. Esc, Ctrl+, or
    Close returns to the same tab with focus (typing works at once).
40. Tab layout → Vertical → tabs move to a sidebar on the left with
    `New tab` and `Settings` at the bottom; the terminal reflows to the
    narrower width. Open 3+ tabs: clicking, `×`, middle click and all tab
    shortcuts work as in the strip. Switch back to Horizontal.
41. Font size `+`/`−`/Reset → every tab's text resizes at once and the shell
    reflows (check a background tab too). Pick another font, then Automatic.
42. New tabs open in → Home folder; from a tab in `C:\Windows`, Ctrl+Shift+T
    → the new tab starts in your home folder.
43. Input editor → Off, open a new tab → plain PSReadLine there; older tabs
    keep the editor.
44. Vertical layout: hover the sidebar's right edge → resize pointer and a
    highlight. Drag it wider/narrower, including fast drags over the terminal
    and releasing outside the window → the sidebar follows and stops at
    120/600 px (and always leaves the terminal room); the terminal reflows.
    Double-click the edge → back to 210 px.
45. The expanded sidebar ends with a `« Collapse` row at the very bottom.
    It (or Ctrl+B) collapses the sidebar to a narrow rail (terminal widens):
    one button per tab numbered 1, 2, 3…, the active one highlighted with a
    blue edge, hovering shows the tab name. The bottom row turns into `»` in
    the same spot; it (or Ctrl+B) expands the sidebar again at the same
    width. Middle click closes a tab in the strip, the sidebar and the rail;
    `+` and the gear work in both. In the Horizontal layout, Ctrl+B reaches
    the shell (e.g. `bash` in WSL moves the cursor left; tmux prefix works).
46. Quit and restart → the choices are kept (including sidebar width and
    visibility). `Open settings file` opens the
    JSON in the default editor.

Split panes:

47. `cd C:\Windows`, then Ctrl+Shift+D → the pane splits in two side by side;
    the new right pane is focused, starts in `C:\Windows`, and the left one is
    dimmed. Both shells reflow to their half (run `$Host.UI.RawUI.WindowSize`).
48. Ctrl+Shift+E in the right pane → it splits top/bottom. Ctrl+Alt+Left /
    Right / Up / Down moves focus between the three panes (window title and
    tab label follow); clicking a pane focuses it too.
49. Drag a divider (pointer turns into a resize arrow, line highlights),
    including fast drags and releasing outside the window → panes resize and
    stop at 80 px; double-click the divider → even split.
    Ctrl+Alt+Shift+Arrow moves the nearest divider in 5 % steps.
50. Ctrl+Shift+Enter → the focused pane fills the tab; again → the split is
    back with the same sizes.
51. `exit` in one pane → it closes and its neighbour takes the space and the
    focus. Ctrl+Shift+W closes the focused pane; on the last pane it closes
    the tab. `×` on a split tab closes all its panes.
52. With a wallpaper set, it spans all panes (one image, not one per pane).
53. In a tab with one pane, Ctrl+Shift+Enter inserts a new line in the
    input editor, and Ctrl+Alt+Arrow reaches the shell.
54. Right-click a pane → Split pane right / left / down / up each open the new
    pane on that side. Right-click an unfocused pane → it is focused and the
    menu acts on it. Maximize pane / Restore panes and Close pane work. Near
    the window's right or bottom edge the menu stays inside the window. Esc,
    a click outside, or scrolling closes it. In `vim` with `:set mouse=a`, a
    right-click goes to vim; Shift+right-click opens the menu.
55. Settings → Shortcuts tab → every action is listed by group with its
    keys. Press `+` next to *New tab*, then Ctrl+Alt+N → a key cap appears
    and *Reset* shows; Ctrl+Alt+N now opens a tab, and Ctrl+Shift+T still
    does. While waiting for keys, window shortcuts do not run (the key
    pressed is recorded instead), and Esc only cancels.
56. Press `+` next to *Split pane left*, then Ctrl+Shift+T → a note says
    it moved from *New tab*; Ctrl+Shift+T now splits left, and the context
    menu shows Ctrl+Shift+T next to *Split pane left*. Press `+` and then a
    plain letter → an error note; the page keeps waiting for keys.
57. `×` on Copy's Ctrl+Shift+C → Ctrl+Shift+C now reaches the shell. *Reset
    all* → every default is back. Change one shortcut, quit and restart →
    it is kept, and `settings.json` lists only that action under
    `keybindings`.

### Shells (profiles)

58. Click `▾` next to `+` → a menu lists PowerShell (default), Windows
    PowerShell, Command Prompt and each WSL distribution (not
    docker-desktop), numbered 1–9. Click *Command Prompt* → a new tab shows
    the `C:\...>` prompt and is labelled *Command Prompt*; `dir` and
    `echo %PATH%` work, and there is no input editor (keys go straight in).
59. Ctrl+Shift+Space → the menu opens at the top-left of the terminal with
    the first row highlighted; Down/Up move, Enter opens; Esc closes it.
    Open it again and press the WSL distribution's digit → a Linux shell
    starts in the Linux home (`pwd` → `/home/<user>`).
60. In a PowerShell tab, `cd C:\Windows`, then open a WSL tab from the menu
    → `pwd` shows `/mnt/c/Windows`. Ctrl+Shift+D in the WSL tab → the new
    pane is WSL too.
61. Settings → *Profiles* → *Command Prompt* → *Make default* →
    Ctrl+Shift+T and `+` now open Command Prompt, and the menu marks it
    *(default)*. Restart → still the default.
62. Vertical layout: the *New tab* row ends in a `▾` that opens the same
    menu; collapsed rail: right-click `+` opens it.
63. Settings → *Profiles* → *Defaults* shows font, size, cursor, palette and
    wallpaper; change the palette → every open tab changes.
64. Select *Ubuntu* → set its palette to Dracula and its font size to 18 →
    only Ubuntu tabs change, live; *Default* on each puts them back.
65. Ubuntu → Wallpaper *Own picture…* → pick a picture → Ubuntu tabs show
    it, PowerShell tabs keep the default one (or none). Ctrl+Shift+D in an
    Ubuntu tab → one picture spans both panes (they share a profile).
66. *+ New profile* → a profile named *New profile* is selected. Type a
    name, press Enter → the list and the new-tab menu show it. Click
    *Custom*, enter `C:\Program Files\Git\bin\bash.exe` (or *Browse…*) and
    `-i -l` → the menu opens Git Bash. Esc in a box with an unsaved edit
    puts the old text back; Esc in an unchanged box closes settings.
67. *Move up* / *Move down* change the menu order and digits; *Duplicate*
    adds "<name> copy" below; *Delete* removes it (not offered for the last
    profile). Restart → everything kept; `settings.json` has a `profiles`
    list with `shell` and `appearance` entries.
68. Ctrl+Shift+K in a tab whose profile sets its own cursor switches that
    profile's cursor; in other tabs it switches the default one.

### Git

69. In a PowerShell tab, `cd` into a git repository → a bar under the
    terminal shows `⎇ <branch>`, the changed-file counts (or `✓`) and the
    folder on the right. `cd ~` (not a repository) → the bar disappears.
    A Command Prompt tab shows no bar.
70. In the repository, `git switch -c smoke-test` → the bar shows
    `smoke-test` once the prompt returns. Create a file → `?1`; `git add` it
    → `+1`. Switch to another app, run `git stash -u` there, come back → the
    counts clear and `1 stashed` appears.
71. Click the branch → a list opens above it with the current branch ticked
    and the others below, each with an age; Esc closes it. Click another
    branch → the list closes and the bar shows it.
72. Edit a tracked file that differs between two branches, then click the
    other branch → git's error lists the file, with *Stash & switch*,
    *Bring changes*, *Commit…* and *Cancel*. *Commit…* → the prompt holds
    `git commit -am ""` with the caret between the quotes. Retry with
    *Stash & switch* → the switch goes through and `1 stashed` shows;
    `git stash pop` brings the edit back.

| Date | Windows build | GPU | Scale | Steps passed | Notes |
|---|---|---|---|---|---|
| 2026-12-03 | 10.0.26300 (Win 11 Home) | Intel (D3D11.1) | not recorded | 1–5, 8 (user-reported); 11 partly: window closed and app exited, stray-process check not run | Debug build. 6, 7, 9, 10, 12 not yet run/reported. Debug-only `0x887A002D` DXGI debug-layer message is expected (ADR 0001, finding 7). |
