# Hitam — Multi-Format Video Player & Lossless Trimmer

[![License: MIT](https://img.shields.io/badge/License-MIT-38BDF8.svg)](LICENSE)
[![Platform: Windows x64](https://img.shields.io/badge/Platform-Windows%20x64-0EA5E9.svg)](https://github.com/Kibo4aa/Hitam/releases)

Pemutar video **open-source**, ringan, cepat, dan minim RAM untuk Windows berbasis **Rust + `libmpv` + `egui` (OpenGL)**, lengkap dengan fitur **Trim Lossless** (menjaga bitrate & resolusi asli tanpa re-encode) serta **auto-update langsung dari GitHub Releases**.

---

## Unduh & Pasang (Windows MSI)
1. Buka halaman **[Releases](https://github.com/Kibo4aa/Hitam/releases/latest)**.
2. Unduh **`Hitam-<versi>-x64.msi`** lalu klik ganda untuk memasang.
3. Installer MSI otomatis memasang `hitam.exe` + `libmpv-2.dll`, membuat pintasan Start Menu & Desktop, dan mendaftarkan **Hitam** ke menu Windows *Open with*.

> **Catatan Fitur Trim Lossless:** Hitam otomatis mendeteksi `ffmpeg.exe` & `ffprobe.exe` yang sudah terpasang di PC Anda (`PATH`, WinGet, Shutter Encoder, dll.), atau Anda cukup menaruh `ffmpeg.exe` di folder instalasi Hitam.

---

## Fitur Utama
- **Multi-format lengkap (`libmpv`)**: MP4, MKV, AVI, MOV, WebM, FLV, WMV, TS/M2TS, HEVC/H.265, AV1, VP9, FLAC, Opus, subtitle `.srt`/`.ass` (termasuk styled anime subs), 4K/HDR, dan URL stream.
- **Hardware Decoding (`hwdec=auto-safe`)**: Memanfaatkan GPU Windows (D3D11VA/DXVA2/NVDEC) agar CPU tetap adem dan hemat memori.
- **Trim Lossless (`-c copy`)**:
  - Timeline interaktif dengan handle **In (`[`)** dan **Out (`]`)** yang bisa digeser sambil melihat preview frame langsung.
  - Mode default **Lossless Copy (`-c copy`)** — instan tanpa re-encode, **100% bitrate, resolusi, codec, audio, subtitle, dan font MKV asli terjaga**.
  - Mode opsional **Presisi Frame** — potong tepat di luar keyframe sambil mempertahankan resolusi asli & menyamakan bitrate sumber.
  - **Loop Preview Trim (`L`)** & verifikasi otomatis resolusi/bitrate hasil potongan melalui `ffprobe`.
- **Auto-Update Terhubung ke GitHub Releases**:
  - Memeriksa rilis terbaru secara otomatis di latar belakang saat aplikasi dibuka (dan bisa dicek manual lewat menu `•••` → **Cek Pembaruan**).
  - Jika ada versi baru di GitHub, muncul notifikasi beserta changelog + tombol **Unduh & Pasang Update (.msi)** satu klik yang mengunduh installer baru dan langsung memutakhirkan instalasi yang ada.
- **UI Gelap Minimalis (Auto-Hide HUD)**: Kontrol otomatis sembunyi saat film diputar, Drag & Drop file/folder/subtitle, Playlist otomatis, multi-track Audio & Subtitle + sync delay, kecepatan putar `0.25x–4.0x`, dan Screenshot PNG lossless.

---

## Pintasan Keyboard
| Tombol | Aksi |
|---|---|
| `Space` | Play / Pause |
| `←` / `→` | Mundur / Maju 5 detik (`Shift` = ±1 dtk, `Ctrl` = ±30 dtk) |
| `,` / `.` | Mundur / Maju 1 frame |
| `↑` / `↓` / Scroll | Volume +5% / -5% |
| `M` | Mute / Unmute |
| `[` / `]` / `Backspace` | Kecepatan putar -0.25x / +0.25x / Reset 1.0x |
| `T` | Buka / Tutup Mode Trim |
| `I` / `O` | Set Trim In / Out ke posisi saat ini |
| `L` | Loop Preview rentang Trim |
| `F` / `F11` / Double-Click | Fullscreen |
| `P` | Buka / Tutup Playlist |
| `Tab` | Overlay Info Codec & Bitrate |
| `S` / `Z` / `X` | Toggle Subtitle / Delay Subtitle -0.1s / +0.1s |
| `R` | Putar video 90° |
| `F12` | Screenshot PNG (lossless) |
| `Ctrl+O` / `Ctrl+U` | Buka File / Buka URL Stream |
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
