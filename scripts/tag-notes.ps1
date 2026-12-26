# The notes a release tag carries: its message below the first line. Read by
# scripts\release-notes.ps1 and scripts\build-release.ps1.

# Text: the notes, '' without any (or without the tag). Annotated: whether
# they are the tag's own; the text of a lightweight tag is its commit's.
function Get-TagNotes([string]$Root, [string]$Version) {
    $tag = 'v' + $Version.TrimStart('v')
    $text = ''
    $type = ''
    # git writes UTF-8.
    $before = [Console]::OutputEncoding
    [Console]::OutputEncoding = New-Object Text.UTF8Encoding $false
    try {
        $text = (& git -C $Root tag -l --format='%(contents:body)' $tag 2>$null) -join "`n"
        $type = "$(& git -C $Root tag -l --format='%(objecttype)' $tag 2>$null)"
    } catch { $text = '' } finally { [Console]::OutputEncoding = $before }
    [pscustomobject]@{ Tag = $tag; Text = "$text".Trim(); Annotated = $type.Trim() -eq 'tag' }
}
