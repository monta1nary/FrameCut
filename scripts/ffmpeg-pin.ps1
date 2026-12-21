# The ffmpeg that ships with FrameCut: gyan.dev "full build" 6.0, static,
# 64-bit, GPL v3. Read by scripts\fetch-ffmpeg.ps1 and scripts\build-release.ps1;
# the program has the same values in crates\core\src\ffmpeg_pin.rs (a test
# checks that they agree). Change them together.
#
# Checked: the build holds NVENC (minimum driver 522.25, NVENC API 12.0),
# libsvtav1, librav1e, libaom, libx264, libx265, QSV and AMF.
$FfmpegVersion = '6.0'
$FfmpegUrl = 'https://github.com/GyanD/codexffmpeg/releases/download/6.0/ffmpeg-6.0-full_build.zip'
$FfmpegSize = '157599465'
$FfmpegZipSha256 = 'f5df7a970919aa0df2a4f6df4ef0bbe85e6b7c41d343556e7210837a63b3133c'
$FfmpegExeSha256 = 'b9fb1e0934e04b91b6924de97edd2e1b80fc5dfa0a7f08c32b9c5cca3a12717b'
$FfprobeExeSha256 = '715cfcbe8b1d2da94074a56cb772ac63a572b85ad87ddb73b2292f96d05c1fe9'
$FfmpegSourceUrl = 'https://github.com/FFmpeg/FFmpeg/commit/ea3d24bbe3'
$FfmpegBuildsUrl = 'https://www.gyan.dev/ffmpeg/builds/'
# The folder at the top of the archive.
$FfmpegFolder = 'ffmpeg-6.0-full_build'
# What the program asks ffmpeg for (crates/core/src/export.rs, encoders.rs, formats.rs).
$NeededEncoders = 'libx264', 'libx265', 'libsvtav1', 'libaom-av1', 'h264_nvenc', 'hevc_nvenc', 'av1_nvenc',
    'h264_qsv', 'hevc_qsv', 'h264_amf', 'hevc_amf', 'aac', 'pcm_s16le', 'libvpx-vp9', 'libopus', 'gif', 'mjpeg'

function Test-Sha256([string]$Path, [string]$Expected) {
    (Test-Path $Path) -and ((Get-FileHash $Path -Algorithm SHA256).Hash -eq $Expected.ToUpperInvariant())
}

# Downloads the pinned archive into $Zip (unless it is there already and
# right) and checks its size and SHA-256. A wrong file is deleted.
function Get-PinnedFfmpeg([string]$Zip) {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    if (-not (Test-Sha256 $Zip $FfmpegZipSha256)) {
        Write-Host "Скачиваю $FfmpegUrl"
        $ProgressPreference = 'SilentlyContinue'
        Invoke-WebRequest -UseBasicParsing $FfmpegUrl -OutFile "$Zip.part"
        Move-Item -Force "$Zip.part" $Zip
    }
    $size = (Get-Item $Zip).Length
    if ($size -ne [int64]$FfmpegSize) {
        Remove-Item $Zip
        throw "Размер архива ffmpeg $size байт, ожидался $FfmpegSize. Файл удалён."
    }
    if (-not (Test-Sha256 $Zip $FfmpegZipSha256)) {
        Remove-Item $Zip
        throw "SHA-256 архива ffmpeg не совпадает с ожидаемым ($FfmpegZipSha256). Файл удалён."
    }
    Write-Host "Архив ffmpeg $FfmpegVersion проверен: $size байт, SHA-256 $FfmpegZipSha256"
}

# Takes bin\ffmpeg.exe, bin\ffprobe.exe, LICENSE and README.txt out of the
# archive into $Out and checks the SHA-256 of both programs.
function Expand-PinnedFfmpeg([string]$Zip, [string]$Out) {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    New-Item -ItemType Directory -Force $Out | Out-Null
    $wanted = @{
        "$FfmpegFolder/bin/ffmpeg.exe"  = 'ffmpeg.exe'
        "$FfmpegFolder/bin/ffprobe.exe" = 'ffprobe.exe'
        "$FfmpegFolder/LICENSE"         = 'LICENSE'
        "$FfmpegFolder/README.txt"      = 'README.txt'
    }
    $archive = [IO.Compression.ZipFile]::OpenRead($Zip)
    try {
        foreach ($name in $wanted.Keys) {
            $entry = $archive.Entries | Where-Object { $_.FullName.Replace('\', '/') -eq $name } | Select-Object -First 1
            if (-not $entry) { throw "В архиве нет $name." }
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $Out $wanted[$name]), $true)
        }
    } finally { $archive.Dispose() }
    foreach ($check in @(@{ File = 'ffmpeg.exe'; Sha = $FfmpegExeSha256 }, @{ File = 'ffprobe.exe'; Sha = $FfprobeExeSha256 })) {
        $path = Join-Path $Out $check.File
        if (-not (Test-Sha256 $path $check.Sha)) {
            Remove-Item $path
            throw "SHA-256 $($check.File) не совпадает с ожидаемым ($($check.Sha)). Файл удалён."
        }
    }
    Write-Host "ffmpeg.exe и ffprobe.exe проверены, лежат в $Out"
}
