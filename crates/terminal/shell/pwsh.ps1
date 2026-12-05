# Shell integration for the `terminal` app's input editor (PowerShell 5.1+
# with PSReadLine). Passed at startup via `-NoExit -EncodedCommand`; the app
# sets TERMINAL_EDITOR_INBOX to a per-session request file.
#
# Protocol:
#   shell -> terminal (OSC sequences ending with BEL)
#     ESC]133;A / 133;B / 133;D;<0|1>      standard prompt marks
#     ESC]7777;terminal;prompt              PSReadLine is idle at an empty
#                                           prompt: the app's editor takes over
#     ESC]7777;terminal;history;<b64 path>  PSReadLine history file
#     ESC]7777;terminal;typeahead;<b64>     text typed before the prompt
#     ESC]7777;terminal;complete;<index>;<length>;<item>,<item>,...
#                                           item = <b64 text>.<b64 list label>
#     ESC]7777;terminal;incomplete          Alt+1 command needs more lines;
#                                           nothing ran
#     ESC]7777;terminal;names               reply to Alt+4: "<inbox>.names" holds
#                                           lines: full|update, $env:PATH,
#                                           $env:PATHEXT, then one command
#                                           name per line
#   terminal -> shell (inbox file written first, then a key chord)
#     Alt+1   inbox: <command>               run the command
#     Alt+2   inbox: <utf16 cursor>\n<text>  complete; reply with `complete`
#     Alt+3   (no inbox)                     report and clear typeahead
#     Alt+4   <inbox>.cmd: full|update       list command names; reply `names`
# Base64 payloads and the inbox are UTF-8.

if ($global:__TerminalIntegrationLoaded) { return }
$global:__TerminalInbox = $env:TERMINAL_EDITOR_INBOX
if (-not $global:__TerminalInbox) { return }
# Child processes (nested shells) must not see it.
Remove-Item Env:TERMINAL_EDITOR_INBOX -ErrorAction SilentlyContinue
if (-not (Get-Module PSReadLine)) {
    try { Import-Module PSReadLine -ErrorAction Stop } catch { return }
}
$global:__TerminalIntegrationLoaded = $true

function global:__TerminalOsc([string]$body) {
    "$([char]27)]$body$([char]7)"
}

function global:__TerminalB64([string]$text) {
    [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($text))
}

function global:__TerminalReadInbox {
    [IO.File]::ReadAllText($global:__TerminalInbox, [Text.UTF8Encoding]::new($false))
}

# The editor replaces PSReadLine's inline suggestions; Vi mode would reinterpret
# the key chords.
try { Set-PSReadLineOption -PredictionSource None -ErrorAction Stop } catch { }
if ((Get-PSReadLineOption).EditMode -eq 'Vi') {
    try { Set-PSReadLineOption -EditMode Windows -ErrorAction Stop } catch { }
}

try {
    $historyPath = (Get-PSReadLineOption).HistorySavePath
    if ($historyPath) {
        [Console]::Write((__TerminalOsc ("7777;terminal;history;" + (__TerminalB64 $historyPath))))
    }
} catch { }

$global:__TerminalOriginalPrompt = $function:prompt
function global:prompt {
    $ok = $?
    $code = $global:LASTEXITCODE
    $text = ''
    try { $text = (& $global:__TerminalOriginalPrompt) -join '' } catch { $text = 'PS> ' }
    $global:LASTEXITCODE = $code
    $status = if ($ok) { 0 } else { 1 }
    # OSC 7: the working directory (new tabs start there).
    $cwd = ''
    try {
        if ($PWD.Provider.Name -eq 'FileSystem') {
            # AbsolutePath is `C:/...` on some .NET versions, `/C:/...` on others.
            $path = ([Uri]$PWD.ProviderPath).AbsolutePath.TrimStart('/')
            $cwd = __TerminalOsc ('7;file://localhost/' + $path)
        }
    } catch { }
    $cwd + (__TerminalOsc "133;D;$status") + (__TerminalOsc '133;A') + $text +
        (__TerminalOsc '133;B') + (__TerminalOsc '7777;terminal;prompt')
}

