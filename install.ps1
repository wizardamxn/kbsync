# Installs kbsync to %LOCALAPPDATA%\Programs\kbsync and starts it in the tray.
# Re-run after rebuilding (quit kbsync from its tray menu first so the exe isn't locked).
$src = Join-Path $env:LOCALAPPDATA 'Temp\kbsync-target\release'
$dst = Join-Path $env:LOCALAPPDATA 'Programs\kbsync'
if (Get-Process kbsync -ErrorAction SilentlyContinue) { Write-Host 'kbsync is running - right-click its tray icon, choose Quit, then run this again.'; exit 1 }
New-Item -ItemType Directory -Force $dst | Out-Null
Copy-Item (Join-Path $src 'kbsync.exe') $dst -Force
$bk = Join-Path $src 'profile-backup.bin'
if ((Test-Path $bk) -and -not (Test-Path (Join-Path $dst 'profile-backup.bin'))) { Copy-Item $bk $dst }
Write-Host "Installed to $dst"
explorer.exe (Join-Path $dst 'kbsync.exe')
Write-Host 'Started - look for the keyboard icon in the tray (it may be under the ^ overflow arrow).'
