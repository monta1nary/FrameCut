<#
.SYNOPSIS
  Builds assets\icon2\framecut.ico (16, 24, 32, 48, 64, 128 and 256 px) from the
  program's icon: assets\icon2\framecut-bw-dark.svg and framecut-bw-dark.png.

.DESCRIPTION
  Nothing is drawn or changed here: the 256 px image is framecut-bw-dark.png
  byte for byte, and the smaller sizes are framecut-bw-dark.svg rendered at that
  size by Microsoft Edge (or Chrome) in headless mode. The .ico holds each size
  as a PNG image, which Windows reads since Vista.
  Run it again after replacing the icon files; the build embeds the .ico into
  framecut.exe.
#>
$ErrorActionPreference = 'Stop'
$assets = (Resolve-Path (Join-Path $PSScriptRoot '..\assets\icon2')).Path
$svgPath = Join-Path $assets 'framecut-bw-dark.svg'
$pngPath = Join-Path $assets 'framecut-bw-dark.png'
$browser = @(
    "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe",
    "$env:ProgramFiles\Microsoft\Edge\Application\msedge.exe",
    "$env:ProgramFiles\Google\Chrome\Application\chrome.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $browser) { throw 'Нужен Microsoft Edge или Google Chrome.' }

$work = Join-Path ([IO.Path]::GetTempPath()) ("framecut-icon-" + [Guid]::NewGuid())
New-Item -ItemType Directory $work | Out-Null
try {
    $sizes = 16, 24, 32, 48, 64, 128, 256
    $images = @()
    foreach ($size in $sizes) {
        if ($size -eq 256) {
            $images += , [IO.File]::ReadAllBytes($pngPath)
            continue
        }
        $uri = ([Uri]$svgPath).AbsoluteUri
        $html = Join-Path $work "icon-$size.html"
        Set-Content $html -Encoding UTF8 -Value ("<!DOCTYPE html><html><body style=`"margin:0;background:transparent`">" +
            "<img src=`"$uri`" width=`"$size`" height=`"$size`" style=`"display:block`"></body></html>")
        $png = Join-Path $work "icon-$size.png"
        # Headless Edge sometimes stays open after the screenshot, or once in a
        # while draws nothing: wait for the file, close the browser by its own
        # profile folder, and try again if needed.
        for ($attempt = 1; $attempt -le 4 -and -not (Test-Path $png); $attempt++) {
            $profileDir = Join-Path $work "profile-$size-$attempt"
            $arguments = @('--headless=new', '--disable-gpu', '--hide-scrollbars', '--force-device-scale-factor=1',
                "--user-data-dir=`"$profileDir`"", '--default-background-color=00000000',
                "--window-size=$size,$size", "--screenshot=`"$png`"", "`"$html`"")
            $null = Start-Process $browser -ArgumentList $arguments -WindowStyle Hidden -PassThru
            $deadline = (Get-Date).AddSeconds(20)
            $lastLength = -1
            while ((Get-Date) -lt $deadline) {
                if (Test-Path $png) {
                    $length = (Get-Item $png).Length
                    if ($length -gt 0 -and $length -eq $lastLength) { break }
                    $lastLength = $length
                }
                Start-Sleep -Milliseconds 300
            }
            Get-CimInstance Win32_Process -Filter "Name='$(Split-Path $browser -Leaf)'" |
                Where-Object { $_.CommandLine -and $_.CommandLine.Contains($profileDir) } |
                ForEach-Object { Stop-Process -Id $_.ProcessId -ErrorAction SilentlyContinue }
        }
        if (-not (Test-Path $png)) { throw "Браузер не нарисовал $size px." }
        $images += , [IO.File]::ReadAllBytes($png)
    }

    # ICO: a 6-byte header, a 16-byte entry per image, then the PNG data.
    $out = New-Object IO.MemoryStream
    $w = New-Object IO.BinaryWriter $out
    $w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$sizes.Count)
    $offset = 6 + 16 * $sizes.Count
    for ($k = 0; $k -lt $sizes.Count; $k++) {
        $s = $sizes[$k]; $len = $images[$k].Length
        $w.Write([byte]($s % 256)); $w.Write([byte]($s % 256))   # 0 means 256
        $w.Write([byte]0); $w.Write([byte]0)                     # no palette
        $w.Write([uint16]1); $w.Write([uint16]32)                # planes, bits per pixel
        $w.Write([uint32]$len); $w.Write([uint32]$offset)
        $offset += $len
    }
    foreach ($img in $images) { $w.Write($img) }
    $w.Flush()
    [IO.File]::WriteAllBytes((Join-Path $assets 'framecut.ico'), $out.ToArray())
    Write-Host "Готово: $(Join-Path $assets 'framecut.ico') ($($sizes -join ', ') px)"
} finally {
    Start-Sleep -Milliseconds 500
    Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
}
