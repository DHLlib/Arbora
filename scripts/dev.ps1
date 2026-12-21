$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Set-Location -LiteralPath $root
$localTemp = Join-Path $root '.tools/tmp'
New-Item -ItemType Directory -Force -Path $localTemp | Out-Null
$env:TEMP = $localTemp
$env:TMP = $localTemp

$toolchain = Join-Path $root '.tools/rustup/toolchains/stable-x86_64-pc-windows-gnu/bin'
if (Test-Path -LiteralPath (Join-Path $toolchain 'cargo.exe')) {
  $env:CARGO_HOME = Join-Path $root '.tools/cargo'
  $env:RUSTUP_HOME = Join-Path $root '.tools/rustup'
  $nativeBin = Join-Path $root '.tools/rustup/toolchains/stable-x86_64-pc-windows-gnu/lib/rustlib/x86_64-pc-windows-gnu/bin/self-contained'
  $env:RUSTC = Join-Path $toolchain 'rustc.exe'
  $env:CC_x86_64_pc_windows_gnu = Join-Path $root '.tools/bin/zig-cc.exe'
  $env:AR_x86_64_pc_windows_gnu = Join-Path $root '.tools/bin/ar.cmd'
  Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue
  $env:ZIG_GLOBAL_CACHE_DIR = Join-Path $root '.tools/zig-cache'
  $env:FILEMIND_DATA_DIR = Join-Path $root '.tools/app-data'
  $env:PATH = "$root/.tools/bin;$toolchain;$nativeBin;$env:PATH"
  $env:CARGO_BUILD_JOBS = '6'
}

& npm.cmd run tauri dev
exit $LASTEXITCODE
