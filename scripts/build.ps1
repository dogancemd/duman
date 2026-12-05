# Build (and optionally test) the workspace on Windows x64.
#   .\scripts\build.ps1            # debug build of terminal.exe
#   .\scripts\build.ps1 -Release   # release build
#   .\scripts\build.ps1 -Check     # fmt, clippy, tests
param([switch]$Release, [switch]$Check)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

# libghostty-vt's build script invokes `zig` from PATH.
if (-not (Get-Command zig -ErrorAction SilentlyContinue)) {
    $pkg = Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages" -Filter zig.exe -Recurse -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -like '*0.17.*' } | Select-Object -First 1
    if (-not $pkg) { throw 'Zig 0.17.x not found; run scripts\setup.ps1' }
    $env:PATH = "$($pkg.DirectoryName);$env:PATH"
}

# GPUI precompiles HLSL shaders with the Windows SDK's fxc.exe (in every
# profile, see Cargo.toml) and only looks in PATH or one hardcoded SDK
# version, so point it at the newest installed x64 fxc.exe.
if (-not $env:GPUI_FXC_PATH -and -not (Get-Command fxc.exe -ErrorAction SilentlyContinue)) {
    $fxc = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\fxc.exe" -ErrorAction SilentlyContinue |
        Sort-Object { [version]$_.Directory.Parent.Name } -Descending | Select-Object -First 1
    if ($fxc) { $env:GPUI_FXC_PATH = $fxc.FullName }
    else { throw 'fxc.exe not found; install the Windows 10/11 SDK' }
}

if ($Check) {
    cargo fmt --all -- --check; if ($LASTEXITCODE) { exit $LASTEXITCODE }
    cargo clippy --workspace --all-targets -- -D warnings; if ($LASTEXITCODE) { exit $LASTEXITCODE }
    cargo test --workspace; exit $LASTEXITCODE
}

if ($Release) {
    cargo build -p terminal-app --release
} else {
    cargo build -p terminal-app
}
exit $LASTEXITCODE
