use crate::player::WakeupSignal;
use serde::Deserialize;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrimMode {
    /// Stream copy (`-c copy`): instant, zero quality loss, 100% original bitrate & resolution.
    LosslessCopy,
    /// Frame-accurate re-encode matching original resolution & bitrate, audio/subtitles copied losslessly.
    FrameAccurateMatchBitrate,
}

#[allow(dead_code)]
impl TrimMode {
    pub fn label(&self) -> &'static str {
        match self {
            TrimMode::LosslessCopy => "Lossless Copy (100% Bitrate & Resolusi Asli • Instan)",
            TrimMode::FrameAccurateMatchBitrate => "Presisi Frame (Bitrate & Resolusi Disamakan)",
        }
    }

    pub fn short_label(&self) -> &'static str {
        match self {
            TrimMode::LosslessCopy => "Lossless (-c copy)",
            TrimMode::FrameAccurateMatchBitrate => "Presisi Frame",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ProbeSummary {
    pub width: i64,
    pub height: i64,
    pub video_codec: String,
    pub audio_codec: String,
    pub video_bitrate_bps: u64,
    pub overall_bitrate_bps: u64,
    pub duration_secs: f64,
    pub file_size_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct TrimRequest {
    pub input_path: PathBuf,
    pub output_path: PathBuf,
    pub start_secs: f64,
    pub end_secs: f64,
    pub mode: TrimMode,
    pub include_subtitles: bool,
    pub fallback_video_bitrate_bps: Option<u64>,
    pub fallback_video_codec: Option<String>,
}

#[derive(Debug, Clone)]
pub enum TrimStatus {
    Idle,
    Running {
        progress: f32,
        speed: String,
        elapsed_secs: f64,
    },
    Done {
        output_path: PathBuf,
        elapsed_secs: f64,
        output_size_bytes: u64,
        probe: Option<ProbeSummary>,
        #[allow(dead_code)]
        mode: TrimMode,
    },
    Failed {
        error: String,
    },
    Cancelled,
}

pub struct TrimController {
    pub ffmpeg_path: Option<PathBuf>,
    pub ffprobe_path: Option<PathBuf>,
    pub status: Arc<Mutex<TrimStatus>>,
    cancel_flag: Arc<AtomicBool>,
}

impl TrimController {
    pub fn new() -> Self {
        let ffmpeg_path = find_ffmpeg();
        let ffprobe_path = find_ffprobe(ffmpeg_path.as_deref());
        Self {
            ffmpeg_path,
            ffprobe_path,
            status: Arc::new(Mutex::new(TrimStatus::Idle)),
            cancel_flag: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn is_running(&self) -> bool {
        matches!(
            self.current_status(),
            TrimStatus::Running { .. }
        )
    }

    pub fn current_status(&self) -> TrimStatus {
        self.status
            .lock()
            .map(|s| s.clone())
            .unwrap_or(TrimStatus::Idle)
    }

    pub fn reset_status(&self) {
        if let Ok(mut s) = self.status.lock() {
            if !matches!(*s, TrimStatus::Running { .. }) {
                *s = TrimStatus::Idle;
            }
        }
    }

    pub fn cancel(&self) {
        self.cancel_flag.store(true, Ordering::Release);
    }

    pub fn start_trim(&self, req: TrimRequest, wakeup: Arc<WakeupSignal>) {
        let Some(ffmpeg) = self.ffmpeg_path.clone() else {
            if let Ok(mut s) = self.status.lock() {
                *s = TrimStatus::Failed {
                    error: if cfg!(windows) {
                        "ffmpeg.exe tidak ditemukan. Install FFmpeg atau letakkan ffmpeg.exe di samping hitam.exe."
                    } else if cfg!(target_os = "macos") {
                        "FFmpeg tidak ditemukan. Pasang dengan: brew install ffmpeg"
                    } else {
                        "FFmpeg tidak ditemukan. Pasang dengan: sudo apt install ffmpeg"
                    }
                    .to_string(),
                };
            }
            return;
        };

        if req.end_secs <= req.start_secs + 0.05 {
            if let Ok(mut s) = self.status.lock() {
                *s = TrimStatus::Failed {
                    error: "Rentang trim terlalu pendek (End harus lebih besar dari Start)."
                        .to_string(),
                };
            }
            return;
        }

        self.cancel_flag.store(false, Ordering::Release);
        let cancel_flag = Arc::clone(&self.cancel_flag);
        let status_arc = Arc::clone(&self.status);
        let ffprobe = self.ffprobe_path.clone();

        if let Ok(mut s) = status_arc.lock() {
            *s = TrimStatus::Running {
                progress: 0.0,
                speed: String::new(),
                elapsed_secs: 0.0,
            };
        }

        std::thread::spawn(move || {
            let started_at = Instant::now();
            let target_duration = (req.end_secs - req.start_secs).max(0.1);

            // Probe source if needed for FrameAccurateMatchBitrate
            let source_probe = if req.mode == TrimMode::FrameAccurateMatchBitrate {
                ffprobe
                    .as_deref()
                    .and_then(|p| probe_file(p, &req.input_path))
            } else {
                None
            };

            let args = build_ffmpeg_args(&req, source_probe.as_ref());

            let mut cmd = Command::new(&ffmpeg);
            cmd.args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());

            #[cfg(windows)]
            cmd.creation_flags(CREATE_NO_WINDOW);

            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    if let Ok(mut s) = status_arc.lock() {
                        *s = TrimStatus::Failed {
                            error: format!("Gagal menjalankan ffmpeg: {}", e),
                        };
                    }
                    wakeup.notify();
                    return;
                }
            };

            // Read stderr in helper thread so the pipe never blocks.
            let stderr_handle = child.stderr.take().map(|stderr| {
                std::thread::spawn(move || {
                    let reader = BufReader::new(stderr);
                    let mut lines = Vec::new();
                    for line in reader.lines().map_while(Result::ok) {
                        lines.push(line);
                        if lines.len() > 40 {
                            lines.remove(0);
                        }
                    }
                    lines.join("\n")
                })
            });

            // Parse `-progress pipe:1` key=value stream from stdout.
            if let Some(stdout) = child.stdout.take() {
                let reader = BufReader::new(stdout);
                let mut cur_speed = String::new();
                let mut cur_progress = 0.0f32;

                for line in reader.lines().map_while(Result::ok) {
                    if cancel_flag.load(Ordering::Acquire) {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = std::fs::remove_file(&req.output_path);
                        if let Ok(mut s) = status_arc.lock() {
                            *s = TrimStatus::Cancelled;
                        }
                        wakeup.notify();
                        return;
                    }

                    if let Some(val) = line.strip_prefix("out_time_us=") {
                        if let Ok(us) = val.trim().parse::<i64>() {
                            let secs = (us as f64) / 1_000_000.0;
                            cur_progress = (secs / target_duration).clamp(0.0, 0.99) as f32;
                        }
                    } else if let Some(val) = line.strip_prefix("out_time_ms=") {
                        // Note: in FFmpeg progress output, out_time_ms is actually microseconds!
                        if let Ok(us) = val.trim().parse::<i64>() {
                            let secs = (us as f64) / 1_000_000.0;
                            cur_progress = (secs / target_duration).clamp(0.0, 0.99) as f32;
                        }
                    } else if let Some(val) = line.strip_prefix("speed=") {
                        cur_speed = val.trim().to_string();
                    } else if line.starts_with("progress=") {
                        if let Ok(mut s) = status_arc.lock() {
                            *s = TrimStatus::Running {
                                progress: cur_progress,
                                speed: cur_speed.clone(),
                                elapsed_secs: started_at.elapsed().as_secs_f64(),
                            };
                        }
                        wakeup.notify();
                    }
                }
            }

            let wait_res = child.wait();
            let stderr_text = stderr_handle
                .and_then(|h| h.join().ok())
                .unwrap_or_default();

            if cancel_flag.load(Ordering::Acquire) {
                let _ = std::fs::remove_file(&req.output_path);
                if let Ok(mut s) = status_arc.lock() {
                    *s = TrimStatus::Cancelled;
                }
                wakeup.notify();
                return;
            }

            match wait_res {
                Ok(exit) if exit.success() => {
                    let output_size = std::fs::metadata(&req.output_path)
                        .map(|m| m.len())
                        .unwrap_or(0);
                    let out_probe = ffprobe
                        .as_deref()
                        .and_then(|p| probe_file(p, &req.output_path));
                    if let Ok(mut s) = status_arc.lock() {
                        *s = TrimStatus::Done {
                            output_path: req.output_path.clone(),
                            elapsed_secs: started_at.elapsed().as_secs_f64(),
                            output_size_bytes: output_size,
                            probe: out_probe,
                            mode: req.mode,
                        };
                    }
                }
                Ok(exit) => {
                    let detail = stderr_text
                        .lines()
                        .rev()
                        .find(|l| !l.trim().is_empty())
                        .unwrap_or("FFmpeg berhenti dengan error.")
                        .to_string();
                    if let Ok(mut s) = status_arc.lock() {
                        *s = TrimStatus::Failed {
                            error: format!("FFmpeg exit {:?}: {}", exit.code(), detail),
                        };
                    }
                }
                Err(e) => {
                    if let Ok(mut s) = status_arc.lock() {
                        *s = TrimStatus::Failed {
                            error: format!("Gagal menunggu proses FFmpeg: {}", e),
                        };
                    }
                }
            }

            wakeup.notify();
        });
    }
}

pub fn build_ffmpeg_args(req: &TrimRequest, source_probe: Option<&ProbeSummary>) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".to_string(),
        "-y".to_string(),
        "-progress".to_string(),
        "pipe:1".to_string(),
        "-nostats".to_string(),
    ];

    let start_str = format!("{:.3}", req.start_secs.max(0.0));
    let end_str = format!("{:.3}", req.end_secs.max(req.start_secs));
    let duration_str = format!("{:.3}", (req.end_secs - req.start_secs).max(0.05));

    let out_ext = req
        .output_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let in_ext = req
        .input_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    match req.mode {
        TrimMode::LosslessCopy => {
            // Input-side -ss and -to: instant keyframe seek + exact stop timestamp, zero re-encoding.
            args.extend([
                "-ss".to_string(),
                start_str,
                "-to".to_string(),
                end_str,
                "-i".to_string(),
                req.input_path.to_string_lossy().into_owned(),
                "-map".to_string(),
                "0:v".to_string(),
                "-map".to_string(),
                "0:a?".to_string(),
            ]);

            if req.include_subtitles {
                args.extend(["-map".to_string(), "0:s?".to_string()]);
                // Keep embedded font attachments when output is Matroska (.mkv/.mks)
                if matches!(out_ext.as_str(), "mkv" | "mks") {
                    args.extend(["-map".to_string(), "0:t?".to_string()]);
                }
            }

            args.extend([
                "-dn".to_string(),
                "-c".to_string(),
                "copy".to_string(),
                "-avoid_negative_ts".to_string(),
                "make_zero".to_string(),
            ]);

            if req.include_subtitles
                && matches!(out_ext.as_str(), "mp4" | "m4v" | "mov")
                && !matches!(in_ext.as_str(), "mp4" | "m4v" | "mov")
            {
                // SubRip/ASS copied into MP4 often requires mov_text to avoid muxer errors.
                args.extend(["-c:s".to_string(), "mov_text".to_string()]);
            }
        }
        TrimMode::FrameAccurateMatchBitrate => {
            // Fast seek before -i, frame-accurate trim with -t, matching original resolution & bitrate.
            args.extend([
                "-ss".to_string(),
                start_str,
                "-i".to_string(),
                req.input_path.to_string_lossy().into_owned(),
                "-t".to_string(),
                duration_str,
                "-map".to_string(),
                "0:v:0".to_string(),
                "-map".to_string(),
                "0:a?".to_string(),
            ]);

            if req.include_subtitles {
                args.extend(["-map".to_string(), "0:s?".to_string()]);
                if matches!(out_ext.as_str(), "mkv" | "mks") {
                    args.extend(["-map".to_string(), "0:t?".to_string()]);
                }
            }

            let codec_hint = source_probe
                .map(|p| p.video_codec.as_str())
                .or(req.fallback_video_codec.as_deref())
                .unwrap_or("h264")
                .to_ascii_lowercase();

            let encoder = if codec_hint.contains("hevc") || codec_hint.contains("265") {
                "libx265"
            } else if codec_hint.contains("vp9") && out_ext == "webm" {
                "libvpx-vp9"
            } else {
                "libx264"
            };

            let target_bps = source_probe
                .and_then(|p| {
                    if p.video_bitrate_bps > 100_000 {
                        Some(p.video_bitrate_bps)
                    } else if p.overall_bitrate_bps > 200_000 {
                        Some(p.overall_bitrate_bps.saturating_sub(192_000))
                    } else {
                        None
                    }
                })
                .or(req.fallback_video_bitrate_bps.filter(|&b| b > 100_000));

            args.extend([
                "-dn".to_string(),
                "-c:v".to_string(),
                encoder.to_string(),
                "-preset".to_string(),
                "medium".to_string(),
            ]);

            if let Some(bps) = target_bps {
                let kbps = (bps / 1000).max(250);
                let max_kbps = (kbps as f64 * 1.25) as u64;
                let buf_kbps = kbps * 2;
                args.extend([
                    "-b:v".to_string(),
                    format!("{}k", kbps),
                    "-maxrate".to_string(),
                    format!("{}k", max_kbps),
                    "-bufsize".to_string(),
                    format!("{}k", buf_kbps),
                ]);
            } else {
                // High-fidelity fallback if bitrate could not be probed.
                args.extend(["-crf".to_string(), "16".to_string()]);
            }

            args.extend(["-c:a".to_string(), "copy".to_string()]);
            if req.include_subtitles {
                if matches!(out_ext.as_str(), "mp4" | "m4v" | "mov")
                    && !matches!(in_ext.as_str(), "mp4" | "m4v" | "mov")
                {
                    args.extend(["-c:s".to_string(), "mov_text".to_string()]);
                } else {
                    args.extend(["-c:s".to_string(), "copy".to_string()]);
                }
            }
        }
    }

    if matches!(out_ext.as_str(), "mp4" | "mov" | "m4v") {
        args.extend(["-movflags".to_string(), "+faststart".to_string()]);
    }

    args.push(req.output_path.to_string_lossy().into_owned());
    args
}

