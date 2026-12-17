# Generates test videos for FrameCut into the given folder (default: .\testdata).
# Every file has a frame counter burned into the picture where useful and audio
# tracks with distinct tones, so exports can be checked automatically.
param([string]$Out = (Join-Path $PSScriptRoot '..\testdata'))

$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $Out | Out-Null
$ff = (Get-Command ffmpeg).Source

function Invoke-Ff([string[]]$FfArgs) {
    & $ff -hide_banner -v error -y @FfArgs
    if ($LASTEXITCODE -ne 0) { throw "ffmpeg failed: $FfArgs" }
}

# 1. Game-style recording: 60 fps H.264, keyframe every 2 s, two AAC tracks:
#    "Игра" = 440 Hz stereo, "Микрофон" = 1000 Hz mono. 30 s.
Invoke-Ff @('-f','lavfi','-i','testsrc2=size=1280x720:rate=60:duration=30',
    '-f','lavfi','-i','sine=frequency=440:sample_rate=48000:duration=30',
    '-f','lavfi','-i','sine=frequency=1000:sample_rate=48000:duration=30',
    '-filter_complex','[1:a]volume=0.5,aformat=channel_layouts=stereo[g];[2:a]volume=0.5[m]',
    '-map','0:v','-map','[g]','-map','[m]',
    '-c:v','libx264','-preset','veryfast','-g','120','-keyint_min','120','-sc_threshold','0','-pix_fmt','yuv420p',
    '-c:a','aac','-b:a','128k',
    '-metadata:s:a:0','title=Игра','-metadata:s:a:0','handler_name=Игра',
    '-metadata:s:a:1','title=Микрофон','-metadata:s:a:1','handler_name=Микрофон',
    (Join-Path $Out 'игра с двумя дорожками.mp4'))

# 2. The same as MKV with PCM audio, which cannot be copied into MP4.
Invoke-Ff @('-i',(Join-Path $Out 'игра с двумя дорожками.mp4'),'-map','0','-c:v','copy','-c:a','pcm_s16le',
    (Join-Path $Out 'pcm audio.mkv'))

# 3. No audio at all.
Invoke-Ff @('-f','lavfi','-i','testsrc2=size=640x360:rate=30:duration=10',
    '-c:v','libx264','-preset','veryfast','-g','60','-pix_fmt','yuv420p',
    (Join-Path $Out 'без звука.mp4'))

# 4. Phone-style portrait video: stored 1280x720, rotated 90 degrees on display.
Invoke-Ff @('-f','lavfi','-i','testsrc2=size=1280x720:rate=30:duration=8',
    '-f','lavfi','-i','sine=frequency=600:sample_rate=44100:duration=8',
    '-c:v','libx264','-preset','veryfast','-pix_fmt','yuv420p','-c:a','aac',
    (Join-Path $Out 'rotation-tmp.mp4'))
Invoke-Ff @('-display_rotation:v:0','90','-i',(Join-Path $Out 'rotation-tmp.mp4'),'-c','copy',
    (Join-Path $Out 'телефон повёрнутое.mp4'))
Remove-Item (Join-Path $Out 'rotation-tmp.mp4')

# 5. Variable frame rate: alternating 1/30 and 1/60 s frame durations.
Invoke-Ff @('-f','lavfi','-i','testsrc2=size=640x360:rate=60:duration=10',
    '-f','lavfi','-i','sine=frequency=300:sample_rate=48000:duration=10',
    '-vf','select=not(eq(mod(n\,3)\,1))','-fps_mode','vfr',
    '-c:v','libx264','-preset','veryfast','-pix_fmt','yuv420p','-c:a','aac',
    (Join-Path $Out 'переменный fps.mp4'))

# 6. HEVC 10-bit in MKV, Opus audio.
Invoke-Ff @('-f','lavfi','-i','testsrc2=size=1920x1080:rate=30:duration=6',
    '-f','lavfi','-i','sine=frequency=800:sample_rate=48000:duration=6',
    '-c:v','libx265','-preset','ultrafast','-pix_fmt','yuv420p10le','-x265-params','log-level=error:keyint=60',
    '-c:a','libopus',
    (Join-Path $Out 'hevc 10bit.mkv'))

Get-ChildItem $Out | Select-Object Name, Length
