. (Join-Path $PSScriptRoot 'environment.ps1')
& npm.cmd run build
if ($LASTEXITCODE -ne 0) { throw 'Frontend build failed' }

# Embed the compiled frontend. No Vite process is launched at runtime.
& cargo.exe build --locked --release --features portable --manifest-path src-tauri/Cargo.toml --target-dir src-tauri/target
if ($LASTEXITCODE -ne 0) { throw 'Native build failed' }

New-Item -ItemType Directory -Force -Path (Join-Path $root 'release') | Out-Null
$binary = Join-Path $root 'release/FileMind.exe'
Copy-Item -LiteralPath (Join-Path $root 'src-tauri/target/release/filemind.exe') -Destination $binary -Force
$files = @($binary)
$loader = Join-Path $root 'src-tauri/target/release/WebView2Loader.dll'
if (Test-Path -LiteralPath $loader) {
  $library = Join-Path $root 'release/WebView2Loader.dll'
  Copy-Item -LiteralPath $loader -Destination $library -Force
  $files += $library
}
$archive = Join-Path $root 'release/FileMind-Windows-x64.zip'
# A newly copied EXE may be briefly locked. Keep the previous ZIP intact
# until a complete replacement has been built.
for ($attempt = 1; $attempt -le 4; $attempt++) {
  $pending = Join-Path $root ("release/FileMind-" + [guid]::NewGuid().ToString('N') + ".zip")
  try {
    Compress-Archive -LiteralPath $files -DestinationPath $pending -ErrorAction Stop
    Move-Item -LiteralPath $pending -Destination $archive -Force
    break
  } catch {
    if (Test-Path -LiteralPath $pending) { Remove-Item -LiteralPath $pending }
    if ($attempt -eq 4) { throw }
    Start-Sleep -Seconds $attempt
  }
}
Get-Item -LiteralPath $binary,$archive | Select-Object FullName,Length
