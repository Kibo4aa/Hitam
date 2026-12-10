# Hitam — Multi-Format Video Player & Lossless Trimmer

[![License: MIT](https://img.shields.io/badge/License-MIT-38BDF8.svg)](LICENSE)
[![Platform: Windows x64](https://img.shields.io/badge/Platform-Windows%20x64-0EA5E9.svg)](https://github.com/Kibo4aa/Hitam/releases)

Pemutar video **open-source**, super ringan, startup instan, dan minim RAM untuk Windows berbasis **Rust + Native Win32 + `libmpv` Direct3D 11 Zero-Copy (`d3d11va`)**, lengkap dengan fitur **Trim Lossless** (menjaga bitrate & resolusi asli tanpa re-encode), UI ultra-minimalis bergaya **Adobe After Effects CS6**, serta **auto-update langsung dari GitHub Releases**.

### Performa Ringan (Native Win32 + D3D11)
- **Ukuran `hitam.exe`:** ~1.5 MB (tanpa Electron, tanpa WebView, tanpa OpenGL/CUDA overhead)
- **Startup instan:** ~60 ms buka jendela (`libmpv` dimuat secara *lazy* saat file dibuka)
- **RAM Idle:** ~4.6 MB Private Working Set
- **Playback 1080p 8 Mbps:** ~90 MB Private Working Set, **~0.4% CPU** via zero-copy `d3d11va` Direct Flip (0 stuttering)

---

## Unduh & Pasang (Windows MSI)
1. Buka halaman **[Releases](https://github.com/Kibo4aa/Hitam/releases/latest)**.
2. Unduh **`Hitam-<versi>-x64.msi`** lalu klik ganda untuk memasang.
3. Installer MSI otomatis memasang `hitam.exe` + `libmpv-2.dll`, membuat pintasan Start Menu & Desktop, dan mendaftarkan **Hitam** secara resmi ke **Windows Settings → Apps → Default apps** serta menu *Open with*.
4. Untuk menjadikan Hitam sebagai pemutar video utama Windows, buka menu **`Video` → `Jadikan Pemutar Default...`** di dalam aplikasi (langsung membuka halaman Hitam di Windows Default Apps).

> **Catatan Fitur Trim Lossless:** Hitam otomatis mendeteksi `ffmpeg.exe` & `ffprobe.exe` yang sudah terpasang di PC Anda (`PATH`, WinGet, Shutter Encoder, dll.), atau Anda cukup menaruh `ffmpeg.exe` di folder instalasi Hitam.

---

## Fitur Utama
- **Multi-format lengkap (`libmpv`)**: MP4, MKV, AVI, MOV, WebM, FLV, WMV, TS/M2TS, HEVC/H.265, AV1, VP9, FLAC, Opus, subtitle `.srt`/`.ass` (termasuk styled anime subs), 4K/HDR, dan URL stream.
- **Hardware Decoding (`d3d11va` Zero-Copy)**: Memanfaatkan GPU Direct3D 11 Direct Flip agar CPU tetap sangat rendah (~0.4%) dan hemat memori tanpa stutter.
- **Trim Lossless (`-c copy`)**:
  - Timeline interaktif dengan handle **In (`B`)** dan **Out (`N`)** yang bisa digeser sambil melihat preview frame langsung.
  - Mode default **Lossless Copy (`-c copy`)** — instan tanpa re-encode, **100% bitrate, resolusi, codec, audio, subtitle, dan font MKV asli terjaga**.
  - Mode opsional **Presisi Frame** — potong tepat di luar keyframe sambil mempertahankan resolusi asli & menyamakan bitrate sumber.
  - **Loop Preview Trim (`L`)** & verifikasi otomatis resolusi/bitrate hasil potongan melalui `ffprobe`.
- **Auto-Update Terhubung ke GitHub Releases**:
  - Memeriksa rilis terbaru secara otomatis di latar belakang saat aplikasi dibuka (dan bisa dicek manual lewat menu **`Help` → `Cek Update GitHub`**).
  - Jika ada versi baru di GitHub, muncul notifikasi beserta changelog + tombol **Unduh & Pasang Update (.msi)** satu klik yang mengunduh installer baru dan langsung memutakhirkan instalasi yang ada.
- **UI Ultra-Minimalis Bergaya Adobe After Effects CS6**: Panel grafit gelap berbevel 1px, menu bar ringkas (`File / Video / Help`), readout LCD timecode biru AE, Time Ruler + CTI scrubber + Work Area bar yang bisa digeser penuh, serta dock `List` & `Info` yang dapat ditutup agar area video lega.

---

## Pintasan Keyboard
| Tombol | Aksi |
|---|---|
| `Space` | Play / Pause |
| `←` / `→` | Mundur / Maju 5 detik (`Shift` = ±1 dtk, `Ctrl` = ±1 frame) |
| `,` / `.` atau `PgUp` / `PgDn` | Mundur / Maju 1 frame |
| `B` / `I` | Set Work Area Start (Trim In) |
| `N` / `O` | Set Work Area End (Trim Out) |
| `L` | Loop Preview Work Area |
| `Ctrl+E` | Render / Simpan Trim Lossless |
| `T` | Buka / Tutup Panel Trim Deck |
| `↑` / `↓` / Scroll | Volume +5% / -5% |
| `M` | Mute / Unmute |
| `[` / `]` / `Backspace` | Kecepatan putar -0.25x / +0.25x / Reset 1.0x |
| `F` / `F11` / Double-Click | Fullscreen |
| `P` / `Tab` | Panel Project (Playlist) / Panel Info & Specs |
| `S` / `Z` / `X` | Toggle Subtitle / Delay Subtitle -0.1s / +0.1s |
| `R` | Putar video 90° |
| `F12` | Snapshot PNG (lossless) |
| `Ctrl+O` / `Ctrl+U` | Import Footage (Buka File) / Buka URL Stream |
| `Ctrl+T` | Always on Top |

---

## Build dari Source Code
Prasyarat: **Rust stable (`x86_64-pc-windows-msvc`)** & Visual Studio C++ Build Tools.

```powershell
# 1. Unduh libmpv-2.dll resmi ke libs/mpv/
powershell -ExecutionPolicy Bypass -File .\scripts\fetch-libmpv.ps1

# 2. Jalankan aplikasi (mode release)
cargo run --release

# 3. Bangun installer Windows .msi (hasil di dist/Hitam-<versi>-x64.msi)
powershell -ExecutionPolicy Bypass -File .\scripts\build-msi.ps1
```

## Cara Merilis Update Baru (Auto-Update ke Pengguna)
1. Naikkan angka `version` di `Cargo.toml` (misal `0.1.0` → `0.2.0`).
2. Commit & push tag baru ke GitHub:
   ```powershell
   git commit -am "Release v0.2.0"
   git tag v0.2.0
   git push origin main --tags
   ```
3. GitHub Actions (`.github/workflows/release.yml`) otomatis membangun `Hitam-0.2.0-x64.msi` dan memublikasikannya ke GitHub Releases.
4. Semua pengguna Hitam versi lama akan langsung menerima **notifikasi pembaruan** saat membuka aplikasi!

---

## Lisensi & Pihak Ketiga
Kode sumber **Hitam** dirilis dengan lisensi **MIT** (lihat [LICENSE](LICENSE)).  
Paket installer MSI membundel `libmpv-2.dll` dari [mpv](https://mpv.io) / [shinchiro/mpv-winbuild-cmake](https://github.com/shinchiro/mpv-winbuild-cmake) (berlisensi LGPL/GPL) dan secara opsional memanggil `ffmpeg`/`ffprobe` dari [FFmpeg](https://ffmpeg.org) yang terpasang pada sistem pengguna.