pub fn suggested_trim_output_path(input: &Path, start_secs: f64, end_secs: f64) -> PathBuf {
    let parent = input.parent().unwrap_or_else(|| Path::new("."));
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("video");
    let ext = input
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("mp4");

    let start_tag = format_filename_timestamp(start_secs);
    let end_tag = format_filename_timestamp(end_secs);
    parent.join(format!("{}_trim_{}-{}.{}", stem, start_tag, end_tag, ext))
}

fn format_filename_timestamp(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{:02}h{:02}m{:02}s", h, m, s)
    } else {
        format!("{:02}m{:02}s", m, s)
    }
}

pub fn probe_file(ffprobe: &Path, media_path: &Path) -> Option<ProbeSummary> {
    let mut cmd = Command::new(ffprobe);
    cmd.args([
        "-v",
        "quiet",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
    ])
    .arg(media_path)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }

    #[derive(Deserialize)]
    struct FfprobeOut {
        #[serde(default)]
        streams: Vec<FfprobeStream>,
        #[serde(default)]
        format: Option<FfprobeFormat>,
    }

    #[derive(Deserialize)]
    struct FfprobeStream {
        codec_type: Option<String>,
        codec_name: Option<String>,
        width: Option<i64>,
        height: Option<i64>,
        bit_rate: Option<String>,
    }

    #[derive(Deserialize)]
    struct FfprobeFormat {
        duration: Option<String>,
        size: Option<String>,
        bit_rate: Option<String>,
    }

    let parsed: FfprobeOut = serde_json::from_slice(&output.stdout).ok()?;
    let mut summary = ProbeSummary::default();

    if let Some(fmt) = parsed.format {
        summary.duration_secs = fmt
            .duration
            .as_deref()
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0);
        summary.file_size_bytes = fmt
            .size
            .as_deref()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        summary.overall_bitrate_bps = fmt
            .bit_rate
            .as_deref()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
    }

    for stream in parsed.streams {
        match stream.codec_type.as_deref() {
            Some("video") if summary.width == 0 => {
                summary.width = stream.width.unwrap_or(0);
                summary.height = stream.height.unwrap_or(0);
                summary.video_codec = stream.codec_name.unwrap_or_default();
                summary.video_bitrate_bps = stream
                    .bit_rate
                    .as_deref()
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0);
            }
            Some("audio") if summary.audio_codec.is_empty() => {
                summary.audio_codec = stream.codec_name.unwrap_or_default();
            }
            _ => {}
        }
    }

    Some(summary)
}

