# FrameCut

A small Windows program for cutting pieces out of videos.

I wanted it for game recordings: open the file, mark the good part, press
Export, drop it into Discord or Telegram. It is not a video editor. No joining,
no effects, no subtitles.

## What it does

- **Fast cut** copies the video without re-encoding. It takes seconds and loses
  no quality, but the start can only land on a keyframe, so it may move a bit.
- **Precise cut** is exact to the frame, but has to re-encode.
- **Fit to size**: pick 20, 50 or 100 MB (or type your own) and it works out
  the quality itself.
- Two audio tracks (game and mic) show up separately. You can turn one off,
  change the volume, mix them or keep both.
- After export the file is already in the clipboard, so just press Ctrl+V.
- If a file with that name already exists, it asks whether to add a number or
  replace it. The video you have open is never replaced.
- Moved the start or the end by mistake? `Ctrl+Z` takes it back, `Ctrl+Y` returns
  it.
- The folder's path is above the file list. Click any folder in it to go there.
- Right click a file in the list to rename it or move it to the Recycle Bin. It
  asks before moving anything there.
- Can also save as WebM or GIF.
- Right click a video in Explorer to trim or compress it.
- You can pick the accent color and choose whether it is only on the timeline or
  on the buttons too.
- Interface in English or Russian.

## Download

Take `FrameCut-<version>.zip` from
[Releases](https://github.com/monta1nary/FrameCut/releases/latest), unpack it
anywhere and run `FrameCut.exe`. FFmpeg is already inside. No installation and
no admin rights.

The program is not signed, so Windows may warn you about an unknown publisher.
Click "More info", then "Run anyway".

Needs Windows 10 or 11.

## Updates

I got tired of downloading the zip for every new version, so the program updates
itself. Open the settings, go to "About", press "Check for updates" and then
"Update now". It downloads the new version from here, checks it and restarts. The
previous version stays next to it, so you can roll back if something breaks.

It also looks for a new version by itself every 3 days. You can turn that off in
the same place.

## How to use

1. Open a video or drag it into the window.
2. Drag the ends of the frame, or press `I` and `O` where you want the start and
   the end.
3. Press `Ctrl+E`.

`Space` plays, the arrows step frame by frame, the mouse wheel zooms the
timeline. All keys can be changed in the settings.

## Video cards

NVIDIA, Intel and AMD encoding is used when it works, otherwise the processor
does the job. NVIDIA needs driver 522.25 or newer, and AV1 on NVIDIA needs an
RTX 40 or newer.

## Building from source

You need Rust 1.95+ and Visual Studio Build Tools with C++.

```powershell
cargo build --release
.\scripts\fetch-ffmpeg.ps1
```

Releases, tests, settings files and other details are in
[docs/DETAILS.md](docs/DETAILS.md).

## License

FrameCut is under the [MIT License](LICENSE). The bundled FFmpeg is GPL v3 and
runs as a separate program.
