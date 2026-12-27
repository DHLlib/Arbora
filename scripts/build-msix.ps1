# Produces an unsigned MSIX. This script never installs, signs or submits a package.
[CmdletBinding(DefaultParameterSetName='Local')]
param(
  [Parameter(ParameterSetName='Local')][switch]$Preview,
  [Parameter(Mandatory,ParameterSetName='Partner')][ValidateNotNullOrEmpty()][string]$IdentityName,
  [Parameter(Mandatory,ParameterSetName='Partner')][ValidateNotNullOrEmpty()][string]$Publisher,
  [Parameter(Mandatory,ParameterSetName='Partner')][ValidateNotNullOrEmpty()][string]$PublisherDisplayName,
  [Parameter(Mandatory,ParameterSetName='Partner')][ValidateNotNullOrEmpty()][string]$PackageVersion,
  [string]$MakeAppx
)
. (Join-Path $PSScriptRoot 'environment.ps1')
if (!$MakeAppx) {
  $tool = Get-Command makeappx.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($tool) { $MakeAppx = $tool.Source }
}
if (!$MakeAppx) { throw 'Supply -MakeAppx with the full path to the x64 Windows SDK MakeAppx.exe' }
$MakeAppx = (Resolve-Path -LiteralPath $MakeAppx).Path
$hostInfo = & rustc.exe -vV
if ($LASTEXITCODE -ne 0 -or !($hostInfo -match '^host: x86_64-pc-windows-') -or $env:CARGO_BUILD_TARGET) {
  throw 'Use the native Windows x64 Rust toolchain without a target override'
}

[xml]$manifest = Get-Content -LiteralPath (Join-Path $root 'src-tauri/msix/AppxManifest.xml') -Raw -Encoding UTF8
$identity = $manifest.Package.Identity
$channel = 'Preview'
if ($PSCmdlet.ParameterSetName -eq 'Partner') {
  if ($IdentityName -eq $identity.Name -or $Publisher -eq $identity.Publisher -or
      $PublisherDisplayName -eq $manifest.Package.Properties.PublisherDisplayName -or
      [string]::IsNullOrWhiteSpace($PublisherDisplayName)) { throw 'Provide real Partner Center identity values' }
  if ($PackageVersion -notmatch '^[1-9]\d{0,4}\.(0|[1-9]\d{0,4})\.(0|[1-9]\d{0,4})\.0$' -or
      ($PackageVersion.Split('.') | Where-Object { [int]$_ -gt 65535 })) {
    throw 'Use a four-part package version with a non-zero major, each part <= 65535 and a final 0'
  }
  $identity.SetAttribute('Name', $IdentityName)
  $identity.SetAttribute('Publisher', $Publisher)
  $identity.SetAttribute('Version', $PackageVersion)
  $manifest.Package.Properties.PublisherDisplayName = $PublisherDisplayName
  $channel = 'Partner'
}

$target = Join-Path $root 'src-tauri/target'
$env:CARGO_TARGET_DIR = $target
$release = Join-Path $root 'release'
$null = New-Item -ItemType Directory -Force -Path $release
$work = Join-Path $localTemp ('msix-' + [guid]::NewGuid().ToString('N'))
$stage = Join-Path $work 'package'
$assets = Join-Path $stage 'Assets'
$null = New-Item -ItemType Directory -Path $assets -Force
try {
  $tauri = Join-Path $root 'node_modules/.bin/tauri.cmd'
  & $tauri build --ci --no-bundle --features store-msix -- --locked
  if ($LASTEXITCODE) { throw 'Store build failed' }
  & $tauri icon (Join-Path $root 'src-tauri/icons/icon.png') -o $assets -p 44 -p 50 -p 150
  if ($LASTEXITCODE) { throw 'Store logo generation failed' }
  $manifest.Save((Join-Path $stage 'AppxManifest.xml'))
  Copy-Item -LiteralPath (Join-Path $target 'release/filemind.exe') -Destination (Join-Path $stage 'Arbora.exe')
  Copy-Item -LiteralPath (Join-Path $target 'release/WebView2Loader.dll') -Destination $stage
  $file = "Arbora-$channel-$($identity.Version)-x64-unsigned.msix"
  $archive = Join-Path $work $file
  & $MakeAppx pack /d $stage /p $archive
  if ($LASTEXITCODE) { throw 'MakeAppx pack or manifest validation failed' }

  # Check the packaged bytes and reject stray user data or build artifacts.
  $unpacked = Join-Path $work 'unpacked'
  & $MakeAppx unpack /p $archive /d $unpacked
  if ($LASTEXITCODE) { throw 'MakeAppx unpack failed' }
  $files = @('AppxManifest.xml','Arbora.exe','WebView2Loader.dll','Assets\44x44.png','Assets\50x50.png','Assets\150x150.png')
  foreach ($name in $files) {
    $source = Get-FileHash -LiteralPath (Join-Path $stage $name)
    $packed = Get-FileHash -LiteralPath (Join-Path $unpacked $name)
    if ($source.Hash -ne $packed.Hash) { throw "Package mismatch for $name" }
  }
  Get-ChildItem -LiteralPath $unpacked -Recurse -File -Force | ForEach-Object {
    $relative = $_.FullName.Substring($unpacked.Length + 1)
    if ($relative -notin ($files + @('AppxBlockMap.xml','[Content_Types].xml'))) {
      throw "Unexpected package entry $relative"
    }
  }
  $dest = Join-Path $release $file
  Copy-Item -LiteralPath $archive -Destination $dest -Force
  Get-FileHash -LiteralPath $dest | Select-Object Path,Hash
} finally {
  $actual = (Resolve-Path -LiteralPath $work).Path
  if ((Split-Path -Parent $actual) -eq (Resolve-Path -LiteralPath $localTemp).Path -and
      (Split-Path -Leaf $actual) -match '^msix-[0-9a-f]{32}$') {
    Remove-Item -LiteralPath $actual -Recurse -Force
  }
}
