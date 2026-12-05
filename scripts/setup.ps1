# Installs / checks the toolchain needed to build on Windows x64.
# Safe to re-run. Does not modify anything that is already present.
$ErrorActionPreference = 'Stop'

$ZigVersion = '0.17.0'

Write-Host '== Rust'
if (-not (Get-Command rustup -ErrorAction SilentlyContinue)) {
    throw 'rustup not found. Install from https://rustup.rs (MSVC host), then re-run.'
}
# rust-toolchain.toml selects the pinned version; this installs it if missing.
rustup show active-toolchain

Write-Host '== MSVC Build Tools'
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
if (-not (Test-Path $vswhere)) {
    throw 'Visual Studio Build Tools not found. Install "Desktop development with C++".'
}
& $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath

Write-Host "== Zig $ZigVersion"
$zig = Get-Command zig -ErrorAction SilentlyContinue
if (-not $zig) {
    $pkg = Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages" -Filter zig.exe -Recurse -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -like "*$ZigVersion*" } | Select-Object -First 1
    if (-not $pkg) {
        Write-Host "Installing Zig $ZigVersion with winget..."
        winget install zig.zig --version $ZigVersion --accept-package-agreements --accept-source-agreements --disable-interactivity
        $pkg = Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages" -Filter zig.exe -Recurse |
            Where-Object { $_.FullName -like "*$ZigVersion*" } | Select-Object -First 1
    }
    Write-Host "Zig found at $($pkg.FullName). build.ps1 adds it to PATH for the build."
} else {
    & zig version
}
