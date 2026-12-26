<#
.SYNOPSIS
  Builds a FrameCut release: the portable zip with the program, ffmpeg, the
  icon, licenses and a README, and checksums.txt; with -Installer also the
  Inno Setup installer. Nothing is published anywhere.

.DESCRIPTION
  1. Takes the version from Cargo.toml ([workspace.package] version).
  2. cargo build --release (the C runtime is linked statically, see .cargo\config.toml).
  3. Downloads the pinned ffmpeg once (target\release-cache): gyan.dev "full
     build" 6.0 (scripts\ffmpeg-pin.ps1), and checks the archive's size and
     SHA-256 and those of ffmpeg.exe and ffprobe.exe in it.
  4. Checks that framecut.exe, ffmpeg.exe and ffprobe.exe need no DLL beyond
     what Windows 10/11 has in System32 (no Visual C++ Redistributable).
  5. Collects licenses\: ffmpeg (ffmpeg-LICENSE-GPLv3.txt, ffmpeg-README.txt of
     the build, ffmpeg-SOURCE.txt: where its source is), every Rust crate
     compiled into framecut.exe and the Onest font built into it (SIL OFL 1.1,
     licenses\OFL.txt of the repository).
  6. Builds dist\FrameCut-<version>.zip (a FrameCut-<version> folder: FrameCut.exe,
     ffmpeg.exe, ffprobe.exe, framecut.ico, README.txt, LICENSE,
     THIRD_PARTY_LICENSES.txt, licenses\), dist\FrameCut-<version>.zip.sha256 and
     its line in dist\checksums.txt (SHA-256; lines of other files stay); with
     -Installer also dist\FrameCut-<version>-Setup.exe (Inno Setup, packaging\framecut.iss).
  7. For the self-update: dist\FrameCut-<version>-app.zip (the same folder
     without ffmpeg.exe, ffprobe.exe and ffmpeg's texts), its .sha256, and
     dist\release-manifest.json (the version, the SHA-256 of ffmpeg.exe and
     ffprobe.exe, the names of both zips): an update that finds the same
     ffmpeg in place downloads only the small zip.

  Needs Rust (cargo in PATH) and Visual Studio Build Tools with C++; for
  -Installer also Inno Setup 6.3+ or 7.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
  powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1 -Notes notes.md
  powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1 -Installer
  powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1 -Installer -Iscc 'D:\Tools\Inno Setup 7\ISCC.exe'
#>
param(
    # Also build the installer.
    [switch]$Installer,
    # ISCC.exe of Inno Setup; found by itself when Inno Setup is installed in the usual place.
    [string]$Iscc,
    # The release's notes: the build fails unless they are in the program, for
    # «Что нового» (it takes them from CHANGELOG.md).
    [string]$Notes
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

# The ffmpeg that ships with the program: one pinned build (scripts\ffmpeg-pin.ps1).
. (Join-Path $PSScriptRoot 'ffmpeg-pin.ps1')
. (Join-Path $PSScriptRoot 'tag-notes.ps1')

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

# --- The notes: a tag that has them, and a program that would not.
$notesFile = if ($Notes) { (Resolve-Path -LiteralPath $Notes).ProviderPath }
if (-not (Test-Path (Join-Path $root 'CHANGELOG.md'))) {
    $tagNotes = Get-TagNotes $root $version
    if ($notesFile -or ($tagNotes.Annotated -and $tagNotes.Text)) {
        throw "Нет CHANGELOG.md, а у выпуска $version есть заметки: «Что нового» в программе осталось бы пустым. Сделайте его из тега: scripts\release-notes.ps1 -Version $version -WriteChangelog"
    }
}
# Whether the program has $Text in it, whichever way its lines end.
function Test-ProgramHas([string]$Program, [string]$Text) {
    # A character for each byte, so that text is looked for as bytes.
    $latin = [Text.Encoding]::GetEncoding(28591)
    $bytes = $latin.GetString([IO.File]::ReadAllBytes($Program))
    $lf = $Text.Replace("`r`n", "`n").Trim()
    foreach ($t in $lf, $lf.Replace("`n", "`r`n")) {
        if ($t -and $bytes.IndexOf($latin.GetString([Text.Encoding]::UTF8.GetBytes($t)), [StringComparison]::Ordinal) -ge 0) { return $true }
    }
    return $false
}

# --- The program.
Write-Step 'cargo build --release'
Push-Location $root
$notesBefore = $env:FRAMECUT_RELEASE_NOTES
try {
    # crates\app\build.rs stops the build unless «Что нового» would show them.
    $env:FRAMECUT_RELEASE_NOTES = $notesFile
    & cargo build --release --locked -p framecut
    if ($LASTEXITCODE -ne 0) { throw "cargo build завершился с кодом $LASTEXITCODE." }
} finally {
    $env:FRAMECUT_RELEASE_NOTES = $notesBefore
    Pop-Location
}
$program = Join-Path $root 'target\release\framecut.exe'
if ($notesFile) {
    if (-not (Test-ProgramHas $program ([IO.File]::ReadAllText($notesFile, [Text.Encoding]::UTF8)))) {
        throw "Заметок выпуска $version ($notesFile) нет в собранной программе: «Что нового» осталось бы пустым."
    }
    Write-Host 'Заметки выпуска в программе есть'
}

# --- ffmpeg: the pinned archive, checked, and the two programs out of it, checked.
New-Item -ItemType Directory -Force $cache | Out-Null
$zip = Join-Path $cache "$FfmpegFolder.zip"
Write-Step "ffmpeg $FfmpegVersion (gyan.dev full build)"
Get-PinnedFfmpeg $zip
$ffmpegDir = Join-Path $cache "$FfmpegFolder-bin"
if (Test-Path $ffmpegDir) { Remove-Item $ffmpegDir -Recurse -Force }
Expand-PinnedFfmpeg $zip $ffmpegDir
# Not $ffmpeg: PowerShell names ignore case.
$ffmpegExe = Join-Path $ffmpegDir 'ffmpeg.exe'
$ffprobe = Join-Path $ffmpegDir 'ffprobe.exe'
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
$ffmpegLabel = "$FfmpegVersion (gyan.dev full build)"
$userReadme = [IO.File]::ReadAllText((Join-Path $root 'packaging\README.txt')).Replace('@VERSION@', $version).Replace('@FFMPEG@', $ffmpegLabel)
[IO.File]::WriteAllText((Join-Path $stage 'README.txt'), $userReadme, $utf8Bom)
$licenses = Join-Path $stage 'licenses'
$rustLic = Join-Path $licenses 'rust'
New-Item -ItemType Directory -Force $licenses, $rustLic | Out-Null
# The Onest font is built into framecut.exe (crates/app/src/theme.rs): its license goes along.
Copy-Item (Join-Path $root 'licenses\OFL.txt') (Join-Path $licenses 'OFL.txt')
# FrameCut's own code: MIT.
Copy-Item (Join-Path $root 'LICENSE') (Join-Path $licenses 'FrameCut-MIT.txt')
# ffmpeg's texts: the GPL v3 and the build's README (its libraries and versions).
$ffLicense = Join-Path $licenses 'ffmpeg-LICENSE-GPLv3.txt'
Copy-Item (Join-Path $ffmpegDir 'LICENSE') $ffLicense
Copy-Item (Join-Path $ffmpegDir 'README.txt') (Join-Path $licenses 'ffmpeg-README.txt')
$ffmpegSource = @"
ffmpeg.exe and ffprobe.exe / ffmpeg.exe и ffprobe.exe / ffmpeg.exe і ffprobe.exe
==================================================================================

FFmpeg $FfmpegVersion, static 64-bit Windows "full build" by Gyan Doshi
($FfmpegBuildsUrl), unmodified.
Статическая 64-битная полная сборка FFmpeg $FfmpegVersion с gyan.dev, без изменений.
Статична 64-бітна повна збірка FFmpeg $FfmpegVersion з gyan.dev, без змін.

License / лицензия / ліцензія: GNU General Public License v3 (ffmpeg-LICENSE-GPLv3.txt).
The build includes GPL libraries such as x264 and x265, so the whole program
ffmpeg.exe is distributed under GPL v3. FrameCut runs ffmpeg.exe and
ffprobe.exe as separate processes; it does not link them.
В сборку входят GPL-библиотеки (x264, x265 и другие), поэтому ffmpeg.exe целиком
распространяется по GPL v3. FrameCut запускает ffmpeg.exe и ffprobe.exe
отдельными процессами и не связывается с ними как с библиотекой.
До збірки входять GPL-бібліотеки (x264, x265 та інші), тому ffmpeg.exe повністю
поширюється за GPL v3. FrameCut запускає ffmpeg.exe і ffprobe.exe окремими
процесами і не пов'язується з ними як з бібліотекою.

Source code / исходный код / вихідний код:
  FFmpeg, exact commit of this build:  $FfmpegSourceUrl
  FFmpeg $FfmpegVersion release tarball:          https://ffmpeg.org/releases/ffmpeg-$FfmpegVersion.tar.xz
  The build and the versions of every library in it: ffmpeg-README.txt and
  $FfmpegBuildsUrl
  Сборка и версии всех библиотек в ней: ffmpeg-README.txt и страница выше.
  Збірка та версії всіх бібліотек у ній: ffmpeg-README.txt і сторінка вище.

Downloaded from / скачано с: $FfmpegUrl
SHA-256 of that archive / архива: $FfmpegZipSha256
SHA-256 of ffmpeg.exe: $FfmpegExeSha256
SHA-256 of ffprobe.exe: $FfprobeExeSha256

$ffmpegBanner
"@
[IO.File]::WriteAllText((Join-Path $licenses 'ffmpeg-SOURCE.txt'), $ffmpegSource, $utf8Bom)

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

ffmpeg-LICENSE-GPLv3.txt, ffmpeg-README.txt, ffmpeg-SOURCE.txt
         ffmpeg.exe and ffprobe.exe (FFmpeg $FfmpegVersion, gyan.dev full build): GPL v3,
         the build's README, where to get the source code.
         ffmpeg.exe и ffprobe.exe (FFmpeg $FfmpegVersion, полная сборка gyan.dev): GPL v3,
         README сборки, где взять исходный код.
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
        @{ Title = 'ffmpeg.exe, ffprobe.exe: GNU General Public License v3'; Text = [IO.File]::ReadAllText($ffLicense) },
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
$appZip = Join-Path $dist "$folder-app.zip"
$manifestPath = Join-Path $dist 'release-manifest.json'
$sums = Join-Path $dist 'checksums.txt'
foreach ($f in $setup, $portable, "$portable.sha256", $appZip, "$appZip.sha256", $manifestPath) { if (Test-Path $f) { Remove-Item $f } }

# Entry names with "/" as the zip format requires (ZipFile.CreateFromDirectory
# in Windows PowerShell writes "\", which other unzip programs mishandle).
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
function New-FolderZip([string]$Path, [scriptblock]$Keep) {
    $archive = [IO.Compression.ZipFile]::Open($Path, [IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($f in Get-ChildItem $stage -Recurse -File) {
            $rel = $f.FullName.Substring($stage.Length + 1).Replace('\', '/')
            if (-not (& $Keep $rel)) { continue }
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $f.FullName, "$folder/$rel", [IO.Compression.CompressionLevel]::Optimal)
        }
    } finally { $archive.Dispose() }
}
function Write-SumFile([string]$Path) {
    [IO.File]::WriteAllText("$Path.sha256", ('{0}  {1}' -f (Get-FileHash $Path -Algorithm SHA256).Hash.ToLowerInvariant(), (Split-Path $Path -Leaf)) + "`n", (New-Object Text.UTF8Encoding $false))
}

# --- Portable zip: the same files in a FrameCut-<version> folder.
Write-Step 'Портативный zip'
New-FolderZip $portable { param($rel) $true }

# --- The small zip for the self-update: everything but ffmpeg.
Write-Step 'Zip для обновления без ffmpeg'
$ffmpegFiles = 'ffmpeg.exe', 'ffprobe.exe', 'licenses/ffmpeg-LICENSE-GPLv3.txt', 'licenses/ffmpeg-README.txt', 'licenses/ffmpeg-SOURCE.txt'
New-FolderZip $appZip { param($rel) $rel -notin $ffmpegFiles }
Write-SumFile $appZip
$manifestJson = [ordered]@{
    version        = $version
    ffmpeg_sha256  = (Get-FileHash (Join-Path $stage 'ffmpeg.exe') -Algorithm SHA256).Hash.ToLowerInvariant()
    ffprobe_sha256 = (Get-FileHash (Join-Path $stage 'ffprobe.exe') -Algorithm SHA256).Hash.ToLowerInvariant()
    full_asset     = "$folder.zip"
    app_asset      = "$folder-app.zip"
} | ConvertTo-Json
[IO.File]::WriteAllText($manifestPath, $manifestJson + "`n", (New-Object Text.UTF8Encoding $false))

# --- Installer, if asked for.
$built = @($portable, $appZip)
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
Write-SumFile $portable
$zipSum = "$portable.sha256"

# GitHub takes at most 2 GiB per release file.
foreach ($f in $built + $manifestPath) {
    if ((Get-Item $f).Length -ge 2GB) { throw "$(Split-Path $f -Leaf) больше 2 ГБ: GitHub его не примет." }
}

Write-Step 'Готово'
Get-ChildItem ($built + $zipSum + "$appZip.sha256" + $manifestPath + $sums) | ForEach-Object { '{0,-36} {1,12:N0} байт ({2:N1} МБ)' -f $_.Name, $_.Length, ($_.Length / 1MB) }
'Содержимое: ' + ((Get-ChildItem $stage | ForEach-Object Name) -join ', ')