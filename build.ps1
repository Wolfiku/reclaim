# Builds Reclaim.exe and the installer into the dist folder.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
cargo build --release -q -p reclaim
if ($LASTEXITCODE) { exit 1 }
# The installer embeds the app binary, so build it afterwards.
cargo build --release -q -p setup
if ($LASTEXITCODE) { exit 1 }
New-Item -ItemType Directory -Force dist | Out-Null
Copy-Item target\release\reclaim.exe dist\Reclaim.exe
Copy-Item target\release\setup.exe dist\Reclaim-Setup.exe
Get-ChildItem dist