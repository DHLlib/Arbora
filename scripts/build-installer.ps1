# Build the regular per-user installer, optionally also bundling the offline runtime.
param([switch]$IncludeOffline)
. (Join-Path $PSScriptRoot 'environment.ps1')
$tauri = Join-Path $root 'node_modules/.bin/tauri.cmd'
$version = (Get-Content -Raw -Encoding utf8 (Join-Path $root 'src-tauri/tauri.conf.json') | ConvertFrom-Json).version
$release = Join-Path $root 'release'
$null = New-Item -Type Directory -Force -Path $release
$target = Join-Path $root 'src-tauri/target'
$env:CARGO_TARGET_DIR = $target
$hostInfo = & rustc.exe -vV
if ($LASTEXITCODE -ne 0 -or !($hostInfo -match '^host: x86_64-pc-windows-')) {
  throw 'Build this installer with a Windows x64 Rust toolchain'
}
# Never reuse the portable binary, even if its source files are unchanged.
& $tauri build --ci --no-bundle -- --locked
if ($LASTEXITCODE) { throw 'Installer application build failed' }
$bundle = Join-Path $target "release/bundle/nsis/Arbora_${version}_x64-setup.exe"
function New-ArboraInstaller([string]$Suffix, [string[]]$Options) {
  & $tauri bundle --ci --bundles nsis @Options
  if ($LASTEXITCODE -or !(Test-Path -LiteralPath $bundle)) { throw 'NSIS packaging failed' }
  $out = Join-Path $release "Arbora-$version-Windows-x64$Suffix-Setup.exe"
  Copy-Item -LiteralPath $bundle -Destination $out -Force
  Get-Item -LiteralPath $out | Select-Object FullName,Length
}
New-ArboraInstaller '' @('--config', (Join-Path $root 'src-tauri/tauri.online.conf.json'))
if ($IncludeOffline) { New-ArboraInstaller '-Offline' @() }
