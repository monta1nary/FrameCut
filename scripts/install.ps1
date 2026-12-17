<#
.SYNOPSIS
  Installs FrameCut for the current user. Administrator rights are not needed.

.DESCRIPTION
  - copies framecut.exe (and ffmpeg.exe / ffprobe.exe, if they are next to it) to
    %LOCALAPPDATA%\Programs\FrameCut;
  - adds the «FrameCut» submenu, with the program's icon, to the Explorer context
    menu of mp4, mkv, mov, webm and avi files (HKCU\Software\Classes, current user only);
  - creates a Start menu shortcut;
  - adds an entry to «Установленные приложения», so the program can be removed there.
  Running it again updates the installation: the old menu entries are replaced, nothing is left behind.

  The program used to be called QuickCut. Installing over it replaces it: its
  menu items, its folder %LOCALAPPDATA%\Programs\QuickCut and its shortcuts go,
  and the same «Установленные приложения» entry is reused (its key keeps the old
  name, the application id). Settings are taken over by the program itself on
  its first start.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File scripts\install.ps1
  powershell -ExecutionPolicy Bypass -File scripts\install.ps1 -Source target\release\framecut.exe
#>
param(
    # The program to install. By default: next to this script, then target\release.
    [string]$Source
)
$ErrorActionPreference = 'Stop'

# The «Установленные приложения» key. It stays as it was when the program was
# QuickCut, so installing over that version updates it instead of adding a second entry.
$AppId = 'QuickCut'
# What the previous name left behind; only ever removed.
$OldName = 'QuickCut'

if (-not $Source) {
    $candidates = @(
        (Join-Path $PSScriptRoot 'framecut.exe'),
        (Join-Path $PSScriptRoot '..\target\release\framecut.exe')
    )
    $Source = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $Source) { throw 'framecut.exe не найден: укажите путь через -Source.' }
}
$Source = (Resolve-Path $Source).Path
$from = Split-Path $Source
$programs = Join-Path $env:LOCALAPPDATA 'Programs'
$dir = Join-Path $programs 'FrameCut'
$exe = Join-Path $dir 'framecut.exe'
$oldDir = Join-Path $programs $OldName
$startMenu = [Environment]::GetFolderPath('Programs')
$desktop = [Environment]::GetFolderPath('Desktop')

# A running copy holds its file open.
$running = Get-Process framecut, $OldName.ToLower() -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -and ($_.Path.StartsWith($dir + '\') -or $_.Path.StartsWith($oldDir + '\')) }
if ($running) { throw 'Программа запущена из папки установки. Закройте её и запустите установку снова.' }

New-Item -ItemType Directory -Force $dir | Out-Null
Copy-Item $Source $exe -Force
foreach ($tool in 'ffmpeg.exe', 'ffprobe.exe') {
    $t = Join-Path $from $tool
    if (Test-Path $t) { Copy-Item $t (Join-Path $dir $tool) -Force }
}
Copy-Item (Join-Path $PSScriptRoot 'uninstall.ps1') (Join-Path $dir 'uninstall.ps1') -Force

# The menu. The program writes it itself, so the keys are the same as from its
# settings; it also deletes the items of the old name, so the menu has one entry.
$p = Start-Process $exe -ArgumentList '--register-shell' -Wait -PassThru
if ($p.ExitCode -ne 0) { throw "Не удалось добавить пункты в контекстное меню (код $($p.ExitCode))." }

# Shortcuts: the old ones go, a desktop shortcut is made only where there was one.
$shell = New-Object -ComObject WScript.Shell
function New-Shortcut([string]$path) {
    $s = $shell.CreateShortcut($path)
    $s.TargetPath = $exe
    $s.WorkingDirectory = $dir
    $s.IconLocation = "$exe,0"
    $s.Description = 'Быстрая нарезка видео'
    $s.Save()
}
$hadDesktop = Test-Path (Join-Path $desktop 'FrameCut.lnk')
foreach ($folder in $startMenu, $desktop) {
    $old = Join-Path $folder "$OldName.lnk"
    if (Test-Path $old) {
        if ($folder -eq $desktop) { $hadDesktop = $true }
        Remove-Item $old
    }
}
New-Shortcut (Join-Path $startMenu 'FrameCut.lnk')
if ($hadDesktop) { New-Shortcut (Join-Path $desktop 'FrameCut.lnk') }

# The old installation's folder.
if (Test-Path $oldDir) { Remove-Item $oldDir -Recurse -Force }

# «Установленные приложения».
$key = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$AppId"
New-Item -Force $key | Out-Null
$uninstall = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$(Join-Path $dir 'uninstall.ps1')`""
$values = @{
    DisplayName     = 'FrameCut'
    DisplayIcon     = "$exe,0"
    Publisher       = 'FrameCut'
    InstallLocation = $dir
    UninstallString = $uninstall
    QuietUninstallString = $uninstall
}
foreach ($name in $values.Keys) { Set-ItemProperty $key $name $values[$name] }
Set-ItemProperty $key NoModify 1 -Type DWord
Set-ItemProperty $key NoRepair 1 -Type DWord
Set-ItemProperty $key EstimatedSize ([int]((Get-ChildItem $dir | Measure-Object Length -Sum).Sum / 1KB)) -Type DWord

# Explorer keeps icons in a cache: ask it to refresh the program's icon now.
# (The menu itself is refreshed by the program, with SHChangeNotify.)
$ie4uinit = Join-Path $env:SystemRoot 'System32\ie4uinit.exe'
if (Test-Path $ie4uinit) { Start-Process $ie4uinit -ArgumentList '-show' -Wait -WindowStyle Hidden }

Write-Host "FrameCut установлен в $dir"
Write-Host 'Пункты «FrameCut» добавлены в контекстное меню видеофайлов. В Windows 11 они в «Показать дополнительные параметры» (Shift+F10).'
