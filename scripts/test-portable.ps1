# Exercise the actual ZIP without inheriting the build script's data paths.
param([string]$ArchivePath)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
if (-not $ArchivePath) {
  $ArchivePath = Join-Path $root 'release/FileMind-Windows-x64.zip'
}
$ArchivePath = (Resolve-Path -LiteralPath $ArchivePath).Path
$base = Join-Path $root '.tools/tmp'
New-Item -ItemType Directory -Force -Path $base | Out-Null
$base = (Resolve-Path -LiteralPath $base).Path
$name = 'FileMind portable ' + [guid]::NewGuid().ToString('N')
$dir = Join-Path $base $name
New-Item -ItemType Directory -Path $dir | Out-Null
try {
  Expand-Archive -LiteralPath $ArchivePath -DestinationPath $dir
  $info = [System.Diagnostics.ProcessStartInfo]::new((Join-Path $dir 'FileMind.exe'))
  $info.WorkingDirectory = $root
  $info.UseShellExecute = $false
  $info.WindowStyle = 'Hidden'
  $info.RedirectStandardError = $true
  $info.StandardErrorEncoding = [Text.Encoding]::UTF8
  $info.EnvironmentVariables.Remove('FILEMIND_DATA_DIR')
  $info.EnvironmentVariables.Remove('WEBVIEW2_USER_DATA_FOLDER')
  foreach ($pass in 1..2) {
    $app = [System.Diagnostics.Process]::Start($info)
    $stderr = $app.StandardError.ReadToEndAsync()
    try {
      $timer = [Diagnostics.Stopwatch]::StartNew()
      do {
        if ($app.WaitForExit(250)) {
          throw "Early exit $($app.ExitCode) $($stderr.Result)"
        }
        $app.Refresh()
        if ($app.MainWindowTitle -eq 'FileMind' -and $app.Responding -and
            (Test-Path -LiteralPath (Join-Path $dir '.filemind-data/EBWebView')) -and
            (Test-Path -LiteralPath (Join-Path $dir '.filemind-data/sqlite-tmp') -PathType Container)) {
          $child = Get-CimInstance Win32_Process -Filter "ParentProcessId=$($app.Id) AND Name='msedgewebview2.exe'"
          if ($child) { break }
        }
      } while ($timer.Elapsed.TotalSeconds -lt 20)
      if (!$child -or $app.WaitForExit(1500)) { throw "No stable WebView2 window on launch $pass" }
      Write-Output "Launch $pass OK: FileMind PID $($app.Id), WebView2 PID $($child.ProcessId)"
      if (!$app.CloseMainWindow() -or !$app.WaitForExit(5000) -or $app.ExitCode -ne 0) {
        throw 'The window did not exit normally'
      }
    } finally {
      if (!$app.HasExited) { Stop-Process -InputObject $app }
      $app.Dispose()
      $child = $null
    }
  }
} finally {
  $actual = (Resolve-Path -LiteralPath $dir).Path
  if ((Split-Path -Parent $actual) -eq $base -and (Split-Path -Leaf $actual) -eq $name) {
    Start-Sleep -Seconds 2
    try { Remove-Item -LiteralPath $actual -Recurse -Force }
    catch { Write-Warning "Could not clean up $actual. $($_.Exception.Message)" }
  }
}
