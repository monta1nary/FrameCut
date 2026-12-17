<#
  Checks the FrameCut Explorer menu the way Explorer builds it (the shell's IContextMenu):
  registration, the items on mp4/mkv/mov/webm/avi, multi-select, launch-to-window time,
  a second launch while the window is open, «Сжать до 10 МБ» on three files, and removal.
  Opens FrameCut windows; run it on a test machine or when nothing else is open in FrameCut.
  Run it from a normal PowerShell window: a sandboxed shell may see its own copy of HKCU.

  powershell -ExecutionPolicy Bypass -File scripts\check-menu\check-menu.ps1 -Exe <framecut.exe> -Videos <folder>
  The folder needs at least 4 videos, one of them .webm (see scripts\make-test-videos.ps1).
#>
param(
    [string]$Exe = (Join-Path $PSScriptRoot '..\..\target\release\framecut.exe'),
    [string]$Videos
)
$ErrorActionPreference = 'Stop'
$t = $PSScriptRoot
$log = Join-Path $t 'result.txt'
function Out-Log([string]$s) { Add-Content -Path $log -Value $s -Encoding UTF8 }
Set-Content -Path $log -Value '' -Encoding UTF8
Add-Type -Path (Join-Path $t 'ShellMenu.cs')
Add-Type -Namespace W -Name U -MemberDefinition '[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);'
Add-Type -AssemblyName System.Windows.Forms
$exe = (Resolve-Path $Exe).Path
$d = (Resolve-Path $Videos).Path
$files = @(Get-ChildItem $d -File | Where-Object Name -notmatch '_(10|25)MB' | Sort-Object Name)
function Get-Menu($paths) { $m = [ShellMenu]::List([string[]]$paths); if ($null -eq $m) { 'нет FrameCut' } else { $m -join ' | ' } }
function Wait-Window($ms) { $sw = [Diagnostics.Stopwatch]::StartNew(); while ($sw.ElapsedMilliseconds -lt $ms) { $q = Get-Process framecut -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 -and [W.U]::IsWindowVisible($_.MainWindowHandle) }; if ($q) { return $q }; Start-Sleep -Milliseconds 5 } }
function Close-All { Get-Process framecut -ErrorAction SilentlyContinue | ForEach-Object { $null = $_.CloseMainWindow(); $_.WaitForExit(5000) | Out-Null } }

Out-Log ('папка: ' + $d)
Out-Log ('до регистрации: ' + (Get-Menu @($files[0].FullName)))
$p = Start-Process $exe -ArgumentList '--register-shell' -Wait -PassThru
Out-Log ('--register-shell: код ' + $p.ExitCode)
Out-Log ('ключ виден из reg.exe: ' + [bool](reg query 'HKCU\Software\Classes\FrameCut.Menu' 2>$null))
foreach ($f in $files) { Out-Log ('  ' + $f.Name + ' -> ' + (Get-Menu @($f.FullName))) }
Out-Log ('  выделено ' + $files.Count + ' -> ' + (Get-Menu $files.FullName))
Out-Log ('  result.txt -> ' + (Get-Menu @($log)))

Close-All
foreach ($k in 1..5) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    [ShellMenu]::Invoke([string[]]@($files[0].FullName), 'Быстро обрезать')
    $inv = $sw.ElapsedMilliseconds
    $w = Wait-Window 8000
    Out-Log ("  «Быстро обрезать», запуск $k : команда отдана за $inv мс, окно видно через $($sw.ElapsedMilliseconds) мс")
    Start-Sleep -Milliseconds 1500
    if ($k -lt 5) { Close-All; Start-Sleep -Milliseconds 300 }
}
$max = 0; $sw = [Diagnostics.Stopwatch]::StartNew()
[ShellMenu]::Invoke([string[]]($files[1..3].FullName), 'Быстро обрезать')
while ($sw.ElapsedMilliseconds -lt 3000) { $n = @(Get-Process framecut -ErrorAction SilentlyContinue).Count; if ($n -gt $max) { $max = $n }; Start-Sleep -Milliseconds 10 }
Out-Log ("  повторный запуск с 3 файлами при открытом окне: процессов максимум $max, осталось " + @(Get-Process framecut).Count)
Close-All

[System.Windows.Forms.Clipboard]::Clear()
Get-ChildItem $d -Filter '*_10MB*' | Remove-Item
$sw = [Diagnostics.Stopwatch]::StartNew()
[ShellMenu]::Invoke([string[]]($files[0..2].FullName), 'Сжать до 10 МБ')
while ($sw.ElapsedMilliseconds -lt 120000) { if (@(Get-ChildItem $d -Filter '*_10MB*').Count -ge 3 -and -not (Get-ChildItem $d -Filter '*.part*')) { break }; Start-Sleep -Milliseconds 200 }
Start-Sleep -Seconds 2
Out-Log ("  «Сжать до 10 МБ» для 3 файлов: готово за $($sw.ElapsedMilliseconds) мс: " + ((Get-ChildItem $d -Filter '*_10MB*' | ForEach-Object { $_.Name + ' ' + [math]::Round($_.Length / 1MB, 2) + ' МБ' }) -join ', '))
Out-Log ('  в буфере: ' + ([System.Windows.Forms.Clipboard]::GetFileDropList().Count) + ' файла')
Start-Sleep -Seconds 4
Out-Log ('  окно сжатия закрылось само: ' + (@(Get-Process framecut -ErrorAction SilentlyContinue).Count -eq 0))
Close-All

$p = Start-Process $exe -ArgumentList '--unregister-shell' -Wait -PassThru
Out-Log ('--unregister-shell: код ' + $p.ExitCode)
Out-Log ('после удаления: ' + (Get-Menu @($files[0].FullName)))
$left = reg query HKCU\Software\Classes /f FrameCut /s /k 2>$null | Select-String 'HKEY'
Out-Log ('ключей с FrameCut в HKCU\Software\Classes: ' + @($left).Count)
Out-Log 'ГОТОВО'