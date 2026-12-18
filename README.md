<p align="center">
  <img src="assets/hitam.png" alt="Hitam logo" width="128">
</p>

# Hitam — Video Player, Image Viewer & Lossless Trimmer

[![License: MIT](https://img.shields.io/badge/License-MIT-38BDF8.svg)](LICENSE)
[![Platform: Windows | macOS | Linux](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-0EA5E9.svg)](https://github.com/Kibo4aa/Hitam/releases)

An **open-source** video player and image viewer built with **Rust + `libmpv`**, with **lossless trimming** (keeps the original bitrate and resolution, no re-encode) and an ultra-minimal UI in the style of **Adobe After Effects CS6**.

| System | Front-end | Package |
|---|---|---|
| Windows x64 | Native Win32 + Direct3D 11 (very light) | `.msi` |
| macOS 15+ Apple Silicon | egui + OpenGL | `.dmg` |
| Linux x64 | egui + OpenGL | `.deb` |

### Lightweight (Windows, native Win32 + D3D11)
- **`hitam.exe` size:** ~3 MB (no Electron, no WebView, no OpenGL/CUDA overhead)
- **Instant startup:** the window opens in ~60 ms (`libmpv` is loaded lazily when a file is opened)
- **Idle RAM:** ~4.6 MB private working set
- **1080p 8 Mbps playback:** ~90 MB private working set, **~0.4% CPU** with zero-copy `d3d11va` direct flip (no stutter)

---

## Install on Windows
1. Open the **[Releases](https://github.com/Kibo4aa/Hitam/releases/latest)** page.
2. Download **`Hitam-<version>-x64.msi`** and double-click it.
3. The installer adds `hitam.exe`, `libmpv-2.dll`, and the built-in Windows Explorer video thumbnail provider (`hitam_thumb.dll`), creates Start menu and desktop shortcuts, and registers **Hitam** under **Windows Settings → Apps → Default apps** and in the *Open with* menu.
4. To make Hitam your default player, choose **`Video` → `Set as Default Player...`** in the app (it opens Hitam's page in Windows Default Apps). You can also toggle Windows Explorer thumbnails anytime under **`Video` → `Explorer Video Thumbnails`**.

## Install on macOS (Apple Silicon)
1. Download **`Hitam-<version>-macos-arm64.dmg`** from [Releases](https://github.com/Kibo4aa/Hitam/releases/latest), open it and drag **Hitam** to **Applications**. `libmpv` is included.
2. The app isn't notarized by Apple yet, so the first launch is blocked. Open **System Settings → Privacy & Security** and click **Open Anyway**, or run this in Terminal:
   ```sh
   xattr -dr com.apple.quarantine /Applications/Hitam.app
   ```
3. For trimming, install FFmpeg: `brew install ffmpeg`.

## Install on Linux (Ubuntu, Debian, Mint)
```sh
sudo apt install ./hitam_<version>_amd64.deb
```
`libmpv` is installed automatically from your distribution; FFmpeg (for trimming) is recommended.

> **About lossless trimming:** Hitam finds an `ffmpeg.exe` and `ffprobe.exe` already on your PC (`PATH`, WinGet, Shutter Encoder and others), or you can put `ffmpeg.exe` into Hitam's install folder.

---

## Features
- **Image viewer and editor**: PNG, JPG, BMP, WebP, TIFF and ICO (GIFs play as animations). Zoom and pan, **crop** with aspect ratios, rotate, flip, grayscale, 50% resize, undo, then save as PNG/JPG/WebP/BMP. The original file doesn't change unless you overwrite it when saving.
- **Plays almost anything (`libmpv`)**: MP4, MKV, AVI, MOV, WebM, FLV, WMV, TS/M2TS, HEVC/H.265, AV1, VP9, FLAC, Opus, `.srt`/`.ass` subtitles (including styled anime subs), 4K/HDR and stream URLs.
- **Windows Explorer video thumbnails**: bundles a native Rust `IThumbnailProvider` (`hitam_thumb.dll`) powered by `libmpv`, so `.mov` (including ProRes/QTRLE), `.mkv` (including 10-bit/OBS), `.webm`, `.flv`, `.avi`, `.ts`, `.m2ts`, and more show video thumbnails right inside File Explorer.
- **Hardware decoding (`d3d11va` zero-copy)**: Direct3D 11 direct flip keeps CPU very low (~0.4%) and memory small, without stutter.
- **Lossless trim (`-c copy`)**:
  - Interactive timeline with draggable **In (`B`)** and **Out (`N`)** handles and live frame preview.
  - Default **Lossless Copy (`-c copy`)** mode: instant, no re-encode, **original bitrate, resolution, codecs, audio, subtitles and MKV fonts kept**.
  - Optional **Frame Accurate** mode: cuts between keyframes while keeping the source resolution and matching its bitrate.
  - **Trim loop preview (`L`)** and an automatic resolution/bitrate check of the result with `ffprobe`.
- **Loop video**: the loop button next to the playback controls (or `L`) repeats the video without a gap. The choice is remembered, so every video you open loops until you turn it off.
- **Auto-update from GitHub Releases**:
  - Checks for a new release in the background at startup (or manually via **`Help` → `Check GitHub for Updates`** on Windows).
  - When there is one, you get the changelog. Windows downloads and installs the new `.msi` for you; macOS and Linux open the download page.
- **Minimal After Effects CS6 style UI**: beveled dark graphite panels, a compact menu bar (`File / Video / Help`), a blue AE timecode readout, a time ruler with CTI scrubber and draggable work area bar, and closable `List` and `Info` docks.

---

## Keyboard shortcuts
| Key | Action |
|---|---|
| `Space` | Play / Pause |
| `←` / `→` | Seek back / forward 5 s (`Shift` = ±1 s, `Ctrl` = ±1 frame) |
| `,` / `.` or `PgUp` / `PgDn` | Previous / next frame |
| `B` / `I` | Set trim In |
| `N` / `O` | Set trim Out |
| `L` | Loop the video (with the trim bar open: loop the In-Out range) |
| `Ctrl+E` | Save a lossless trim |
| `T` | Show / hide the trim bar |
| `↑` / `↓` / Scroll | Volume +5% / -5% |
| `M` | Mute / unmute |
| `[` / `]` / `Backspace` | Speed -0.25x / +0.25x / reset to 1.0x |
| `F` / `F11` / double-click | Fullscreen |
| `P` / `Tab` | Playlist panel / Info panel |
| `S` / `Z` / `X` | Toggle subtitles / subtitle delay -0.1 s / +0.1 s |
| `R` | Rotate the video 90° |
| `F12` | PNG snapshot (lossless) |
| `Ctrl+O` / `Ctrl+U` | Open a file / open a stream URL |
| `Ctrl+T` | Always on top |

### When viewing an image
| Key | Action |
|---|---|
| `←` / `→` / `Space` | Previous / next image |
| `C`, then `Enter` / `Esc` | Crop mode, apply / cancel |
| `R` / `Shift+R` | Rotate right / left |
| `H` / `V` | Flip horizontally / vertically |
| `0` / `1` | Fit window / 100% |
| Scroll, drag | Zoom, pan |
| `Ctrl+Z` / `Ctrl+S` | Undo / save |

On macOS, use `Cmd` instead of `Ctrl`.

---

## Build from source
Requirements: **stable Rust (`x86_64-pc-windows-msvc`)** and Visual Studio C++ Build Tools.

```powershell
# 1. Download the official libmpv-2.dll into libs/mpv/
powershell -ExecutionPolicy Bypass -File .\scripts\fetch-libmpv.ps1

# 2. Run the app (release mode)
cargo run --release

# 3. Build the Windows installer (output: dist/Hitam-<version>-x64.msi)
powershell -ExecutionPolicy Bypass -File .\scripts\build-msi.ps1
```

**macOS (Apple Silicon)**, needs the Xcode Command Line Tools:
```sh
brew install meson ninja pkgconf ffmpeg libass libplacebo little-cms2 dylibbundler
bash packaging/macos/build-dmg.sh        # output in dist/
# or for a quick try: brew install mpv && cargo run --release
```

**Linux**:
```sh
sudo apt install libmpv-dev libssl-dev pkg-config
cargo run --release
bash packaging/linux/build-deb.sh        # output in dist/
```

The macOS/Linux front-end also runs on Windows: `cargo run --features egui-ui`.

## Publishing a release (auto-update for users)
1. Bump `version` in `Cargo.toml` (for example `0.1.0` → `0.2.0`).
2. Commit and push a new tag:
   ```powershell
   git commit -am "Release v0.2.0"
   git tag v0.2.0
   git push origin main --tags
   ```
3. GitHub Actions (`.github/workflows/release.yml`) builds the `.msi`, `.dmg` and `.deb` and publishes them to GitHub Releases. To try a build without releasing, run the workflow manually (*Run workflow*) and download the files from *Artifacts*.
4. Everyone on an older Hitam gets an **update notification** when they open the app.

---

## License and third parties
Hitam's source code is released under the **MIT** license (see [LICENSE](LICENSE)).  
The macOS package bundles `libmpv` (built from mpv's official source) along with FFmpeg libraries from Homebrew (GPL). The `.deb` package uses your distribution's libraries.  
The Windows MSI bundles `libmpv-2.dll` from [mpv](https://mpv.io) / [shinchiro/mpv-winbuild-cmake](https://github.com/shinchiro/mpv-winbuild-cmake) (LGPL/GPL) and optionally calls `ffmpeg`/`ffprobe` from [FFmpeg](https://ffmpeg.org) installed on your system.
