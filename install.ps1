# Installs kbsync to %LOCALAPPDATA%\Programs\kbsync and starts it in the tray.
# Run after `cargo build --release`. Re-run after every rebuild (quit kbsync from its tray menu
# first so the exe isn't locked). Honours CARGO_TARGET_DIR if you build elsewhere.
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $PSScriptRoot 'target' }
$src = Join-Path $target 'release'
$dst = Join-Path $env:LOCALAPPDATA 'Programs\kbsync'
if (-not (Test-Path (Join-Path $src 'kbsync.exe'))) { Write-Host "No build found in $src - run 'cargo build --release' first."; exit 1 }
if (Get-Process kbsync -ErrorAction SilentlyContinue) { Write-Host 'kbsync is running - right-click its tray icon, choose Quit, then run this again.'; exit 1 }
New-Item -ItemType Directory -Force $dst | Out-Null
Copy-Item (Join-Path $src 'kbsync.exe') $dst -Force
Write-Host "Installed to $dst"
explorer.exe (Join-Path $dst 'kbsync.exe')
Write-Host 'Started - look for the keyboard icon in the tray (it may be under the ^ overflow arrow).'