function global:__TerminalBuffer {
    $buffer = $null
    $cursor = $null
    [Microsoft.PowerShell.PSConsoleReadLine]::GetBufferState([ref]$buffer, [ref]$cursor)
    $buffer
}

# Alt+1: run the command from the inbox (replacing any stray buffer text).
Set-PSReadLineKeyHandler -Chord 'Alt+1' -ScriptBlock {
    try { $command = __TerminalReadInbox } catch { return }
    # An unfinished block (open brace, trailing pipe): let the editor add a
    # line instead of entering PSReadLine's continuation prompt.
    $tokens = $null
    $errors = $null
    $null = [System.Management.Automation.Language.Parser]::ParseInput($command, [ref]$tokens, [ref]$errors)
    if (@($errors | Where-Object { $_.IncompleteInput }).Count -gt 0) {
        [Console]::Write((__TerminalOsc '7777;terminal;incomplete'))
        return
    }
    $buffer = __TerminalBuffer
    [Microsoft.PowerShell.PSConsoleReadLine]::Replace(0, $buffer.Length, $command)
    [Microsoft.PowerShell.PSConsoleReadLine]::AcceptLine()
}

# Alt+2: complete "<cursor>\n<text>" from the inbox with TabExpansion2.
Set-PSReadLineKeyHandler -Chord 'Alt+2' -ScriptBlock {
    $reply = '7777;terminal;complete;0;0;'
    try {
        $request = __TerminalReadInbox
        $split = $request.IndexOf("`n")
        $cursor = [int]$request.Substring(0, $split)
        $text = $request.Substring($split + 1)
        $result = TabExpansion2 -inputScript $text -cursorColumn $cursor
        $items = @($result.CompletionMatches | Select-Object -First 500 |
            ForEach-Object { (__TerminalB64 $_.CompletionText) + '.' + (__TerminalB64 $_.ListItemText) })
        $reply = "7777;terminal;complete;$($result.ReplacementIndex);$($result.ReplacementLength);" +
            ($items -join ',')
    } catch { }
    [Console]::Write((__TerminalOsc $reply))
}

# Alt+4: list the command names PowerShell knows, so the app can mark
# unknown ones without asking about each. "full" (once per session, ~100 ms)
# lists every alias, function and cmdlet, including those of modules not
# imported yet; "update" (after each command, a few ms) lists only what a
# command can change: aliases, functions and imported module commands.
# Programs and scripts on PATH are listed by the app from $env:PATH.
Set-PSReadLineKeyHandler -Chord 'Alt+4' -ScriptBlock {
    try {
        $utf8 = [Text.UTF8Encoding]::new($false)
        $full = [IO.File]::ReadAllText($global:__TerminalInbox + '.cmd', $utf8).Trim() -eq 'full'
        $names = [Collections.Generic.List[string]]::new()
        if ($full) {
            foreach ($c in Get-Command -CommandType Alias, Function, Filter, Cmdlet -ErrorAction Ignore) {
                $names.Add($c.Name)
            }
        } else {
            foreach ($i in Get-ChildItem alias:, function:) { $names.Add($i.Name) }
            foreach ($m in Get-Module) { foreach ($k in $m.ExportedCommands.Keys) { $names.Add($k) } }
        }
        $kind = if ($full) { 'full' } else { 'update' }
        $text = (@($kind, $env:PATH, $env:PATHEXT) + $names) -join "`n"
        [IO.File]::WriteAllText($global:__TerminalInbox + '.names', $text, $utf8)
        [Console]::Write((__TerminalOsc '7777;terminal;names'))
    } catch { }
}

# Alt+3: hand anything typed before the prompt appeared to the editor.
Set-PSReadLineKeyHandler -Chord 'Alt+3' -ScriptBlock {
    $typed = __TerminalBuffer
    [Microsoft.PowerShell.PSConsoleReadLine]::RevertLine()
    [Console]::Write((__TerminalOsc ("7777;terminal;typeahead;" + (__TerminalB64 $typed))))
}
