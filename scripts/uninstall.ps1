<#
.SYNOPSIS
  Removes FrameCut installed by install.ps1: the Explorer menu entries, the Start
  menu shortcut, the «Установленные приложения» entry and the program folder.
  Settings in %APPDATA%\FrameCut and the cache in %LOCALAPPDATA%\FrameCut are kept
  unless -RemoveSettings is given.
#>
param([switch]$RemoveSettings)
$ErrorActionPreference = 'Stop'

# The «Установленные приложения» key keeps the name from when the program was
# QuickCut (see install.ps1). The old name's menu items and shortcuts go too.
$AppId = 'QuickCut'
$OldName = 'QuickCut'

$dir = Join-Path $env:LOCALAPPDATA 'Programs\FrameCut'
$exe = Join-Path $dir 'framecut.exe'

$running = Get-Process framecut -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe }
if ($running) { throw 'FrameCut запущен. Закройте его и запустите удаление снова.' }

# The menu: by the program itself, so exactly its keys go, and empty parents with them.
if (Test-Path $exe) {
    $p = Start-Process $exe -ArgumentList '--unregister-shell' -Wait -PassThru
    if ($p.ExitCode -ne 0) { Write-Warning "Пункты контекстного меню убрать не удалось (код $($p.ExitCode))." }
} else {
    # Without the program: the same keys by hand.
    foreach ($name in 'FrameCut', $OldName) {
        foreach ($ext in 'mp4', 'mkv', 'mov', 'webm', 'avi') {
            Remove-Item "HKCU:\Software\Classes\SystemFileAssociations\.$ext\shell\$name" -Recurse -ErrorAction SilentlyContinue
        }
        Remove-Item "HKCU:\Software\Classes\$name.Menu" -Recurse -ErrorAction SilentlyContinue
    }
}

foreach ($folder in [Environment]::GetFolderPath('Programs'), [Environment]::GetFolderPath('Desktop')) {
    foreach ($name in 'FrameCut', $OldName) {
        $lnk = Join-Path $folder "$name.lnk"
        # Only shortcuts to the installed program; one the user pointed elsewhere stays.
        if ((Test-Path $lnk) -and ((New-Object -ComObject WScript.Shell).CreateShortcut($lnk).TargetPath -like "$env:LOCALAPPDATA\Programs\*")) {
            Remove-Item $lnk
        }
    }
}
Remove-Item "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$AppId" -Recurse -ErrorAction SilentlyContinue

# This script may be running from the folder: delete the rest after it exits.
foreach ($f in Get-ChildItem $dir -ErrorAction SilentlyContinue) {
    if ($f.FullName -ne $PSCommandPath) { Remove-Item $f.FullName -Recurse -Force }
}
if (Test-Path $dir) {
    Start-Process cmd.exe -WindowStyle Hidden -ArgumentList "/c timeout /t 2 /nobreak >nul & rmdir /s /q `"$dir`""
}

if ($RemoveSettings) {
    Remove-Item (Join-Path $env:APPDATA 'FrameCut') -Recurse -ErrorAction SilentlyContinue
    Remove-Item (Join-Path $env:LOCALAPPDATA 'FrameCut') -Recurse -ErrorAction SilentlyContinue
}
Write-Host 'FrameCut удалён.'
