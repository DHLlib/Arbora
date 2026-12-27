# Run on Windows x64 after the Tauri NSIS tools have been downloaded.
param([string]$MakeNSIS, [string]$ProgramPath)
$ErrorActionPreference = 'Stop'
if ($ProgramPath) { $ProgramPath = (Resolve-Path -LiteralPath $ProgramPath).Path }
if (-not $MakeNSIS) {
  $MakeNSIS = Get-ChildItem -Path "$env:LOCALAPPDATA\tauri\NSIS-*\makensis.exe" -File |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1 -ExpandProperty FullName
}
if (!$MakeNSIS -or !(Test-Path -LiteralPath $MakeNSIS)) { throw 'Specify the path to makensis.exe' }
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$id = [Guid]::NewGuid().ToString('N')
$base = [IO.Path]::GetFullPath((Join-Path $env:LOCALAPPDATA 'Temp'))
$dir = Join-Path $base "FileMindMenuTest-$id"
$subkey = "Software\FileMindMenuTest-$id"
$hk = [Microsoft.Win32.RegistryKey]::OpenBaseKey('CurrentUser','Registry64')
$keys = @("$subkey\Classes\Directory\shell\FileMind.OpenFolder",
          "$subkey\Classes\Directory\Background\shell\FileMind.OpenFolder")
if ($hk.OpenSubKey($subkey) -or (Test-Path -LiteralPath $dir)) { throw 'Test location occupied' }
$null = New-Item -Type Directory -Path $dir
$install = Join-Path $dir '资料, 100% Arbora'
$fixture = Join-Path $dir 'menu-fixture.exe'

function Read-MenuValue([string]$Key, [string]$ValueName='') {
  $k = $hk.OpenSubKey($Key)
  if ($null -eq $k) { return $null }
  try { return $k.GetValue($ValueName) } finally { $k.Close() }
}
function Set-MenuValue([string]$Key, [string]$ValueName, [string]$Value) {
  $k = $hk.CreateSubKey($Key)
  try { $k.SetValue($ValueName, $Value) } finally { $k.Close() }
}
function Invoke-MenuFixture([string]$Path, [string]$Arguments) {
  $proc = Start-Process -FilePath $Path -ArgumentList $Arguments -WindowStyle Hidden -WorkingDirectory $dir -Wait -PassThru
  if ($proc.ExitCode -ne 0) { throw "NSIS fixture failed with exit code $($proc.ExitCode)" }
}
function Confirm-ShellIcon([string]$Location) {
  if (!('ArboraMenuIcons' -as [type])) {
    Add-Type -AssemblyName System.Drawing
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class ArboraMenuIcons {
    [DllImport("shlwapi.dll", CharSet=CharSet.Unicode)]
    public static extern int PathParseIconLocationW(StringBuilder location);
    [DllImport("shell32.dll", CharSet=CharSet.Unicode)]
    public static extern int SHDefExtractIconW(string path, int index, uint flags, out IntPtr large, IntPtr small, uint size);
    [DllImport("user32.dll")]
    public static extern bool DestroyIcon(IntPtr icon);
}
'@
  }
  $path = [Text.StringBuilder]::new($Location)
  $index = [ArboraMenuIcons]::PathParseIconLocationW($path)
  if ($path.ToString() -ne (Join-Path $install 'filemind.exe') -or $index -ne 0) {
    throw "Explorer cannot parse $Location"
  }
  foreach ($size in 16,20,24,32,48) {
    $handle = [IntPtr]::Zero
    $result = [ArboraMenuIcons]::SHDefExtractIconW($path.ToString(), $index, 0, [ref]$handle, [IntPtr]::Zero, $size)
    if ($result -ne 0 -or !$handle) { throw "Explorer cannot extract $size px icon from $Location" }
    try {
      $pixels = [Drawing.Icon]::FromHandle($handle).ToBitmap()
      try {
        $red = $blue = $orange = 0
        for ($y = 0; $y -lt $pixels.Height; $y++) {
          for ($x = 0; $x -lt $pixels.Width; $x++) {
            $p = $pixels.GetPixel($x, $y)
            if ($p.A -lt 128) { continue }
            if ($p.B - $p.R -gt 80) { $blue++ }
            if ($p.R - $p.G -gt 100 -and $p.G -lt 100) { $red++ }
            if ($p.R - $p.B -gt 100 -and $p.G -ge 100 -and $p.G - $p.B -gt 60) { $orange++ }
          }
        }
        if ($pixels.Width -ne $size -or $pixels.Height -ne $size -or !$red -or !$blue -or !$orange) {
          throw "Wrong $size px icon from $Location (red=$red blue=$blue orange=$orange)"
        }
      } finally { $pixels.Dispose() }
    } finally { $null = [ArboraMenuIcons]::DestroyIcon($handle) }
  }
  Write-Output "Explorer extracted tricolor icons at 16, 20, 24, 32 and 48 px from $Location"
}
function Confirm-Menu([bool]$Enabled) {
  for ($i=0; $i -lt 2; $i++) {
    $key = $keys[$i]
    if (!$Enabled) {
      if ($hk.OpenSubKey($key)) { throw "Unexpected menu entry $key" }
      continue
    }
    $arg = @('%1','%V')[$i]
    $cmd = '"' + $install.Replace('%','%%') + '\filemind.exe" --open-folder "' + $arg + '"'
    $icon = '"' + $install + '\filemind.exe",0'
    if ((Read-MenuValue $key 'Icon') -ne $icon) {
      throw "Unexpected icon at $key, got $(Read-MenuValue $key 'Icon')"
    }
    if ((Read-MenuValue $key 'FileMindOwner') -ne 'com.filemind.desktop.open-folder' -or
        (Read-MenuValue $key) -ne '用 Arbora 打开' -or (Read-MenuValue "$key\command") -ne $cmd) {
      throw "Unexpected entry $key label=$(Read-MenuValue $key) command=$(Read-MenuValue "$key\command")"
    }
  }
}

