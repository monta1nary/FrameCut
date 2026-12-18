<#
.SYNOPSIS
  Builds a FrameCut release: the portable zip with the program, ffmpeg, the
  icon, licenses and a README, and checksums.txt; with -Installer also the
  Inno Setup installer. Nothing is published anywhere.

.DESCRIPTION
  1. Takes the version from Cargo.toml ([workspace.package] version).
  2. cargo build --release (the C runtime is linked statically, see .cargo\config.toml).
  3. Downloads ffmpeg once (target\release-cache) and checks its SHA-256:
     -Ffmpeg Gyan (default): the pinned gyan.dev build, against the hash below;
     -Ffmpeg BtbN: the newest stable release branch (ffmpeg-nX.Y-latest-win64-gpl)
     of github.com/BtbN/FFmpeg-Builds, against checksums.sha256 of the same release.
  4. Checks that framecut.exe, ffmpeg.exe and ffprobe.exe need no DLL beyond
     what Windows 10/11 has in System32 (no Visual C++ Redistributable).
  5. Collects licenses\: ffmpeg (GPL v3, build information, where its source is),
     every Rust crate compiled into framecut.exe and the Onest font built into it
     (SIL OFL 1.1, licenses\OFL.txt of the repository).
  6. Builds dist\FrameCut-<version>.zip (a FrameCut-<version> folder: FrameCut.exe,
     ffmpeg.exe, ffprobe.exe, framecut.ico, README.txt, LICENSE,
     THIRD_PARTY_LICENSES.txt, licenses\), dist\FrameCut-<version>.zip.sha256 and
     its line in dist\checksums.txt (SHA-256; lines of other files stay); with
     -Installer also dist\FrameCut-<version>-Setup.exe (Inno Setup, packaging\framecut.iss).

  Needs Rust (cargo in PATH) and Visual Studio Build Tools with C++; for
  -Installer also Inno Setup 6.3+ or 7.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
  powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1 -Installer
  powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1 -Installer -Iscc 'D:\Tools\Inno Setup 7\ISCC.exe'
  powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1 -Ffmpeg BtbN