pub fn find_ffmpeg() -> Option<PathBuf> {
    let exe_name = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    let mut candidates = Vec::new();

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(exe_name));
            candidates.push(dir.join("libs").join("ffmpeg").join(exe_name));
            if let Some(root) = dir.parent().and_then(|p| p.parent()) {
                candidates.push(root.join("libs").join("ffmpeg").join(exe_name));
                candidates.push(root.join(exe_name));
            }
        }
    }

    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("libs").join("ffmpeg").join(exe_name));
        candidates.push(cwd.join(exe_name));
    }

    // Search PATH
    if let Some(path_env) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_env) {
            candidates.push(dir.join(exe_name));
        }
    }

    // Common Windows install locations
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            candidates.push(
                PathBuf::from(&local)
                    .join("Microsoft")
                    .join("WinGet")
                    .join("Links")
                    .join("ffmpeg.exe"),
            );
        }
        candidates.push(PathBuf::from(
            r"C:\Program Files\Shutter Encoder\app\Library\ffmpeg.exe",
        ));
        candidates.push(PathBuf::from(r"C:\Program Files\File Converter\ffmpeg.exe"));
        candidates.push(PathBuf::from(r"C:\ffmpeg\bin\ffmpeg.exe"));
        candidates.push(PathBuf::from(r"C:\Program Files\ffmpeg\bin\ffmpeg.exe"));
        candidates.push(PathBuf::from(r"C:\ProgramData\chocolatey\bin\ffmpeg.exe"));
    }

    // Aplikasi GUI di Mac tidak mewarisi PATH terminal, jadi lokasi Homebrew dicek langsung
    #[cfg(target_os = "macos")]
    {
        candidates.push(PathBuf::from("/opt/homebrew/bin/ffmpeg"));
        candidates.push(PathBuf::from("/usr/local/bin/ffmpeg"));
    }

    candidates.into_iter().find(|p| p.is_file())
}

