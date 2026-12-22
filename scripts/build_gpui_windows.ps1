[CmdletBinding()]
param([switch]$SkipTests)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$target = 'x86_64-pc-windows-msvc'
$oldFlags = $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
$oldTarget = $env:CARGO_TARGET_DIR
try {
    if (-not $env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = Join-Path $root 'rust\target' }
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = "$oldFlags -C target-feature=+crt-static".Trim()
    $cargoOptions = @('--locked','--workspace','--manifest-path', (Join-Path $root 'rust\Cargo.toml'), '--target', $target)
    if (-not $SkipTests) {
        & cargo test @cargoOptions
        if ($LASTEXITCODE -ne 0) { throw 'Rust tests failed.' }
    }
    & cargo build --release @cargoOptions
    if ($LASTEXITCODE -ne 0) { throw 'Cargo release build failed.' }
    $exe = Join-Path $env:CARGO_TARGET_DIR "$target\release\XmlMergeTool.exe"
    $dest = Join-Path $root 'dist\gpui'
    New-Item -ItemType Directory -Path $dest -Force | Out-Null
    Copy-Item -LiteralPath $exe -Destination (Join-Path $dest 'XmlMergeTool.exe') -Force
    Get-FileHash -Algorithm SHA256 (Join-Path $dest 'XmlMergeTool.exe')
}
finally {
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = $oldFlags
    $env:CARGO_TARGET_DIR = $oldTarget
}