#>
param(
    # Where ffmpeg comes from: Gyan (pinned gyan.dev build) or BtbN (GitHub Actions uses it).
    [ValidateSet('Gyan', 'BtbN')]
    [string]$Ffmpeg = 'Gyan',
    # Also build the installer.
    [switch]$Installer,
    # ISCC.exe of Inno Setup; found by itself when Inno Setup is installed in the usual place.
    [string]$Iscc
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

# The ffmpeg that ships with the program: gyan.dev «release essentials», static,
# 64-bit, GPL v3. Change all three together.
$FfmpegVersion = '9.1'
$FfmpegUrl = "https://www.gyan.dev/ffmpeg/builds/packages/ffmpeg-$FfmpegVersion-essentials_build.zip"
$FfmpegSha256 = 'b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd'
# What the program asks ffmpeg for (crates/core/src/export.rs, encoders.rs).
$NeededEncoders = 'libx264', 'libx265', 'h264_nvenc', 'hevc_nvenc', 'h264_qsv', 'hevc_qsv', 'h264_amf', 'hevc_amf', 'aac', 'pcm_s16le',
    'libvpx-vp9', 'libopus', 'gif'
# BtbN: the rolling "latest" release; its checksums.sha256 lists every file of it.
$BtbnRelease = 'https://github.com/BtbN/FFmpeg-Builds/releases/download/latest'

$root = Split-Path $PSScriptRoot -Parent
$cache = Join-Path $root 'target\release-cache'
$stageParent = Join-Path $root 'target\release-stage'
$dist = Join-Path $root 'dist'
$utf8Bom = New-Object Text.UTF8Encoding $true

function Write-Step([string]$text) { Write-Host "==> $text" -ForegroundColor Cyan }

# --- Inno Setup: looked for first, so a missing one stops the script before the long steps.
function Find-Iscc {
    $dirs = @()
    foreach ($base in $env:ProgramFiles, ${env:ProgramFiles(x86)}, (Join-Path $env:LOCALAPPDATA 'Programs')) {
        if ($base) { foreach ($v in '7', '6') { $dirs += Join-Path $base "Inno Setup $v" } }
    }
    foreach ($key in 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*',
                     'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*',
                     'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*') {
        Get-ItemProperty $key -ErrorAction SilentlyContinue |
            Where-Object { $_.PSObject.Properties['DisplayName'] -and $_.DisplayName -like 'Inno Setup*' -and $_.PSObject.Properties['InstallLocation'] } |
            ForEach-Object { $dirs += $_.InstallLocation }
    }
    foreach ($d in $dirs) {
        $exe = Join-Path $d 'ISCC.exe'
        if (Test-Path $exe) { return $exe }
    }
    $cmd = Get-Command iscc.exe -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    return $null
}
if ($Installer) {
    if (-not $Iscc) { $Iscc = Find-Iscc }
    if (-not $Iscc -or -not (Test-Path $Iscc)) {
        throw "Inno Setup не найден. Скачайте его с https://jrsoftware.org/isdl.php (или: winget install JRSoftware.InnoSetup), установите и запустите скрипт снова; можно указать путь: -Iscc 'C:\...\ISCC.exe'. Портативный zip собирается и без него: запустите скрипт без -Installer."
    }
}
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { throw 'cargo не найден в PATH: нужен Rust (https://rustup.rs).' }

# --- Version.
$manifest = [IO.File]::ReadAllText((Join-Path $root 'Cargo.toml'))
if ($manifest -notmatch '(?ms)^\[workspace\.package\][^\[]*?^version\s*=\s*"([^"]+)"') { throw 'В Cargo.toml нет [workspace.package] version.' }
$version = $Matches[1]
$numericVersion = ($version -split '[-+]')[0]
# The folder in the zip, and the staging copy of it.
$folder = "FrameCut-$version"
$stage = Join-Path $stageParent $folder
Write-Step "FrameCut $version"

# --- The program.
Write-Step 'cargo build --release'
Push-Location $root
try {
    & cargo build --release --locked -p framecut
    if ($LASTEXITCODE -ne 0) { throw "cargo build завершился с кодом $LASTEXITCODE." }
} finally { Pop-Location }
$program = Join-Path $root 'target\release\framecut.exe'

# --- ffmpeg.
New-Item -ItemType Directory -Force $cache | Out-Null
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
function Test-Sha256([string]$path, [string]$expected) {
    (Test-Path $path) -and ((Get-FileHash $path -Algorithm SHA256).Hash -eq $expected.ToUpperInvariant())
}
if ($Ffmpeg -eq 'BtbN') {
    # The newest release branch (nX.Y) of the static GPL build: a stable
    # version, not the development master.
    $sumsText = (Invoke-WebRequest -UseBasicParsing "$BtbnRelease/checksums.sha256").Content
    if ($sumsText -is [byte[]]) { $sumsText = [Text.Encoding]::UTF8.GetString($sumsText) }
    $best = $null
    foreach ($line in $sumsText -split "`n") {
        if ($line.Trim() -match '^([0-9a-fA-F]{64})\s+\*?(ffmpeg-n(\d+)\.(\d+)-latest-win64-gpl-\3\.\4\.zip)$') {
            $candidate = [pscustomobject]@{ Sha = $Matches[1]; Name = $Matches[2]; Major = [int]$Matches[3]; Minor = [int]$Matches[4] }
            if (-not $best -or $candidate.Major -gt $best.Major -or ($candidate.Major -eq $best.Major -and $candidate.Minor -gt $best.Minor)) { $best = $candidate }
        }
    }
    if (-not $best) { throw "В $BtbnRelease/checksums.sha256 нет архива ffmpeg-nX.Y-latest-win64-gpl-X.Y.zip." }
    $FfmpegVersion = "$($best.Major).$($best.Minor)"
    $FfmpegUrl = "$BtbnRelease/$($best.Name)"
    $FfmpegSha256 = $best.Sha.ToLowerInvariant()
    $zip = Join-Path $cache $best.Name
    $unpacked = Join-Path $cache ([IO.Path]::GetFileNameWithoutExtension($best.Name))
    Write-Step "ffmpeg $FfmpegVersion (BtbN/FFmpeg-Builds, win64 gpl)"
} else {
    $zip = Join-Path $cache "ffmpeg-$FfmpegVersion-essentials_build.zip"
    $unpacked = Join-Path $cache "ffmpeg-$FfmpegVersion-essentials"
    Write-Step "ffmpeg $FfmpegVersion (gyan.dev essentials)"
}
if (-not (Test-Sha256 $zip $FfmpegSha256)) {
    Write-Host "Скачиваю $FfmpegUrl"
    Invoke-WebRequest -UseBasicParsing $FfmpegUrl -OutFile "$zip.part"
    Move-Item -Force "$zip.part" $zip
    if (-not (Test-Sha256 $zip $FfmpegSha256)) {
        Remove-Item $zip
        throw "SHA-256 скачанного ffmpeg не совпадает с ожидаемым ($FfmpegSha256). Файл удалён."
    }
}
Write-Host "SHA-256 совпадает: $FfmpegSha256"
if (Test-Path $unpacked) { Remove-Item $unpacked -Recurse -Force }
Expand-Archive $zip $unpacked
$ffmpegDir = Get-ChildItem $unpacked -Directory | Select-Object -First 1 -ExpandProperty FullName
# Not $ffmpeg: PowerShell names ignore case, and that is the -Ffmpeg parameter.
$ffmpegExe = Join-Path $ffmpegDir 'bin\ffmpeg.exe'
$ffprobe = Join-Path $ffmpegDir 'bin\ffprobe.exe'
$encoders = & $ffmpegExe -hide_banner -encoders 2>$null | Out-String
$missing = $NeededEncoders | Where-Object { $encoders -notmatch "\s$_\s" }
if ($missing) { throw "В сборке ffmpeg нет энкодеров: $($missing -join ', ')." }
$ffmpegBanner = (& $ffmpegExe -hide_banner -version 2>$null | Out-String).Trim()

# --- DLLs: everything an exe imports must come with Windows.
function Get-PeImports([string]$Path) {
    $b = [IO.File]::ReadAllBytes($Path)
    $pe = [BitConverter]::ToInt32($b, 0x3C)
    if ([BitConverter]::ToUInt32($b, $pe) -ne 0x4550) { throw "$Path не PE-файл." }
    $coff = $pe + 4
    $sections = [BitConverter]::ToUInt16($b, $coff + 2)
    $optSize = [BitConverter]::ToUInt16($b, $coff + 16)
    $opt = $coff + 20
    $dirs = if ([BitConverter]::ToUInt16($b, $opt) -eq 0x20B) { $opt + 112 } else { $opt + 96 }
    $table = $opt + $optSize
    $toOffset = {
        param([uint32]$rva)
        for ($i = 0; $i -lt $sections; $i++) {
            $s = $table + 40 * $i
            $va = [BitConverter]::ToUInt32($b, $s + 12)
            $size = [Math]::Max([BitConverter]::ToUInt32($b, $s + 8), [BitConverter]::ToUInt32($b, $s + 16))
            if ($rva -ge $va -and $rva -lt $va + $size) { return $rva - $va + [BitConverter]::ToUInt32($b, $s + 20) }
        }
        throw "RVA $rva вне секций файла $Path."
    }
    $names = @()
    # Directory 1: imports (20-byte entries, name at +12); 13: delay-load imports (32 bytes, name at +4).
    foreach ($d in @(@{ Index = 1; Size = 20; Name = 12 }, @{ Index = 13; Size = 32; Name = 4 })) {
        $rva = [BitConverter]::ToUInt32($b, $dirs + 8 * $d.Index)
        if ($rva -eq 0) { continue }
        $o = & $toOffset $rva
        while ($true) {
            $nameRva = [BitConverter]::ToUInt32($b, $o + $d.Name)
            if ($nameRva -eq 0) { break }
            $n = & $toOffset $nameRva; $e = $n
            while ($b[$e] -ne 0) { $e++ }
            $names += [Text.Encoding]::ASCII.GetString($b, $n, $e - $n)
            $o += $d.Size
        }
    }
    $names | Sort-Object -Unique
}
Write-Step 'Проверка DLL'
$system32 = Join-Path $env:SystemRoot 'System32'
foreach ($exe in $program, $ffmpegExe, $ffprobe) {
    $imports = Get-PeImports $exe
    # api-ms-win-* are API sets of Windows itself (including the Universal CRT of Windows 10+).
    $foreign = $imports | Where-Object { $_ -notmatch '^(api|ext)-ms-win-' -and -not (Test-Path (Join-Path $system32 $_)) }
    $redist = $imports | Where-Object { $_ -match '^(vcruntime|msvcp|vccorlib|concrt|libgcc|libstdc|libwinpthread)' }
    if ($foreign -or $redist) { throw "$(Split-Path $exe -Leaf) требует DLL не из Windows: $((@($foreign) + @($redist) | Sort-Object -Unique) -join ', ')." }
    Write-Host ("{0}: {1} системных DLL, сторонних нет" -f (Split-Path $exe -Leaf), @($imports).Count)
}

# --- What goes into the package.
Write-Step 'Сборка комплекта'
if (Test-Path $stageParent) { Remove-Item $stageParent -Recurse -Force }
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item $program (Join-Path $stage 'FrameCut.exe')
Copy-Item $ffmpegExe, $ffprobe $stage
Copy-Item (Join-Path $root 'assets\icon2\framecut.ico') (Join-Path $stage 'framecut.ico')
$ffmpegLabel = if ($Ffmpeg -eq 'BtbN') { "$FfmpegVersion (BtbN/FFmpeg-Builds, win64 gpl)" } else { "$FfmpegVersion (gyan.dev essentials)" }
$userReadme = [IO.File]::ReadAllText((Join-Path $root 'packaging\README.txt')).Replace('@VERSION@', $version).Replace('@FFMPEG@', $ffmpegLabel)
[IO.File]::WriteAllText((Join-Path $stage 'README.txt'), $userReadme, $utf8Bom)
$licenses = Join-Path $stage 'licenses'
$ffLic = Join-Path $licenses 'ffmpeg'
$rustLic = Join-Path $licenses 'rust'
New-Item -ItemType Directory -Force $ffLic, $rustLic | Out-Null
# The Onest font is built into framecut.exe (crates/app/src/theme.rs): its license goes along.
Copy-Item (Join-Path $root 'licenses\OFL.txt') (Join-Path $licenses 'OFL.txt')
# FrameCut's own code: MIT.
Copy-Item (Join-Path $root 'LICENSE') (Join-Path $licenses 'FrameCut-MIT.txt')

if ($Ffmpeg -eq 'BtbN') {
    Copy-Item (Join-Path $ffmpegDir 'LICENSE.txt') (Join-Path $ffLic 'LICENSE.txt')
    $buildText = @"
FFmpeg $FfmpegVersion, static 64-bit Windows GPL build of the release branch
n$FfmpegVersion by BtbN/FFmpeg-Builds (https://github.com/BtbN/FFmpeg-Builds), unmodified.
Статическая 64-битная GPL-сборка ветки выпуска FFmpeg $FfmpegVersion из BtbN/FFmpeg-Builds, без изменений.
"@
    $sourceText = @"
  FFmpeg, the commit of this build:    see the version line at the end (…-g<commit>)
  FFmpeg $FfmpegVersion release branch:          https://github.com/FFmpeg/FFmpeg/tree/release/$FfmpegVersion
  FFmpeg source repository:            https://git.ffmpeg.org/ffmpeg.git
  The build scripts and the versions of every library in it:
  https://github.com/BtbN/FFmpeg-Builds
  Скрипты сборки и версии всех библиотек в ней: страница выше.
"@
} else {
    Copy-Item (Join-Path $ffmpegDir 'LICENSE') (Join-Path $ffLic 'LICENSE.txt')
    Copy-Item (Join-Path $ffmpegDir 'README.txt') (Join-Path $ffLic 'BUILD-README.txt')
    $readme = [IO.File]::ReadAllText((Join-Path $ffmpegDir 'README.txt'))
    $commitUrl = if ($readme -match 'Source Code:\s*(\S+)') { $Matches[1] } else { 'https://github.com/FFmpeg/FFmpeg' }
    $buildText = @"
FFmpeg $FfmpegVersion, static 64-bit Windows build "release essentials" by
Gyan Doshi (https://www.gyan.dev/ffmpeg/builds/), unmodified.
Статическая 64-битная сборка FFmpeg $FfmpegVersion «release essentials» с gyan.dev, без изменений.
"@
    $sourceText = @"
  FFmpeg, exact commit of this build:  $commitUrl
  FFmpeg $FfmpegVersion release tarball:          https://ffmpeg.org/releases/ffmpeg-$FfmpegVersion.tar.xz
  FFmpeg source repository:            https://git.ffmpeg.org/ffmpeg.git
  The build and the versions of every library in it: BUILD-README.txt and
  https://www.gyan.dev/ffmpeg/builds/
  Сборка и версии всех библиотек в ней: BUILD-README.txt и страница выше.
"@
}
$ffmpegSource = @"
ffmpeg.exe and ffprobe.exe / ffmpeg.exe и ffprobe.exe
=====================================================

$buildText

License / лицензия: GNU General Public License v3 (LICENSE.txt).
The build includes GPL libraries such as x264 and x265, so the whole program
ffmpeg.exe is distributed under GPL v3. FrameCut runs it as a separate program.
В сборку входят GPL-библиотеки (x264, x265 и другие), поэтому ffmpeg.exe целиком
распространяется по GPL v3. FrameCut запускает его отдельным процессом.

Source code / исходный код:
$sourceText

Downloaded from / скачано с: $FfmpegUrl
SHA-256 of that archive / архива: $FfmpegSha256

$ffmpegBanner
"@
[IO.File]::WriteAllText((Join-Path $ffLic 'SOURCE.txt'), $ffmpegSource, $utf8Bom)

# Rust crates compiled into framecut.exe (normal dependencies, Windows target).
Push-Location $root
try {
    $metaJson = & cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc 2>$null | Out-String
    if ($LASTEXITCODE -ne 0) { throw "cargo metadata завершился с кодом $LASTEXITCODE." }
} finally { Pop-Location }
$meta = $metaJson | ConvertFrom-Json
$nodes = @{}
foreach ($n in $meta.resolve.nodes) { $nodes[$n.id] = $n }
$appId = ($meta.packages | Where-Object { $_.name -eq 'framecut' }).id
$seen = @{}
$queue = New-Object System.Collections.Queue
$queue.Enqueue($appId)
while ($queue.Count) {
    $id = $queue.Dequeue()
    if ($seen.ContainsKey($id)) { continue }
    $seen[$id] = $true
    foreach ($d in $nodes[$id].deps) {
        if (@($d.dep_kinds | Where-Object { $null -eq $_.kind }).Count) { $queue.Enqueue($d.pkg) }
    }
}
$crates = $meta.packages | Where-Object { $seen.ContainsKey($_.id) -and $_.source } | Sort-Object name, version
$licensePattern = '^(?i)(licen[cs]e|copying|notice|ofl|ufl|.*-license)([-._].*)?(\.(txt|md))?$'
$sb = New-Object Text.StringBuilder
[void]$sb.AppendLine('Rust crates compiled into framecut.exe / Rust-библиотеки, вошедшие в framecut.exe')
[void]$sb.AppendLine("FrameCut $version, $(@($crates).Count) crates. Where a crate offers a choice of licenses, any of them applies.")
[void]$sb.AppendLine('Crates that ship no license text are marked; the standard texts are in texts\.')
[void]$sb.AppendLine()
$standard = @{}
foreach ($c in $crates) {
    $dir = Split-Path $c.manifest_path
    $files = @(Get-ChildItem $dir -File | Where-Object { $_.Name -match $licensePattern })
    if ($c.license_file) { $files += Get-Item (Join-Path $dir $c.license_file) }
    if (-not $files.Count) { $files = @(Get-ChildItem $dir -File -Recurse | Where-Object { $_.Name -match $licensePattern }) }
    $files = $files | Sort-Object FullName -Unique
    [void]$sb.AppendLine(('=' * 78))
    [void]$sb.AppendLine("$($c.name) $($c.version)")
    [void]$sb.AppendLine("License: $($c.license)")
    if ($c.repository) { [void]$sb.AppendLine("Source: $($c.repository)") }
    if (-not $files) { [void]$sb.AppendLine('(the crate ships no license text: see texts\)') }
    foreach ($f in $files) {
        [void]$sb.AppendLine(('-' * 78))
        [void]$sb.AppendLine($f.FullName.Substring($dir.Length + 1))
        [void]$sb.AppendLine()
        [void]$sb.AppendLine([IO.File]::ReadAllText($f.FullName).TrimEnd())
        if ($f.Name -match '^(?i)licen[cs]e-apache' -and -not $standard['Apache-2.0']) { $standard['Apache-2.0'] = $f.FullName }
        if ($c.license -eq 'BSL-1.0' -and -not $standard['BSL-1.0']) { $standard['BSL-1.0'] = $f.FullName }
    }
    [void]$sb.AppendLine()
}
[IO.File]::WriteAllText((Join-Path $rustLic 'THIRD-PARTY.txt'), $sb.ToString(), $utf8Bom)
$texts = Join-Path $rustLic 'texts'
New-Item -ItemType Directory -Force $texts | Out-Null
foreach ($id in $standard.Keys) { Copy-Item $standard[$id] (Join-Path $texts "$id.txt") }

[IO.File]::WriteAllText((Join-Path $licenses 'README.txt'), @"
FrameCut ${version}: third-party licenses / лицензии сторонних компонентов

ffmpeg\  ffmpeg.exe and ffprobe.exe: GPL v3, where to get their source code (SOURCE.txt).
         ffmpeg.exe и ffprobe.exe: GPL v3, где взять исходный код (SOURCE.txt).
rust\    Rust crates compiled into framecut.exe and their license texts (THIRD-PARTY.txt).
         Rust-библиотеки, вошедшие в framecut.exe, и тексты их лицензий (THIRD-PARTY.txt).
OFL.txt  The Onest font (Regular, SemiBold, Light) built into FrameCut.exe: SIL Open Font License 1.1.
         Шрифт Onest (Regular, SemiBold, Light), встроенный в FrameCut.exe: SIL Open Font License 1.1.
FrameCut-MIT.txt  FrameCut's own code: MIT License.
         Собственный код FrameCut: лицензия MIT.

Icons: FrameCut draws its icons itself and has its own program icon; no third-party icons are used.
Иконки: FrameCut рисует их сам, иконка программы своя; сторонних иконок нет.
"@, $utf8Bom)

# At the top of the folder too: FrameCut's license and every third-party one
# in a single file (ffmpeg's and the crates'; the same texts as in licenses\).
Copy-Item (Join-Path $root 'LICENSE') (Join-Path $stage 'LICENSE')
$third = New-Object Text.StringBuilder
[void]$third.AppendLine("FrameCut ${version}: third-party licenses / лицензии сторонних компонентов")
[void]$third.AppendLine()
foreach ($part in @(
        @{ Title = 'ffmpeg.exe, ffprobe.exe'; Text = $ffmpegSource },
        @{ Title = 'ffmpeg.exe, ffprobe.exe: GNU General Public License v3'; Text = [IO.File]::ReadAllText((Join-Path $ffLic 'LICENSE.txt')) },
        @{ Title = 'Onest font / шрифт Onest: SIL Open Font License 1.1'; Text = [IO.File]::ReadAllText((Join-Path $licenses 'OFL.txt')) },
        @{ Title = 'Rust crates / Rust-библиотеки'; Text = $sb.ToString() })) {
    [void]$third.AppendLine(('#' * 78))
    [void]$third.AppendLine($part.Title)
    [void]$third.AppendLine(('#' * 78))
    [void]$third.AppendLine()
    [void]$third.AppendLine($part.Text.TrimEnd())
    [void]$third.AppendLine()
}
foreach ($id in ($standard.Keys | Sort-Object)) {
    [void]$third.AppendLine(('#' * 78))
    [void]$third.AppendLine("$id (standard text / стандартный текст)")
    [void]$third.AppendLine(('#' * 78))
    [void]$third.AppendLine()
    [void]$third.AppendLine([IO.File]::ReadAllText($standard[$id]).TrimEnd())
    [void]$third.AppendLine()
}
[IO.File]::WriteAllText((Join-Path $stage 'THIRD_PARTY_LICENSES.txt'), $third.ToString(), $utf8Bom)

# Nothing but the programs, the icon and texts: no sources, test videos or debug files.
$unexpected = Get-ChildItem $stage -Recurse -File | Where-Object { $_.Extension -notin '.exe', '.txt', '.ico' -and $_.Name -ne 'LICENSE' }
if ($unexpected) { throw "В комплект попали лишние файлы: $($unexpected.FullName -join ', ')." }

New-Item -ItemType Directory -Force $dist | Out-Null
$setup = Join-Path $dist "FrameCut-$version-Setup.exe"
$portable = Join-Path $dist "$folder.zip"
$sums = Join-Path $dist 'checksums.txt'
foreach ($f in $setup, $portable, "$portable.sha256") { if (Test-Path $f) { Remove-Item $f } }

# --- Portable zip: the same files in a FrameCut-<version> folder.
Write-Step 'Портативный zip'
# Entry names with "/" as the zip format requires (ZipFile.CreateFromDirectory
# in Windows PowerShell writes "\", which other unzip programs mishandle).
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$archive = [IO.Compression.ZipFile]::Open($portable, [IO.Compression.ZipArchiveMode]::Create)
try {
    foreach ($f in Get-ChildItem $stage -Recurse -File) {
        $name = "$folder/" + $f.FullName.Substring($stage.Length + 1).Replace('\', '/')
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $f.FullName, $name, [IO.Compression.CompressionLevel]::Optimal)
    }
} finally { $archive.Dispose() }

# --- Installer, if asked for.
$built = @($portable)
if ($Installer) {
    Write-Step "Установщик (Inno Setup: $Iscc)"
    & $Iscc /Q "/DAppVersion=$version" "/DAppNumericVersion=$numericVersion" "/DStageDir=$stage" "/DOutputDir=$dist" (Join-Path $root 'packaging\framecut.iss')
    if ($LASTEXITCODE -ne 0) { throw "Inno Setup завершился с кодом $LASTEXITCODE." }
    $built += $setup
}

# --- Checksums, in the format of sha256sum (checked with sha256sum -c or Get-FileHash).
# Lines of earlier releases stay; the files built now get fresh ones.
$names = $built | ForEach-Object { Split-Path $_ -Leaf }
$kept = if (Test-Path $sums) { Get-Content $sums | Where-Object { $_ -and ($_ -split '\s+', 2)[1].TrimStart('*') -notin $names } } else { @() }
$lines = @($kept) + @(foreach ($f in $built) { '{0}  {1}' -f (Get-FileHash $f -Algorithm SHA256).Hash.ToLowerInvariant(), (Split-Path $f -Leaf) })
[IO.File]::WriteAllText($sums, (($lines -join "`n") + "`n"), (New-Object Text.UTF8Encoding $false))
# The zip's own checksum file, published beside it.
$zipSum = "$portable.sha256"
[IO.File]::WriteAllText($zipSum, ('{0}  {1}' -f (Get-FileHash $portable -Algorithm SHA256).Hash.ToLowerInvariant(), (Split-Path $portable -Leaf)) + "`n", (New-Object Text.UTF8Encoding $false))

Write-Step 'Готово'
Get-ChildItem ($built + $zipSum + $sums) | ForEach-Object { '{0,-36} {1,12:N0} байт ({2:N1} МБ)' -f $_.Name, $_.Length, ($_.Length / 1MB) }
'Содержимое: ' + ((Get-ChildItem $stage | ForEach-Object Name) -join ', ')