pub fn find_ffprobe(ffmpeg_path: Option<&Path>) -> Option<PathBuf> {
    let exe_name = if cfg!(windows) {
        "ffprobe.exe"
    } else {
        "ffprobe"
    };

    if let Some(ffmpeg) = ffmpeg_path {
        if let Some(parent) = ffmpeg.parent() {
            let sibling = parent.join(exe_name);
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }

    if let Some(path_env) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_env) {
            let p = dir.join(exe_name);
            if p.is_file() {
                return Some(p);
            }
        }
    }

    None
}

pub fn reveal_in_explorer(path: &Path) {
    #[cfg(windows)]
    {
        let arg = format!("/select,{}", path.to_string_lossy());
        let _ = Command::new("explorer.exe").arg(arg).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg("-R").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = Command::new("xdg-open").arg(path.parent().unwrap_or(path)).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lossless_args_preserve_streams_and_faststart_only_for_mp4() {
        let req_mp4 = TrimRequest {
            input_path: PathBuf::from("clip.mp4"),
            output_path: PathBuf::from("clip_trim.mp4"),
            start_secs: 10.5,
            end_secs: 25.25,
            mode: TrimMode::LosslessCopy,
            include_subtitles: true,
            fallback_video_bitrate_bps: None,
            fallback_video_codec: None,
        };
        let args_mp4 = build_ffmpeg_args(&req_mp4, None);
        assert!(args_mp4.windows(2).any(|w| w == ["-c", "copy"]));
        assert!(args_mp4.windows(2).any(|w| w == ["-movflags", "+faststart"]));
        assert!(!args_mp4.contains(&"0:t?".to_string()));

        let req_mkv = TrimRequest {
            input_path: PathBuf::from("anime.mkv"),
            output_path: PathBuf::from("anime_trim.mkv"),
            start_secs: 1.0,
            end_secs: 5.0,
            mode: TrimMode::LosslessCopy,
            include_subtitles: true,
            fallback_video_bitrate_bps: None,
            fallback_video_codec: None,
        };
        let args_mkv = build_ffmpeg_args(&req_mkv, None);
        assert!(args_mkv.windows(2).any(|w| w == ["-c", "copy"]));
        assert!(!args_mkv.contains(&"+faststart".to_string()));
        assert!(args_mkv.windows(2).any(|w| w == ["-map", "0:t?"]));
    }

    #[test]
    fn end_to_end_lossless_trim_preserves_resolution_codec_and_bitrate() {
        let ffmpeg = find_ffmpeg().expect("ffmpeg.exe harus ditemukan untuk pengujian trim");
        let ffprobe = find_ffprobe(Some(&ffmpeg)).expect("ffprobe.exe harus ditemukan");

        let tmp_dir = std::env::temp_dir().join("hitam_trim_test");
        let _ = std::fs::create_dir_all(&tmp_dir);
        let src_path = tmp_dir.join("sample_src.mp4");
        let out_path = tmp_dir.join("sample_trimmed.mp4");
        let _ = std::fs::remove_file(&src_path);
        let _ = std::fs::remove_file(&out_path);

        // Generate 6s 1280x720 H.264 @ ~2500k + AAC test video with 1s GOP (keyint=30 @ 30fps)
        let mut gen_cmd = Command::new(&ffmpeg);
        gen_cmd.args([
            "-hide_banner",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1280x720:rate=30:duration=6",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=6",
            "-c:v",
            "libx264",
            "-g",
            "30",
            "-b:v",
            "2500k",
            "-c:a",
            "aac",
            "-b:a",
            "128k",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&src_path);
        let gen_out = gen_cmd.output().expect("gagal membuat video uji");
        assert!(
            gen_out.status.success(),
            "ffmpeg generate gagal: {}",
            String::from_utf8_lossy(&gen_out.stderr)
        );

        let src_probe = probe_file(&ffprobe, &src_path).expect("ffprobe source gagal");
        assert_eq!(src_probe.width, 1280);
        assert_eq!(src_probe.height, 720);
        assert_eq!(src_probe.video_codec, "h264");

        // Run our exact lossless trim builder for [1.0s .. 4.0s]
        let req = TrimRequest {
            input_path: src_path.clone(),
            output_path: out_path.clone(),
            start_secs: 1.0,
            end_secs: 4.0,
            mode: TrimMode::LosslessCopy,
            include_subtitles: true,
            fallback_video_bitrate_bps: None,
            fallback_video_codec: None,
        };
        let args = build_ffmpeg_args(&req, None);
        let trim_out = Command::new(&ffmpeg)
            .args(&args)
            .output()
            .expect("gagal menjalankan ffmpeg trim");
        assert!(
            trim_out.status.success(),
            "ffmpeg trim gagal: {}",
            String::from_utf8_lossy(&trim_out.stderr)
        );

        let out_probe = probe_file(&ffprobe, &out_path).expect("ffprobe output gagal");
        println!(
            "Source: {}x{} {} {} bps ({:.2}s) -> Trimmed: {}x{} {} {} bps ({:.2}s)",
            src_probe.width,
            src_probe.height,
            src_probe.video_codec,
            src_probe.video_bitrate_bps,
            src_probe.duration_secs,
            out_probe.width,
            out_probe.height,
            out_probe.video_codec,
            out_probe.video_bitrate_bps,
            out_probe.duration_secs
        );

        // Exact resolution & codec preserved!
        assert_eq!(out_probe.width, src_probe.width);
        assert_eq!(out_probe.height, src_probe.height);
        assert_eq!(out_probe.video_codec, src_probe.video_codec);
        assert_eq!(out_probe.audio_codec, src_probe.audio_codec);

        // Trimmed duration ~3s (allowing keyframe boundary tolerance)
        assert!(
            (2.5..=4.2).contains(&out_probe.duration_secs),
            "durasi hasil tidak sesuai: {}",
            out_probe.duration_secs
        );

        // Video bitrate preserved within natural segment VBR variance (same stream bytes copied)
        let ratio = out_probe.video_bitrate_bps as f64 / src_probe.video_bitrate_bps.max(1) as f64;
        assert!(
            (0.75..=1.35).contains(&ratio),
            "rasio bitrate melenceng jauh: {:.2} ({} vs {})",
            ratio,
            out_probe.video_bitrate_bps,
            src_probe.video_bitrate_bps
        );

        let _ = std::fs::remove_file(&src_path);
        let _ = std::fs::remove_file(&out_path);
        let _ = std::fs::remove_dir(&tmp_dir);
    }
}
