# Builds Keel and installs it for the current user, with a Start menu entry.
# Not yet run on Windows.
$ErrorActionPreference = "Stop"
$ReturnAdress = Get-Location
Set-Location (Join-Path $PSScriptRoot "..")
cargo build --release -p keel-app -p keel-dotnet
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
$folder = Join-Path $env:LOCALAPPDATA "Programs\Keel"
New-Item -ItemType Directory -Force $folder | Out-Null
Copy-Item (Join-Path $target "release\keel.exe") $folder -Force
Copy-Item (Join-Path $target "release\keel-dotnet.exe") $folder -Force
Copy-Item "assets\keel.ico" $folder -Force
$menu = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\Keel.lnk"
$shortcut = (New-Object -ComObject WScript.Shell).CreateShortcut($menu)
$shortcut.TargetPath = Join-Path $folder "keel.exe"
$shortcut.IconLocation = Join-Path $folder "keel.ico"
$shortcut.Save()
Write-Host "Installed to $folder"
Set-Location $ReturnAdress