try {
  $hooks = Join-Path $root 'src-tauri\nsis\shell-menu.nsh'
  Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'installer-menu-test.nsi') -Destination $dir
  & $MakeNSIS '/V2' '/INPUTCHARSET' 'UTF8' "/DTEST_ID=$id" "/DHOOKS=$hooks" (Join-Path $dir 'installer-menu-test.nsi')
  if ($LASTEXITCODE) { throw 'NSIS compilation failed' }
  Invoke-MenuFixture $fixture "/D=$install"
  Confirm-Menu $true
  if ($ProgramPath) {
    Copy-Item -LiteralPath $ProgramPath -Destination (Join-Path $install 'filemind.exe')
    foreach ($key in $keys) { Confirm-ShellIcon (Read-MenuValue $key 'Icon') }
  }
  # Simulate upgrading from the first Arbora builds without an Icon value.
  foreach ($key in $keys) {
    $verb = $hk.OpenSubKey($key, $true)
    try { $verb.DeleteValue('Icon') } finally { $verb.Close() }
  }
  Invoke-MenuFixture $fixture "/D=$install"
  Confirm-Menu $true
  $install = Join-Path $dir '新目录 FileMind'
  Invoke-MenuFixture $fixture "/D=$install"
  Confirm-Menu $true
  Invoke-MenuFixture $fixture "/replace /D=$install"
  if ((Read-MenuValue "$subkey\Setup" 'Replaced') -ne 'yes') { throw 'Maintenance page was not exercised' }
  Confirm-Menu $true
  foreach ($k in $keys) { $hk.DeleteSubKeyTree($k) }
  Invoke-MenuFixture $fixture "/D=$install"
  Confirm-Menu $false
  Invoke-MenuFixture $fixture "/replace /D=$install"
  Confirm-Menu $false
  $remove = Join-Path $install 'remove-fixture.exe'
  Invoke-MenuFixture $remove "_?=$install"
  Invoke-MenuFixture $fixture "/D=$install"
  Confirm-Menu $true
  Invoke-MenuFixture $remove "_?=$install"
  Confirm-Menu $false
  # First Arbora installation over a FileMind development build. Read the
  # legacy preference without changing its installation or uninstall record.
  $legacy = Join-Path $dir '旧版 100% FileMind'
  Set-MenuValue "$subkey\LegacySetup" 'InstallLocation' ('"' + $legacy + '"')
  Invoke-MenuFixture $fixture "/D=$install"
  Confirm-Menu $false
  Invoke-MenuFixture $remove "_?=$install"
  for ($i=0; $i -lt 2; $i++) {
    $arg = @('%1','%V')[$i]
    $cmd = '"' + $legacy.Replace('%','%%') + '\filemind.exe" --open-folder "' + $arg + '"'
    Set-MenuValue $keys[$i] 'FileMindOwner' 'com.filemind.desktop.open-folder'
    Set-MenuValue $keys[$i] '' '用 FileMind 打开'
    Set-MenuValue "$($keys[$i])\command" '' $cmd
  }
  Invoke-MenuFixture $fixture "/D=$install"
  Confirm-Menu $true
  Invoke-MenuFixture $remove "_?=$install"
  Confirm-Menu $false
  if ((Read-MenuValue "$subkey\LegacySetup" 'InstallLocation') -ne ('"' + $legacy + '"')) {
    throw 'Legacy uninstall metadata was changed'
  }
  $hk.DeleteSubKeyTree("$subkey\LegacySetup")
  Invoke-MenuFixture $fixture "/D=$install"
  $other = '"C:\Other\filemind.exe" --open-folder "%1"'
  Set-MenuValue "$($keys[0])\command" '' $other
  Set-MenuValue $keys[1] 'Icon' 'C:\Other\custom.ico'
  Set-MenuValue $keys[1] 'OtherValue' 'keep'
  Invoke-MenuFixture $remove "_?=$install"
  if ((Read-MenuValue "$($keys[0])\command") -ne $other -or
      (Read-MenuValue $keys[1] 'Icon') -ne 'C:\Other\custom.ico' -or
      (Read-MenuValue $keys[1] 'OtherValue') -ne 'keep' -or
      (Read-MenuValue "$($keys[1])\command")) { throw 'Uninstall did not respect menu ownership' }
  $hk.DeleteSubKeyTree($keys[0])
  $hk.DeleteSubKeyTree($keys[1])
  Set-MenuValue $keys[1] '' 'unrelated'
  Invoke-MenuFixture $fixture "/D=$install"
  if ($hk.OpenSubKey($keys[0]) -or (Read-MenuValue $keys[1]) -ne 'unrelated') { throw 'Foreign menu was not protected' }
  Write-Output 'Menu tests passed: both icons, legacy repair, install, path changes, FileMind migration, enabled/disabled upgrades, uninstall, reinstall and ownership.'
} finally {
  if ($subkey -eq "Software\FileMindMenuTest-$id" -and $id -match '^[a-f0-9]{32}$') {
    $hk.DeleteSubKeyTree($subkey,$false)
  }
  $hk.Close()
  $actual = (Resolve-Path -LiteralPath $dir).Path
  if ((Split-Path -Parent $actual) -eq $base -and (Split-Path -Leaf $actual) -eq "FileMindMenuTest-$id") {
    Remove-Item -LiteralPath $actual -Recurse -Force
  }
}
