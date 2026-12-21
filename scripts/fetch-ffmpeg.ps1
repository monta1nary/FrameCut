<#
.SYNOPSIS
  For development: puts the pinned ffmpeg 6.0 (gyan.dev full build) into
  third_party\ffmpeg, where FrameCut built from the source finds it.

.DESCRIPTION
  Downloads the archive named in scripts\ffmpeg-pin.ps1 once (into
  target\release-cache), checks its size and SHA-256, takes bin\ffmpeg.exe,
  bin\ffprobe.exe, LICENSE and README.txt out into third_party\ffmpeg and
  checks the SHA-256 of both programs. third_party\ is not in git.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File scripts\fetch-ffmpeg.ps1
#>
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'ffmpeg-pin.ps1')

$root = Split-Path $PSScriptRoot -Parent
$cache = Join-Path $root 'target\release-cache'
New-Item -ItemType Directory -Force $cache | Out-Null
$zip = Join-Path $cache "$FfmpegFolder.zip"
Get-PinnedFfmpeg $zip
Expand-PinnedFfmpeg $zip (Join-Path $root 'third_party\ffmpeg')
