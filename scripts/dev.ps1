. (Join-Path $PSScriptRoot 'environment.ps1')
$env:FILEMIND_DATA_DIR = Join-Path $root '.tools/app-data'
& npm.cmd run tauri dev
exit $LASTEXITCODE
