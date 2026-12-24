param([switch]$SkipNative, [switch]$Desktop, [string]$BenchmarkRoot)
. (Join-Path $PSScriptRoot 'environment.ps1')
if ($SkipNative -and ($Desktop -or $BenchmarkRoot)) { throw 'Native verification is required for desktop and performance tests' }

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
& python.exe -B tests/test_filemind_map.py
Assert-LastCommand 'Read-only map checks'

if ($SkipNative) {
  Write-Warning 'Native tests skipped'
  exit 0
}
$cargoArguments = @('test','--locked','--manifest-path','src-tauri/Cargo.toml')
if ($Desktop -or $BenchmarkRoot) {
  $cargoArguments += @('--release','--features','portable','--','--include-ignored','--nocapture','--test-threads=1')
  if ($BenchmarkRoot) {
    $env:FILEMIND_BENCH_ROOT = (Resolve-Path -LiteralPath $BenchmarkRoot).Path
  } else {
    $cargoArguments += @('--skip','existing_tree')
  }
  if (-not $Desktop) { $cargoArguments += @('--skip','offline_window') }
}
& cargo.exe @cargoArguments
Assert-LastCommand 'Rust tests'
