param([switch]$SkipNative)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Set-Location -LiteralPath $root
$localTemp = Join-Path $root '.tools/tmp'
New-Item -ItemType Directory -Force -Path $localTemp | Out-Null
$env:TEMP = $localTemp
$env:TMP = $localTemp

function Assert-LastCommand([string]$Name) {
  if ($LASTEXITCODE -ne 0) {
    throw "$Name failed with exit code $LASTEXITCODE"
  }
}

& npm.cmd run build
Assert-LastCommand 'Frontend build'
& npm.cmd test
Assert-LastCommand 'Layout tests'
& python.exe contracts/v1/check.py --tsc (Join-Path $root 'node_modules/typescript/lib/tsc.js')
Assert-LastCommand 'Contract checks'

if (-not $SkipNative) {
  $toolchain = Join-Path $root '.tools/rustup/toolchains/stable-x86_64-pc-windows-gnu/bin'
  $localCargo = Join-Path $toolchain 'cargo.exe'
  $cargoArguments = @('test', '--manifest-path', 'src-tauri/Cargo.toml')
  if (Test-Path -LiteralPath $localCargo) {
    $env:CARGO_HOME = Join-Path $root '.tools/cargo'
    $env:RUSTUP_HOME = Join-Path $root '.tools/rustup'
    $nativeBin = Join-Path $root '.tools/rustup/toolchains/stable-x86_64-pc-windows-gnu/lib/rustlib/x86_64-pc-windows-gnu/bin/self-contained'
    $env:RUSTC = Join-Path $toolchain 'rustc.exe'
    $env:CC_x86_64_pc_windows_gnu = Join-Path $root '.tools/bin/zig-cc.exe'
    $env:AR_x86_64_pc_windows_gnu = Join-Path $root '.tools/bin/ar.cmd'
    Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue
    $cargoArguments += '--offline'
    $env:ZIG_GLOBAL_CACHE_DIR = Join-Path $root '.tools/zig-cache'
    $env:PATH = "$root/.tools/bin;$toolchain;$nativeBin;$env:PATH"
    $env:CARGO_BUILD_JOBS = '6'
    $cargo = $localCargo
  } else {
    $cargo = 'cargo.exe'
  }
  & $cargo @cargoArguments
  Assert-LastCommand 'Rust tests'
}
