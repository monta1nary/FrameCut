<#
.SYNOPSIS
  Prints the section of CHANGELOG.md for one version: what the GitHub Release
  of that version says (see .github\workflows\release.yml). Without
  CHANGELOG.md (it is not in the repository): the message of the annotated
  tag v<version> below its first line, else a short text of what the
  release is.

  With -WriteChangelog, before a release is built: when there is no
  CHANGELOG.md and the annotated tag has notes, makes one of them (the heading
  ## [version], an empty line, the notes; UTF-8 without BOM), for «Что нового»
  in the program. A CHANGELOG.md that is there is never touched.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File scripts\release-notes.ps1 -Version 0.6.0
  powershell -ExecutionPolicy Bypass -File scripts\release-notes.ps1 -Version 0.6.0 -OutFile notes.md
  powershell -ExecutionPolicy Bypass -File scripts\release-notes.ps1 -Version 0.6.0 -OutFile notes.md -WriteChangelog
#>
param(
    [Parameter(Mandatory)] [string]$Version,
    # Written as UTF-8 without BOM; without it the text goes to the output.
    [string]$OutFile,
    # Another changelog; by default CHANGELOG.md at the top of the repository.
    [string]$Changelog,
    # Make CHANGELOG.md of the tag's notes when there is none.
    [switch]$WriteChangelog
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'tag-notes.ps1')

$root = Split-Path $PSScriptRoot -Parent
$changelogPath = if ($Changelog) { $Changelog } else { Join-Path $root 'CHANGELOG.md' }
$plain = $Version.TrimStart('v')
if (-not (Test-Path $changelogPath)) {
    # The annotated tag's message below its subject.
    $notes = Get-TagNotes $root $plain
    $fromTag = $notes.Text
    if ($WriteChangelog -and $fromTag -and $notes.Annotated) {
        [IO.File]::WriteAllText($changelogPath, "## [$plain]`n`n$fromTag`n", (New-Object Text.UTF8Encoding $false))
        Write-Host "CHANGELOG.md: заметки из тега $($notes.Tag)"
    }
    if ($fromTag) {
        if ($OutFile) { [IO.File]::WriteAllText($OutFile, $fromTag + "`n", (New-Object Text.UTF8Encoding $false)) } else { $fromTag }
        return
    }
    # Neither: a short text of what the release is.
    $text = @"
FrameCut $plain for Windows 10/11, portable.

Unpack ``FrameCut-$plain.zip`` anywhere and run ``FrameCut.exe``: ffmpeg is included, nothing to install.
Check the download against ``FrameCut-$plain.zip.sha256``: ``Get-FileHash .\FrameCut-$plain.zip -Algorithm SHA256``.
"@
    if ($OutFile) { [IO.File]::WriteAllText($OutFile, $text + "`n", (New-Object Text.UTF8Encoding $false)) } else { $text }
    return
}
$changelog = [IO.File]::ReadAllText($changelogPath, [Text.Encoding]::UTF8)
$lines = $changelog -split "`r?`n"
$heading = '^## \[' + [regex]::Escape($Version.TrimStart('v')) + '\]'
$start = -1
for ($i = 0; $i -lt $lines.Count; $i++) {
    if ($lines[$i] -match $heading) { $start = $i + 1; break }
}
if ($start -lt 0) { throw "В CHANGELOG.md нет раздела ## [$Version]." }
$body = New-Object System.Collections.Generic.List[string]
for ($i = $start; $i -lt $lines.Count; $i++) {
    # The next version, or the link references at the end.
    if ($lines[$i] -match '^## \[' -or $lines[$i] -match '^\[[^\]]+\]: ') { break }
    $body.Add($lines[$i])
}
$text = ($body -join "`n").Trim()
if (-not $text) { throw "Раздел ## [$Version] в CHANGELOG.md пуст." }
if ($OutFile) {
    [IO.File]::WriteAllText($OutFile, $text + "`n", (New-Object Text.UTF8Encoding $false))
} else {
    $text
}
