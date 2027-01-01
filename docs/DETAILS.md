# FrameCut: details

Everything that did not fit into the main README: building, releases, how the
program behaves and why.

## Requirements

- Windows 10/11. The code is not tied to Windows, but it is only tested there.
- **FFmpeg**: `ffmpeg.exe` and `ffprobe.exe`. FrameCut looks for them next to
  `framecut.exe` first, then in `third_party\ffmpeg` of the source tree, then
  in `PATH`, and says so plainly when they are missing. The portable zip
  includes exactly one build: FFmpeg 6.0, gyan.dev "full" build (see
  [FFmpeg](#ffmpeg) below). Building from source: `scripts\fetch-ffmpeg.ps1`
  puts the same build into `third_party\ffmpeg`.
- No Visual C++ Redistributable: the C runtime is linked into `framecut.exe`
  (`.cargo\config.toml`, `-C target-feature=+crt-static`).

## Building

You need Rust (stable, 1.95+) and Visual Studio Build Tools with the C++
component.

```powershell
cargo build --release
```

The result is `target\release\framecut.exe`. For ffmpeg, run once

```powershell
.\scripts\fetch-ffmpeg.ps1
```

It downloads the pinned FFmpeg 6.0 archive (157 MB) into
`target\release-cache`, checks its size and SHA-256 and those of `ffmpeg.exe`
and `ffprobe.exe`, and puts them with the license into `third_party\ffmpeg`
(not in git). To move the program to another computer, put `ffmpeg.exe` and
`ffprobe.exe` next to it, or build a release (below).

The release profile is `opt-level = 3`, `lto = "fat"`, `codegen-units = 1`,
`strip = true`: `framecut.exe` is 18.0 MB (20.3 MB with the thin LTO of 0.4).
`panic = "abort"` is not used: it would make the exe about 13.7 MB, but a panic in
a background thread (a thumbnail, the waveform, an encoder check) would then
close the whole program and lose the cut being made.

### Release: portable zip and installer

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
```

The version comes from `Cargo.toml` (`[workspace.package] version`). With
`-Installer` the script also builds the installer, which needs **Inno Setup
6.3+ or 7** (`winget install JRSoftware.InnoSetup`; another location:
`-Iscc 'D:\…\ISCC.exe'`). The script:

1. builds `framecut.exe` (`cargo build --release --locked`);
2. downloads the pinned FFmpeg 6.0 archive once into `target\release-cache`,
   checks its size and SHA-256 and those of `ffmpeg.exe` and `ffprobe.exe`
   (`scripts\ffmpeg-pin.ps1`), and that the build has every encoder the
   program uses;
3. checks that `framecut.exe`, `ffmpeg.exe` and `ffprobe.exe` import only DLLs
   from `System32`;
4. collects `licenses\`: FFmpeg's GPL v3 (`ffmpeg-LICENSE-GPLv3.txt`), its
   README (`ffmpeg-README.txt`) and where to get its sources
   (`ffmpeg-SOURCE.txt`), the Rust
   libraries in `framecut.exe` with their license texts, `OFL.txt` for the
   Onest font built into the program, and `FrameCut-MIT.txt`: FrameCut's own
   code is under the MIT License (`LICENSE`). There are no third-party icons;
5. adds `framecut.ico` and a `README.txt` for users;
6. adds `LICENSE` and `THIRD_PARTY_LICENSES.txt` (ffmpeg, the font and the
   Rust crates in one file) at the top of the folder, and checks that only
   these, `.exe`, `.ico` and `.txt` files went in;
7. puts into `dist\`:

| File | What it is |
|---|---|
| `FrameCut-<version>.zip` | folder `FrameCut-<version>\`: `FrameCut.exe`, `ffmpeg.exe`, `ffprobe.exe`, `framecut.ico`, `README.txt`, `LICENSE`, `THIRD_PARTY_LICENSES.txt`, `licenses\` |
| `FrameCut-<version>.zip.sha256` | the zip's SHA-256 |
| `FrameCut-<version>-app.zip` | the same without `ffmpeg.exe`, `ffprobe.exe` and FFmpeg's license files, for updates that keep ffmpeg |
| `FrameCut-<version>-app.zip.sha256` | its SHA-256 |
| `release-manifest.json` | `version`, `ffmpeg_sha256`, `ffprobe_sha256`, `full_asset`, `app_asset` |
| `FrameCut-<version>-Setup.exe` | the installer (only with `-Installer`; `packaging\framecut.iss`) |
| `checksums.txt` | SHA-256 in `sha256sum` format |

Nothing is published or signed.

Every file must be under 2 GB (GitHub's limit for a release file); the script
and the workflow check it.

### FFmpeg

FrameCut always comes with exactly one ffmpeg: **FFmpeg 6.0, gyan.dev "full"
build**, 64-bit, static.

- Archive: <https://github.com/GyanD/codexffmpeg/releases/download/6.0/ffmpeg-6.0-full_build.zip>,
  157 599 465 bytes, SHA-256
  `f5df7a970919aa0df2a4f6df4ef0bbe85e6b7c41d343556e7210837a63b3133c`.
- `ffmpeg.exe` `b9fb1e0934e04b91b6924de97edd2e1b80fc5dfa0a7f08c32b9c5cca3a12717b`,
  `ffprobe.exe` `715cfcbe8b1d2da94074a56cb772ac63a572b85ad87ddb73b2292f96d05c1fe9`.
- License: GPL v3 (it includes x264, x265 and other GPL libraries). FrameCut
  runs ffmpeg as a separate process and does not link to it.
- Sources: <https://github.com/FFmpeg/FFmpeg/commit/ea3d24bbe3>; builds:
  <https://www.gyan.dev/ffmpeg/builds/>.
- It has everything FrameCut uses: libx264, libx265, SVT-AV1, libaom, NVENC
  (H.264, HEVC, AV1), Quick Sync, AMF (H.264, HEVC), AAC, libvpx-vp9, libopus,
  GIF.
- NVENC of this build speaks NVENC API 12.0, which NVIDIA drivers from
  **522.25** on have. AV1 on NVIDIA needs an RTX 40 or newer.

The pinned build is in one place, `scripts\ffmpeg-pin.ps1`; the program's
copy (`crates/core/src/ffmpeg_pin.rs`) is checked against it by a test. Every
option and filter FrameCut passes to ffmpeg exists in 6.0.

The icon is built into the exe (`crates/app/build.rs` with `winresource`; needs
`rc.exe` from the Windows SDK). Its sources are in `assets/icon2`; after
changing them, rebuild `framecut.ico` with `scripts\make-icon.ps1`.

## Running

```powershell
cargo run --release
```

A file can be given as an argument (`framecut.exe "D:\Clips\match.mkv"`) or
dropped onto the window.

One FrameCut runs per Windows session. A second start hands its files to the
running one through a named pipe (`\\.\pipe\FrameCut-<session>`) and exits.

| Command | What it does |
|---|---|
| `framecut.exe [file]`, `--open <files…>` | the full editor; the other files are queued |
| `--quick <files…>` | the compact window; the other files are queued |
| `--compress <MB> <files…>` | compress to a size, without the editor |
| `--register-shell` / `--unregister-shell` | add / remove the Explorer context menu items |
| `--bench-latency <file>` | measure Play/Pause delays without a window (see Development) |

## Installing

### Portable

1. Download `FrameCut-<version>.zip` (and `checksums.txt` to check it).
2. Unpack it anywhere; spaces and non-Latin letters in the path are fine.
3. Run `FrameCut-<version>\FrameCut.exe`. No installation, no administrator
   rights.

FrameCut writes nothing into its own folder: settings go to
`%APPDATA%\FrameCut`, the cache and logs to `%LOCALAPPDATA%\FrameCut`.

**Context menu items.** Settings (⚙) → General → "Explorer integration":
add, update (for example after moving the folder) or remove. If the menu
points to a FrameCut that is no longer there, the program offers to update or
remove it at start.

**Updating by hand.** Close FrameCut and unpack the new zip over the old
folder. Settings and cache stay. If the new version is in another folder,
press "Update" in its settings so the menu opens it.

**Checking for updates.** Settings → About → Updates → "Check for updates"
asks GitHub for the latest release (`GET
https://api.github.com/repos/<owner>/<repo>/releases/latest`; pre-releases and
drafts are ignored). The request carries only `User-Agent: FrameCut/<version>`:
no tokens, cookies or details of the computer, 5 s timeout. With "Check for
updates automatically" on (default, `check_updates`) the same request is sent
in the background at start-up once in 3 days; a newer release shows as a
"Version X.Y.Z is available" link at the right of the bottom row that opens
this section, and network errors only go to the journal. The repository is the
`REPOSITORY` constant in `crates/core/src/update.rs` (one place),
`monta1nary/FrameCut`; a fork that sets its owner to `OWNER` has no check at
all. `FRAMECUT_UPDATE_REPO` overrides it for testing.

**Self-update.** "Update now" asks for a confirmation ("the app will
restart"), downloads `FrameCut-X.Y.Z.zip` and `FrameCut-X.Y.Z.zip.sha256` of
the release with a progress bar and Cancel, checks the SHA-256 and unpacks the
zip into `%TEMP%\FrameCut-update-<random>`. A mismatch or a missing file
cancels the update and offers the release page. The running `framecut.exe` is
renamed to `framecut.old.exe` and the new one copied in; ffmpeg, ffprobe and
the licenses are replaced only when they differ (a file in use is replaced at
the next start); any failure puts everything back. Then the new version starts
and this one exits. A version that does not get through its first 10 seconds
is replaced by the previous one at the next start ("The update failed, the
previous version was restored"). "Roll back to the previous version" brings
back `framecut.old.exe` (the program only; ffmpeg stays as it is). Nothing
happens during an export, nothing is replaced without the confirmation, and a
folder that cannot be written to (Program Files) gets the release page
instead. "Download updates automatically" (off by default,
`auto_download_updates`) downloads a found release in the background; it is
installed only after "Restart and update". Every step goes to the journal with
an `updater:` tag.

**What's new.** After an update (or after unpacking a newer version by hand)
a "What's new in version X.Y.Z" window shows once, with the release notes
(`%APPDATA%\FrameCut\pending_update.json`) or the changelog section built
into the program. The very first start shows nothing. Settings → About →
"What's new in this version" opens it again.

**Removing.** Remove the menu items first (Settings → "Remove from menu"),
close FrameCut, delete its folder, and, if you want, `%APPDATA%\FrameCut` and
`%LOCALAPPDATA%\FrameCut`. If the folder is already gone, run
`framecut.exe --unregister-shell` from any copy, or in PowerShell:

```powershell
Remove-Item 'HKCU:\Software\Classes\FrameCut.Menu' -Recurse
'mp4','mkv','mov','webm','avi' | ForEach-Object { Remove-Item "HKCU:\Software\Classes\SystemFileAssociations\.$_\shell\FrameCut" -Recurse }
```

### Installer

`FrameCut-<version>-Setup.exe` installs for the current user only, without
administrator rights, into `%LOCALAPPDATA%\Programs\FrameCut` by default.

- Installer language: Russian or English.
- A Start menu shortcut always; a desktop shortcut if ticked.
- "Add FrameCut to the context menu of video files" (on by default).
- Uninstall from Settings → Apps → Installed apps. Afterwards the uninstaller
  asks whether to delete settings, cache and logs (default: no; a silent
  uninstall always keeps them).
- Installing over an older version replaces the program and keeps the
  settings; a running FrameCut is offered to be closed.

Silent install: `FrameCut-<version>-Setup.exe /VERYSILENT /TASKS="shellmenu,desktopicon"`
(`/LANG=ru` or `/LANG=en`, `/DIR="…"`).

### "Unknown publisher" and SmartScreen

The program and the installer are not signed. SmartScreen may say "Windows
protected your PC": click "More info", then "Run anyway". To avoid the
question, unblock the zip before unpacking (file properties → "Unblock", or
`Unblock-File .\FrameCut-<version>.zip`). There is no UAC prompt: no
administrator rights are needed. Check the file against `checksums.txt`:

```powershell
Get-FileHash .\FrameCut-0.7.0.zip -Algorithm SHA256
```

### Installing with a script (for development)

```powershell
cargo build --release
powershell -ExecutionPolicy Bypass -File scripts\install.ps1
```

It copies `framecut.exe` (with `ffmpeg.exe` and `ffprobe.exe` when they are
next to it) into `%LOCALAPPDATA%\Programs\FrameCut`, adds the menu items, a
Start menu shortcut and an "Installed apps" entry, and replaces a QuickCut
installation. `scripts\uninstall.ps1` removes it (`-RemoveSettings` also the
settings and cache).

## Explorer context menu

On mp4, mkv, mov, webm and avi files a **FrameCut** submenu appears:

- **Quick trim** opens the file in the compact window;
- **Compress to 10 MB**, **Compress to 25 MB** compress it in the "Fit to
  size" mode without the editor (up to four sizes, set in the settings);
- **Open in the full window** opens the editor.

Several files can be selected: compression goes through them one by one, Quick
trim opens the first and queues the rest ("Next ▸").

**Windows 11** shows the items in the classic menu ("Show more options",
Shift+F10 or Shift+right click). The new menu only shows extensions written
with `IExplorerCommand` in a COM DLL inside a signed MSIX package; that is a
project of its own and is not done.

The entries are in `HKCU\Software\Classes` (current user only):
`SystemFileAssociations\.<ext>\shell\FrameCut` and `FrameCut.Menu\shell\…`,
each with `Icon` = `"…\framecut.exe",0`. They do not change which program
opens videos. If the icon does not update, refresh the folder (F5), run
`ie4uinit.exe -show`, or restart Explorer.

## Compact window

Opened by "Quick trim", centred, remembering its size. It has the preview,
one timeline row with both handles, the audio tracks, the mode switch (and the
limit for "Fit to size"), "Save" and "Full window". Enter saves, Esc closes (or
stops saving); both keys can be changed. "Save to: D:\Clips ▾" opens the same
list of export folders as the full window. After saving, the next queued file
opens; with none left the window closes, or shows "Done: Open / Copy" and
closes after a few seconds (set in the settings).

## Compressing without the editor

"Compress to N MB" opens a small window with the files, the progress of each
pass, "Cancel" and the resulting sizes.

- The finished files are put on the clipboard together (when copying is on).
- Results go next to the originals (`<name>_10MB.mp4`) or into the first
  ticked export folder (a setting).
- Nothing is ever overwritten: a taken name becomes `_10MB_2`.
- A file that does not fit after the retries: you decide to keep or delete it.
- With everything done and no errors, the window closes by itself.
- Closing it while working cancels and deletes the unfinished files.

The taskbar button shows the progress of the whole list.

## How to use it

1. Open a video (mp4, mkv, mov, webm, avi, m4v): click it or drag it onto the
   preview from the file panel on the left, drop a file from Windows, or press
   "Open…". The panel lists folders first, then videos, newest first, each with
   a thumbnail, length, size and age; it follows the folder by itself, so new
   recordings and cuts appear without a restart. Tab hides the side panels.
   Over the list is the folder's path: click a drive or a folder in it to open
   it. When it is too long, the drive, the current folder and as many folders
   before it as fit are shown; hover for the full path. The computer icon opens
   a menu: Videos, Cuts (the export folder) and the drives.
2. Click the timeline to place the playhead, drag to scrub.
3. The ends of the frame are the start and the end: drag them, or press I and O
   at the playhead.
4. Press "Export" (Ctrl+E). The first time, FrameCut asks for a folder.

The file is named `<source>_cut.mp4`; with a number, `_cut_2`, `_cut_3` and so on.
The "File name" field of the export panel shows the name the file will get and
can be typed over; the typed name stays for later exports until "Back to the
template". Fields: `{name}`, `{n}`, `{date}`, `{time}`, `{start}`, `{end}`,
`{dur}` (in Russian `{имя}`, `{номер}`, `{дата}`, `{время}`, `{начало}`,
`{конец}`, `{длит}`). Characters Windows does not allow, trailing dots and
spaces and device names (CON, NUL, COM1…) are changed; a typed extension is
dropped, the format sets it. "Ask for the name before exporting" (Settings,
off by default) shows the name, the folder and an "Overwrite" switch before
each export. When it is off and a file of that name exists in one of the
folders, a window asks: "Add a number" (Enter; it says the name), "Overwrite"
or "Cancel" (Esc). The old file is replaced only once the new one is complete:
a cancelled or failed export leaves it as it was. If it cannot be replaced (a
player has it open), the new one gets a number and the result says so. The open
video itself is never overwritten. Codecs that MP4 cannot hold (PCM audio, for
example) give an MKV.

With no file open, the window shows a drop zone with "Open file…" and up to
three recent files ("Recent"); a missing one is dimmed and can be removed from
the list.

Right-click a video in the file panel for its menu: open, copy, convert to
MP4 (where that applies), show in Explorer, rename and move to the Recycle Bin.

- **Rename** asks for the name without the extension, which stays. Enter
  renames, Esc leaves it. An empty name, characters Windows does not allow,
  device names (CON, NUL, COM1…) and the name of another file are not taken,
  and the window says why; no file is ever replaced. The open video stays open
  with its cut and playhead.
- **To the Recycle Bin** always asks first, whatever "Ask before moving to the
  Recycle Bin" says about the sources of exports, and never deletes for good:
  on a disk without a bin it says so and leaves the file. The open video is
  closed.

Neither is offered for a file being exported, compressed or converted. FrameCut
lets go of the file first (player, preview, thumbnails, waveforms); if another
program holds it for longer than 3 seconds, a message says so and the log
has it.

### Panel sizes

While the ends of the cut are dragged, nothing else moves: "Selected 43.9 s
(2633 frames)" has the room of the longest cut of the file, and the notes under
the settings keep the height of the longest one possible.

Play stands under the middle of the picture. When the row gets short of room,
it gives way in this order: the gaps shrink, the speed slider gets shorter, the
number of frames goes, the 12 points at both ends of the row shrink, the
player's buttons move left just as far as needed,
the length of the file goes, and at last the slider folds into its field. "Loop"
and "Keyframes" are always there, as icons: colored when on, named on hover.

The blocks of the "Export" panel (the format, the mode, the video's settings or
the size limit, the sound, the name and folders) are always open, with a thin
line between them. A block that the format or the mode does not use is not
shown, nor is its line.

The side panels are dragged by the gap beside them, the timeline by the line
over it; a double click returns the default.
The left panel (files and fragments), the "Export" panel and the timeline
keep the sizes you set; the least sizes come from the width of their content
in the program's font. In a narrow window the side panels shrink, then hide
(left first), and come back when the window is wider. Without side panels a
bottom row holds the mode, size, folder and "Export"; what is said below about
the button's place is true of that row too.

### Export folders

The "Export" panel has a list of export folders, each with a tick, its path and
"Remove"; "+ Add folder" adds one.

- At least one folder must be ticked; without one "Export" is disabled.
- A folder that is gone (an unplugged drive, a renamed folder) turns grey,
  "Folder not found", and loses its tick. The list is checked again every two
  seconds in the background; the window is redrawn only when something changed.
- The video is encoded **once**, into the first ticked folder, then copied
  into the others; a failure in one folder does not stop the rest, and the
  result says "Saved to 2 of 3 folders" and lists the reasons.
- The clipboard gets the file in the first ticked folder.

### Export modes

The mode switch (three buttons) is in the "Export" panel, in the bottom row
and in the compact window. ← and → change the mode once it has the keyboard.

- **Fast** (default): the video is copied without re-encoding, in seconds and
  without losing quality. A copy can only start at a keyframe, so the start
  handle snaps to keyframes and the timeline says where the fragment really
  starts. Audio is re-encoded only when tracks are mixed or their volume is
  changed. Files with B-frames may end a few frames later (about 0.05–0.1 s),
  and copied audio may begin a few frames before the picture (still in sync).
- **Precise**: frame-exact re-encoding to H.264 or H.265 with resolution (as
  the source, or 2160p down to 360p by the short side), frame rate (as the
  source, 24, 30, 60 or your own), video bitrate (Mbit/s, peaks up to 1.5×)
  and AAC audio per track. Nothing is upscaled. **Presets** keep the codec and
  these values under a name (`[[precise_presets]]` in `config.toml`).
- **Fit to size**: re-encoding so the file fits a limit (Discord, e-mail):
  20 MB (Discord, default), 50 MB, 100 MB or your own. Before export the panel
  shows the fragment length, video bitrate, resolution and frame rate, audio
  bitrate and expected size, and warns when quality will be very low; a
  fragment that cannot fit even at the lowest quality disables "Export" and
  says how many times shorter it must be.

**How "Fit to size" plans** (thresholds in `crates/core/src/sizefit.rs`;
1 MB = 1,048,576 bytes): the target is 97 % of the limit; the total bitrate is
target × 8 / length of the fragment; audio gets 128, 96 or 64 kbit/s per output
track depending on the budget; video gets the rest. Each resolution step has a
minimum bitrate (for > 30 fps and ≤ 30 fps); the source resolution and rate are
tried first, then 30 fps, then 1440 → 1080 → 720 → 480 → 360. Below the
360p minimum but above 150 kbit/s the file is made with a warning; below
150 kbit/s the export does not start.

On the processor it is two passes (libx264 or libx265, preset medium; the first
pass writes its statistics into a unique `%TEMP%\framecut-2pass-…` folder that
is always removed). On a **video card** it is a single VBR pass aimed 3 % under
the plan: hardware encoders have no x264-style two-pass statistics. Either way
the result is an MP4 with `+faststart`, and a file over the limit is written
again with a lower bitrate (at most twice); if it still does not fit, you
decide whether to keep it.

### Output format: MP4, WebM, GIF

The first switch of the "Export" panel: **MP4** (default), **WebM (VP9)** or
**GIF**; the last choice is remembered (`output_format`). The file gets `.mp4`,
`.webm` or `.gif` and the usual name template; the clipboard, "Show in folder"
and the trash work the same. WebM and GIF are always encoded by the processor
(the hints of the switch say so).

- **WebM**: libvpx-vp9 (`-row-mt 1 -deadline good -cpu-used 2`), Opus sound for
  the tracks that are on. "As the source" is constant quality CRF 32;
  "Precise" uses its resolution, frame rate and bitrates; "Fit to size" is two
  VP9 passes at the planned bitrate.
- **GIF**: two passes, a palette (`palettegen=stats_mode=diff`) and the frames
  (`paletteuse=dither=bayer:bayer_scale=5`); 10 / 15 / 20 / 30 fps (15 by
  default, `gif_fps`), width 320 / 480 / 640 / original (480 by default,
  `gif_width`, never above the source), loops for ever, no sound (the audio
  settings are hidden). The size is an estimate; over 15 s a warning says the
  GIF will be very heavy. "Fit to size" lowers the width and frame rate step
  by step until the estimate fits, at most 5 tries. The progress bar gives the
  palette 20 % and the frames 80 %; Cancel works in both.

### Encoding on the video card

"Precise" and "Fit to size" have an encoder choice in the "Export" panel:
**Auto**, **Processor (CPU)**, **NVIDIA** (NVENC), **Intel** (Quick Sync), **AMD** (AMF).
A choice there applies to this export only; "Reset" and "Change the default…"
appear next to it. The default is in Settings → Export → "Encoding", with the
video card quality ("Faster", "Balanced", "Better"), "Fall back to the
processor" and, under "Video cards", "Detect again".

- Which encoders the build has comes from `ffmpeg -encoders` and
  `-hwaccels`; which ones work, from a short test encode in the background
  (`-f lavfi -i color=c=black:s=256x256:d=0.1 -c:v <encoder> -f null -`), once
  per ffmpeg build (path, size, date) and NVIDIA driver, and remembered
  (`%LOCALAPPDATA%\FrameCut\cache\encoders-v2.toml`). Missing ones are
  greyed out with the reason on hover.
- NVIDIA: before running ffmpeg, FrameCut loads `nvEncodeAPI64.dll` and asks
  it for the newest NVENC API it has (`NvEncodeAPIGetMaxSupportedVersion`),
  and reads the driver version from `nvml.dll` (or `nvidia-smi`). Below API
  12.0 (driver 522.25) NVENC is not tried: "Auto" encodes on the processor and
  says the driver is too old; with NVIDIA chosen, the same message has
  "Switch to the processor" and "Details". ffmpeg's own words go to the
  journal and "Copy report". Settings → Export shows an **NVIDIA** card: the
  driver and API versions, H.264 / HEVC / AV1 ✓ or ✗ with the reason, and
  "Check again".
- **Auto** takes the first working video card (NVIDIA, Intel, AMD), else the
  processor.
- NVENC: preset p4/p5/p7 (Precise) or p5/p6/p7 (Fit to size), `-tune hq`,
  `-rc vbr`, `-rc-lookahead 20`, `-spatial-aq 1`, used only if the test
  encode passes with them; otherwise the basic set (`-rc vbr -b:v -maxrate
  -bufsize`), which the journal notes.
- **AV1** is offered next to H.264 and H.265 (the default stays H.264). Auto
  takes `av1_nvenc`, `av1_qsv`, `av1_amf` (when the build has it; FFmpeg 6.0
  has no `av1_amf`), else the processor: SVT-AV1 (`-preset` 10 / 8 / 6 for
  Faster / Balanced / Better), else libaom (`-cpu-used 6 -row-mt 1`, very
  slow); with none of them AV1 is greyed out. A video card without AV1
  encodes on the processor with a note, and "this will take noticeably
  longer" is said before the start. "Fit to size" in AV1 on the processor is
  one pass with headroom, encoded again lower while too big. AV1 does not
  play everywhere: for Discord and Telegram H.264 is safer.
- If the video card fails during an export, it is done again on the processor
  with a warning, and that encoder is remembered as failing (Auto skips it
  until "Detect again"). With the fallback off, the export fails instead.
- Compressing from the context menu uses the default from the settings.

### Expected size and "Fit to limit"

Above "Export" (next to "Save" in the compact window) is the expected size,
for example "≈ 18.4 MB", updated as the handles move and the mode and tracks
change. Next to it is the limit (the same as "Fit to size") with an indicator:
green "fits" under 95 %, yellow "tight" from 95 to 100 % (from 90 % in
Precise), red "too big" with how many times. "📦 Fit to limit" switches to
"Fit to size" with that limit. "✕" hides the limit.

The **Fast** estimate sums the real packets from the keyframe the copy starts
at, plus the container's own data (within 1.3 % on the test files). It needs
the packet index, read once per file in the background by the same `ffprobe`
pass as the keyframes and kept in the cache; until then the file's average
bitrate is used ("refining…"). **Fit to size** uses its plan (within 1 %), and
**Precise** the bitrates times the length (about 1 % on noisy footage; simple
pictures come out smaller).

### The export's progress and result

In the full window all of it is shown where the "Export" button is; the compact
window and the compression from Explorer have their own cards.

- **Saving.** The button turns into a bar "Saving 62%" of the same size with a
  cross that cancels at once, however much is done. Esc cancels too, but asks
  first when the export has taken more than 15 seconds (Esc again takes the
  question back), and does nothing in its last 3 seconds. The time left is
  shown above it. The bar never goes back, even when the video card gives up and the
  processor starts over. ffmpeg tells how far it is 5 times a second and the
  bar flows from one share to the next at an even speed, 60 frames a second, a
  fraction of a second behind and never ahead; behind other windows it takes 4
  steps a second. The cut and settings can be changed meanwhile, but another
  file cannot be opened.
- **Saved.** The name, size, length and how long it took; "Show in folder",
  "Open" and "Copy"; what the source's fate is, or the question about it; a
  warning when the length is off. The cross or Esc closes it.
- **Something changed since.** "Export" is back, with the last file and "Show in
  folder" under it. Opening another file clears that. An unanswered question
  about the source then leaves the source where it is.
- **Failed.** The reason, "Try again", "Choose a folder" (it takes the place of
  the folder that failed), "Open the log" and "Copy report". A file that came
  out over the limit is kept or deleted there; until then no new export starts,
  and opening another file or closing the window deletes it.

The transitions take 120 to 300 ms and are left out when animations are off in
Windows or in the settings. At rest nothing is redrawn.

### When the export is done

- Before an export the free space is checked on every disk the file goes to:
  the expected size plus 10 %. Without it the export does not start: "Not
  enough room on E:: about 1.2 GB needed, 0.8 GB free".
- The file is written as `.framecut-<pid>-<n>.tmp` next to its final name and
  renamed only when it is complete; on an error or cancel it is deleted.
  Unfinished files of a program that crashed are deleted from the export
  folders at the next start (only when no process with that id runs).
- The finished file is read back with ffprobe and its length compared with
  the fragment (within 0.3 s, or a frame when frames are longer). A difference
  is a warning only; the file stays.
- While exporting or compressing, the taskbar button shows the progress. If
  the window is in the background when the file is ready, the button blinks
  and a Windows notification says "Export done: <name>, <size>" (or that it
  failed). Turn it off in Settings → Export → "Notify when done"; "Sound when
  done" is there too (off by default).

### Clipboard

After an export the finished file (under its final name) is put on the
clipboard as a file: press Ctrl+V in Explorer, Discord, Telegram or an e-mail.
Settings → General → "Copy the file to the clipboard after export" turns it off (on by
default; also a tick in the "Export" panel). "📋 Copy file" copies the last
result again; any file in the file panel can be copied from its context menu.

On Windows this is `CF_HDROP` plus "Preferred DropEffect = copy", written on
`windows-sys`; macOS uses `osascript`; Linux uses `wl-copy` or `xclip`. A busy
clipboard is retried 10 times, 40 ms apart.

### Audio tracks

Each track on the timeline has its name (a click turns it on or off) and a
volume slider in decibels, −60 to +12 dB, with a level meter (double click
for 0 dB); in the Audio card of the export panel the volume can also be typed.
A track that may clip is marked. Settings → Playback → "Volume units" switches
to percent. The preview plays the enabled tracks at their volume.

- **Mix into one** (default): the enabled tracks are mixed into one, peaks
  held by a limiter, no clipping. Discord, browsers and players that only play
  the first track hear everything.
- **Keep separate**: each enabled track is kept as its own.

A mono track (usually the microphone) goes to both channels at full volume.

### Timeline and playback

- **Waveforms** are normalized by default: each track is drawn so its loudest
  point is at 90 % of the height (at most 32 times taller; silence stays
  silent). By the track's name is the factor ("×3.2"); a click switches
  "Normalized / Normal" for all tracks (also in Settings → Appearance). The
  sound is not changed. Thin red marks at the top and bottom of a track show
  where its sound, at its volume, reaches full scale and will clip.
- The selection is a frame around the picture and all sound tracks, with a
  handle inside each end. Narrower than 52 points, the handles step outside the
  frame and take its colour; they go back in at 60, so nothing flickers in
  between. A handle grows in 120 ms under the mouse and shrinks after it; while
  dragged it stays large. The handles are grabbed only about their ends (±9 points, 12
  outwards when they stand outside) and keep their distance to the mouse: a
  click alone moves nothing. The accent part of the thin strip over the ruler
  (there while the left panel is) drags the whole selection: its length stays,
  and in Fast its start snaps to keyframes. While the selection or an end is
  dragged, its length is shown over its right end. Everywhere else over the
  tracks and the ruler scrubs.
- "Smooth timeline scrolling" (Settings → Appearance, beta, off by default):
  zooming with the wheel, scrolling and following the playhead glide into place
  in 120 ms, at most 60 frames a second; the point under the mouse stays there
  while zooming. What is dragged follows the mouse at once. Needs "Interface
  animations".
- Play and Space play the selection: from its start if the playhead is outside
  it or on its end, else from the playhead. Playback stops at the end; with
  "Loop" it goes on from the start without a pause. Settings → Playback →
  "Where playback starts" can make it always the start or always the playhead.
  With "Play the selection" off (on by
  default) the whole file plays from the playhead.
- Moving the playhead while playing keeps playing from the new place
  ("Keep playing after seeking", on by default).
- **Time in frames**: positions read `mm:ss:ff`, ff being the frame within
  the second (exact for 29.97 and 59.94 fps, no drop-frame). Variable frame
  rate videos stay in milliseconds; Settings → Playback → "Time format"
  switches to `mm:ss.mmm`. Zoomed in, the ruler is marked in frames, and
  "Selected" gives seconds and the number of frames. A click on the time under
  the player lets you type one: `01:23:12`, `01:23.500`, `83` (seconds) or
  `2218f` (a frame number).
- **Speed**: a slider of fixed steps (0.1×, 0.25×, 0.5×, 1×, 1.5×, 2×, 4×,
  10×, evenly apart) and a field for any speed from 0.1× to 10×. Up to 4× the
  sound keeps its pitch (`atempo`); above 4× playback is silent: a
  crossed loudspeaker stands in the field. J and L go a step of the scale at a
  time. When decoding falls behind, frames are skipped so the picture stays with
  the clock.
- **Preview quality** (Settings → General → Performance): Auto (default; as
  large as the preview, a step down to 720p or 480p while frames come late),
  High, Medium (720p, bicubic) or Low (480p). The export is not affected.
- **Previous / next file** buttons by the player (Ctrl+← / Ctrl+→) go through
  the videos of the same folder by name, as Explorer sorts them, or by date
  (Settings → Playback → "File switching order"). Each file's selection,
  playhead and tracks are kept until the program closes.
- **Undo and redo** (Ctrl+Z; Ctrl+Y or Ctrl+Shift+Z) of the selection: its ends
  set by keys or dragged, the whole of it dragged (a drag is one step), its
  start moved to a keyframe by "Fast". The last 200 steps of each file are kept
  until the program closes. The timeline scrolls to the selection if it is out
  of view. The playhead, the zoom, the tracks, the settings and work with files
  are not undone. In a text field the keys undo the text; while something is
  dragged or a window, a question or a menu is open they do nothing.
- The paused picture is decoded at the size it is shown (up to 3840) and drawn
  pixel for pixel, scaled with Lanczos; held on the timeline for 200 ms it
  becomes the exact frame.
- Stepping frame by frame forward reads from one ffmpeg that waits for the
  next step: 52 ms a step on 4K HEVC instead of 427 ms, 9 ms on 720p H.264
  instead of 78 ms. Hardware decoding is not used: for single frames it was
  slower (671 ms against 382 ms on 4K HEVC).
- "Keyframes" marks the keyframes once zoomed in enough. A file whose frames
  ffprobe cannot read is not asked about again until it changes on the disk or
  is opened anew.

### Accent color

Settings → Appearance → "Accent color": 24 colors, or any other with "Custom
color" (a square of shades, a bar of hues, or a code such as `#e9b44c`). It
colors the frame of the selection, its handles outside, its part of the strip
over the ruler, the plate with its length, the number of the fragment, and the
"Loop" and "Keyframes" icons when they are on, at once. Turn off "Accent on the
timeline only" under the colors (`accent_timeline_only`, on by default) to have
it also on the export button and the main button of each window, Play, the
chosen cell of a switch, what is switched on or ticked, the sliders and the
progress bars, which are white otherwise. A color too dark to be seen on the
window is shown lighter, in the same hue; the settings file (`accent` in
`config.toml`) keeps the one that was chosen. Warnings, "fits" and
the marks of clipping keep their own colors.

### Settings window

The ⚙ button or Ctrl+, (can be changed). Sections on the left: General, Export,
Playback, Hotkeys, Appearance, About; a search at the top (Ctrl+F) over names,
descriptions and key combinations. ↑/↓ switch sections; Esc closes the window
(or first closes an open list or the color picker, cancels a key being
recorded, a replace question or a confirmation). A changed row has "Reset". General → Data has the cache and
"Reset all settings" (with a confirmation): it resets the rows of the settings
window and the hotkeys, and keeps the language, export folders, mode, presets,
recent files and panel sizes. Changes are written to `config.toml` 0.4 s after
the last one and on exit. Old settings files are read without errors: what is
missing gets its default, and so do values the program does not know.

**Language**: Russian or English (General → "Language / Язык"). At first start
it follows Windows: Russian on a Russian system, English otherwise. Every text
is in `assets/lang/ru.json` and `en.json`.

### First-start hint

While no file is open, a "How it works" card with three steps shows over the
drop zone. "Got it", the cross and Esc put it away until the next start,
"Don't show again" for good (`onboarding_dismissed` in `config.toml`), and once
a file is opened it does not come back in that run. Keys and dropping files
work under it. To see it again: Settings → About → "Show the hint again".

## Hotkeys

Defaults:

| Key | Action |
|---|---|
| Space | Play / pause |
| ← / → | Frame back / forward (the step can be changed) |
| Shift+← / Shift+→ | Jump back / forward (5 s, can be changed) |
| Ctrl+← / Ctrl+→ | Previous / next file in the folder |
| I / O | Selection start / end at the playhead |
| Ctrl+Z | Undo the last change of the selection |
| Ctrl+Y or Ctrl+Shift+Z | Redo it |
| Home / End | To the selection start / end |
| Shift+L | Loop |
| Ctrl+E | Export |
| Ctrl+O | Open a file |
| Ctrl+, | Settings |
| Tab | Show / hide the side panels |
| M / Shift+M | Game (track 1) / microphone (track 2) on or off |
| Enter / Esc | Compact window: save / close |
| Mouse wheel over the timeline | Zoom around the mouse |
| Shift+wheel | Scroll the timeline |

Change them in Settings → Hotkeys (the wheel cannot be changed). Click a
combination: "Press a key…" appears and the next press (with Ctrl, Shift, Alt)
becomes the new one. Esc cancels, Backspace or Delete clear it. A combination
already in use offers "Replace" or "Cancel". They are stored in `[keybinds]` of
`config.toml`, one per action (`play_pause = "Space"`; an empty string means
none); actions missing from the file get their default.

## Where things are kept

On first start FrameCut copies QuickCut's settings
(`%APPDATA%\QuickCut\config\config.toml`) if it has none of its own, leaves
`migrated-from-quickcut.txt` and never does it again. The old folders are not
touched.

- Settings: `%APPDATA%\FrameCut\config\config.toml`.
- Cache: `%LOCALAPPDATA%\FrameCut\cache`. `media-v2\<key>` holds the
  thumbnails, waveform, frame index and packet sizes of one video (the key is a
  hash of its path, size and modification time), `list-v1` the thumbnails of
  the file list and "Recent", `encoders-v2.toml` which encoders work. The
  number in a name is the format's version: a new format gets a new folder.
  One limit covers it all, set in Settings → General → Data (250 MB – 2 GB,
  500 MB by default): past it, what was used longest ago goes first, never the
  open video. The size and "Clear" are there too. The 0.4 cache
  (`cache\<key>`, `FrameCut\thumbs`) is removed in the background at the
  first start of 0.5.
- Export logs: `%LOCALAPPDATA%\FrameCut\data\logs` ("Open ffmpeg log" after an
  error).
- Journal: `%APPDATA%\FrameCut\logs\framecut.log`, up to 5 files of 1 MB
  (`framecut.1.log` is the previous one). Info, warnings and errors: files
  opened, every ffmpeg and ffprobe run with its full command and exit code,
  the last 40 lines of its stderr on an error, disk errors; written by its own
  thread. A crash adds its message, place and backtrace and shows a window with
  "Copy report", "Open the journal folder" and "Close"; running ffmpeg
  processes are stopped and unfinished files removed. "Copy report" (also in
  the card of a failed export and Settings → About) puts on the clipboard the
  versions of FrameCut, Windows and ffmpeg, the encoder, the last ffmpeg
  command with the end of its stderr and the last journal lines, with the
  Windows user name in paths replaced by `%USERPROFILE%`.

## Development

```powershell
cargo test
cargo clippy --all-targets -- -D warnings
```

`crates/core` holds all the FFmpeg work and knows nothing of the interface;
`crates/app` is the window (egui/eframe). `crates/core/tests/ffmpeg.rs` makes
test videos (two tracks with 440 and 1000 Hz tones, H.264, HEVC in MKV with
B-frames, a rotated phone video, PCM in MKV, no audio; every frame encodes its
own number, so the tests check exactly which frame a cut starts on), exports
them and checks the results with ffprobe and the audio spectrum. Without FFmpeg
in `PATH` these tests are skipped. The clipboard test replaces the clipboard,
so it runs only by hand: `cargo test -p framecut-core clipboard -- --ignored`.
A long file is measured by hand:

```powershell
$env:FRAMECUT_LONG_FILE = 'D:\Videos\long recording.mp4'; cargo test --release -p framecut-core --test ffmpeg long_file -- --ignored --nocapture
```

Environment variables:

- `FRAMECUT_TRACE=1`: a trace of what happens (packet index reading, frame
  times while the mouse button is held, each step of Play).
- `FRAMECUT_PERF=1` (or Settings → Performance log): writes to
  `%APPDATA%\FrameCut\perf.log`, up to 1 MB before it starts over and the
  previous file is kept as `perf.old.log`. It records the time of each Play,
  preview frame, timeline and list thumbnail, waveform, frame index, export,
  encoder check, opening the sound device, creating the window and the first
  frame. A Play line gives milliseconds from the click (`ffmpeg_spawned`,
  `first_packet`, `first_frame_decoded`, `first_frame_shown`,
  `audio_started`), plus `seek_ms`, `hwaccel_init_ms` and `decoder_reused`. A
  negative value is a step done ahead, before the click.
- `FRAMECUT_RENDERER=wgpu`: draw with wgpu instead of OpenGL (glow), which
  shows the window about 0.3 s sooner and is the default; FrameCut falls back
  to wgpu by itself when OpenGL does not start.
- `FRAMECUT_UPDATE_REPO=owner/repo`: the repository for the update check.

### Continuous integration and releases

`.github/workflows/ci.yml` runs `cargo fmt --check`, `cargo clippy -- -D
warnings` and `cargo test` on `windows-latest` for every push and pull request
(read-only token). `.github/workflows/release.yml` runs on a `v*` tag: it checks
that the tag matches the version in `Cargo.toml`, runs
`scripts\build-release.ps1` (the pinned FFmpeg 6.0, checked by size and
SHA-256), checks that every file is under 2 GB, and publishes a GitHub Release
with `FrameCut-<version>.zip`, `FrameCut-<version>-app.zip`, their `.sha256`,
`release-manifest.json` and the `CHANGELOG.md` section of that version
(`scripts\release-notes.ps1`). `CHANGELOG.md` is not in the repository, so the
notes come from the annotated tag's message, and `CHANGELOG.md` is made of them
before the build: "What's new" in the program shows the same text. The build
fails when the tag has notes and the program would not show them
(`FRAMECUT_RELEASE_NOTES` in `crates/app/build.rs`, `-Notes` of
`build-release.ps1`). The self-update reads the manifest: when the
`ffmpeg.exe` and `ffprobe.exe` next to the program have the SHA-256 it names,
it downloads the small `-app.zip`; otherwise, or without a manifest, the full
zip. Only
this workflow may write (`contents: write`), with the token GitHub gives the
run; no secrets are stored. To release:

```powershell
git tag -a v0.7.0 -F notes.txt --cleanup=verbatim
git push origin v0.7.0
```

`scripts\make-test-videos.ps1` makes a similar set of files in `testdata\`
for trying the program by hand. `scripts\check-menu\check-menu.ps1` checks the
context menu the way Explorer builds it; run it in a normal PowerShell window.

### Playback latency

The player gets ready ahead: 60 ms after the playhead stops, ffmpeg starts for
the picture and the sound and fills small buffers (0.5 s of sound, 4 frames).
Pause stops nothing: the sound fades out in 5 ms, the processes wait, and Play
goes on from the same place. The sound device is opened once, after the window
shows; in shared mode Windows gives it a 10 ms buffer and about 32 ms of
output latency.

```powershell
.\target\release\framecut.exe --bench-latency "video.mp4" | Out-Host
```

runs 20 Play/Pause cycles in place, Play right after and a second after a
seek, checks the drift after 50 cycles, the playback speed, and that no ffmpeg
is left.
