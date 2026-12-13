use crate::player::WakeupSignal;
use serde::Deserialize;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub const GITHUB_OWNER: &str = "Kibo4aa";
pub const GITHUB_REPO: &str = "Hitam";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn effective_current_version() -> String {
    std::env::var("HITAM_SIMULATE_OLD_VERSION")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| CURRENT_VERSION.to_string())
}

pub fn releases_page_url() -> String {
    format!("https://github.com/{}/{}/releases", GITHUB_OWNER, GITHUB_REPO)
}

pub fn latest_release_api_url() -> String {
    format!(
        "https://api.github.com/repos/{}/{}/releases/latest",
        GITHUB_OWNER, GITHUB_REPO
    )
}

#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub version: String,
    #[allow(dead_code)]
    pub title: String,
    pub body: String,
    pub html_url: String,
    pub msi_download_url: Option<String>,
    pub msi_name: Option<String>,
    pub msi_size: u64,
}

#[derive(Debug, Clone)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate {
        current: String,
        manual: bool,
    },
    UpdateAvailable(ReleaseInfo),
    Downloading {
        #[allow(dead_code)]
        release: ReleaseInfo,
        downloaded: u64,
        total: u64,
    },
    ReadyToInstall {
        #[allow(dead_code)]
        release: ReleaseInfo,
        msi_path: PathBuf,
    },
    Error {
        message: String,
        manual: bool,
    },
}

pub struct UpdateController {
    state: Arc<Mutex<UpdateState>>,
    cancel_download: Arc<AtomicBool>,
}

impl UpdateController {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(UpdateState::Idle)),
            cancel_download: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn current_state(&self) -> UpdateState {
        self.state
            .lock()
            .map(|s| s.clone())
            .unwrap_or(UpdateState::Idle)
    }

    pub fn is_busy(&self) -> bool {
        matches!(
            self.current_state(),
            UpdateState::Checking | UpdateState::Downloading { .. }
        )
    }

    pub fn cancel(&self) {
        self.cancel_download.store(true, Ordering::Release);
    }

    pub fn check_for_updates(&self, manual: bool, wakeup: Arc<WakeupSignal>) {
        if self.is_busy() {
            return;
        }
        if let Ok(mut st) = self.state.lock() {
            *st = UpdateState::Checking;
        }
        wakeup.notify();

        let state_arc = Arc::clone(&self.state);
        std::thread::spawn(move || {
            // Delay silent startup check slightly so video playback & UI initialize instantaneously.
            if !manual {
                std::thread::sleep(Duration::from_millis(1200));
            }

            let cur_ver = effective_current_version();
            match fetch_latest_release() {
                Ok(Some(release)) => {
                    let next_state = if is_newer_version(&release.version, &cur_ver) {
                        UpdateState::UpdateAvailable(release)
                    } else {
                        UpdateState::UpToDate {
                            current: cur_ver,
                            manual,
                        }
                    };
                    if let Ok(mut st) = state_arc.lock() {
                        *st = next_state;
                    }
                }
                Ok(None) => {
                    if let Ok(mut st) = state_arc.lock() {
                        *st = UpdateState::UpToDate {
                            current: cur_ver,
                            manual,
                        };
                    }
                }
                Err(err) => {
                    if let Ok(mut st) = state_arc.lock() {
                        *st = UpdateState::Error {
                            message: err,
                            manual,
                        };
                    }
                }
            }

            wakeup.notify();
        });
    }

    pub fn download_msi(&self, release: ReleaseInfo, wakeup: Arc<WakeupSignal>) {
        let Some(url) = release.msi_download_url.clone() else {
            open_url_in_browser(&release.html_url);
            return;
        };

        self.cancel_download.store(false, Ordering::Release);
        let cancel_flag = Arc::clone(&self.cancel_download);
        let state_arc = Arc::clone(&self.state);
        let total_hint = release.msi_size;

        if let Ok(mut st) = state_arc.lock() {
            *st = UpdateState::Downloading {
                release: release.clone(),
                downloaded: 0,
                total: total_hint,
            };
        }
        wakeup.notify();

        std::thread::spawn(move || {
            let file_name = release
                .msi_name
                .clone()
                .unwrap_or_else(|| format!("Hitam-{}-x64.msi", release.version));
            let update_dir = std::env::temp_dir().join("Hitam-Update");
            if let Err(e) = std::fs::create_dir_all(&update_dir) {
                set_error(&state_arc, format!("Failed to create a temporary folder: {}", e), true);
                wakeup.notify();
                return;
            }
            let final_path = update_dir.join(&file_name);
            let part_path = update_dir.join(format!("{}.part", file_name));
            let _ = std::fs::remove_file(&part_path);

            let agent = build_http_agent(Duration::from_secs(300));
            let resp = match agent
                .get(&url)
                .header("User-Agent", &format!("Hitam/{}", CURRENT_VERSION))
                .call()
            {
                Ok(r) => r,
                Err(e) => {
                    set_error(&state_arc, format!("Failed to download the update: {}", e), true);
                    wakeup.notify();
                    return;
                }
            };

            let content_len = resp.body().content_length().unwrap_or(total_hint);
            let mut reader = resp.into_body().into_reader();
            let mut file = match File::create(&part_path) {
                Ok(f) => f,
                Err(e) => {
                    set_error(&state_arc, format!("Failed to save the MSI file: {}", e), true);
                    wakeup.notify();
                    return;
                }
            };

            let mut buf = [0u8; 64 * 1024];
            let mut downloaded: u64 = 0;
            let mut last_notify = std::time::Instant::now();

            loop {
                if cancel_flag.load(Ordering::Acquire) {
                    drop(file);
                    let _ = std::fs::remove_file(&part_path);
                    if let Ok(mut st) = state_arc.lock() {
                        *st = UpdateState::UpdateAvailable(release);
                    }
                    wakeup.notify();
                    return;
                }

                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if let Err(e) = file.write_all(&buf[..n]) {
                            drop(file);
                            let _ = std::fs::remove_file(&part_path);
                            set_error(&state_arc, format!("Failed to write the MSI file: {}", e), true);
                            wakeup.notify();
                            return;
                        }
                        downloaded += n as u64;
                        if last_notify.elapsed() >= Duration::from_millis(80) {
                            last_notify = std::time::Instant::now();
                            if let Ok(mut st) = state_arc.lock() {
                                *st = UpdateState::Downloading {
                                    release: release.clone(),
                                    downloaded,
                                    total: content_len.max(downloaded),
                                };
                            }
                            wakeup.notify();
                        }
                    }
                    Err(e) => {
                        drop(file);
                        let _ = std::fs::remove_file(&part_path);
                        set_error(&state_arc, format!("Connection lost while downloading: {}", e), true);
                        wakeup.notify();
                        return;
                    }
                }
            }

            let _ = file.flush();
            drop(file);

            let _ = std::fs::remove_file(&final_path);
            if let Err(e) = std::fs::rename(&part_path, &final_path) {
                set_error(&state_arc, format!("Failed to prepare the MSI file: {}", e), true);
                wakeup.notify();
                return;
            }

            if let Ok(mut st) = state_arc.lock() {
                *st = UpdateState::ReadyToInstall {
                    release,
                    msi_path: final_path,
                };
            }
            wakeup.notify();
        });
    }
}

fn set_error(state_arc: &Arc<Mutex<UpdateState>>, message: String, manual: bool) {
    if let Ok(mut st) = state_arc.lock() {
        *st = UpdateState::Error { message, manual };
    }
}

fn build_http_agent(global_timeout: Duration) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(global_timeout))
        .build()
        .into()
}

pub fn fetch_latest_release() -> Result<Option<ReleaseInfo>, String> {
    let agent = build_http_agent(Duration::from_secs(15));
    let url = latest_release_api_url();
    let mut resp = match agent
        .get(&url)
        .header("User-Agent", &format!("Hitam/{}", CURRENT_VERSION))
        .header("Accept", "application/vnd.github+json")
        .call()
    {
        Ok(r) => r,
        Err(ureq::Error::StatusCode(404)) => return Ok(None),
        Err(e) => return Err(format!("Couldn't connect to GitHub: {}", e)),
    };

    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("Failed to read GitHub's response: {}", e))?;

    parse_github_release_json(&body).map(Some)
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    html_url: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

pub fn parse_github_release_json(json_str: &str) -> Result<ReleaseInfo, String> {
    let gh: GhRelease = serde_json::from_str(json_str)
        .map_err(|e| format!("Invalid GitHub release JSON: {}", e))?;

    let version = gh
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    let title = gh
        .name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("Hitam {}", gh.tag_name));
    let body = gh.body.unwrap_or_default();

    // Pick .msi installer asset (preferring x64 if multiple exist)
    let msi_asset = gh
        .assets
        .iter()
        .find(|a| {
            let low = a.name.to_ascii_lowercase();
            low.ends_with(".msi") && (low.contains("x64") || low.contains("64"))
        })
        .or_else(|| {
            gh.assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase().ends_with(".msi"))
        });

    Ok(ReleaseInfo {
        tag_name: gh.tag_name,
        version,
        title,
        body,
        html_url: gh.html_url,
        msi_download_url: msi_asset.map(|a| a.browser_download_url.clone()),
        msi_name: msi_asset.map(|a| a.name.clone()),
        msi_size: msi_asset.map(|a| a.size).unwrap_or(0),
    })
}

pub fn parse_semver(version: &str) -> Option<(u64, u64, u64)> {
    let clean = version
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()?;
    let mut parts = clean.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    Some((major, minor, patch))
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    match (parse_semver(latest), parse_semver(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

pub fn launch_msi_installer(msi_path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        Command::new("msiexec.exe")
            .arg("/i")
            .arg(msi_path)
            .spawn()
            .map_err(|e| format!("Failed to open the MSI installer: {}", e))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = msi_path;
        Err("The MSI installer is only supported on Windows.".to_string())
    }
}

pub fn open_url_in_browser(url: &str) {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("cmd.exe");
        cmd.args(["/C", "start", "", url])
            .creation_flags(CREATE_NO_WINDOW);
        let _ = cmd.spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = Command::new("xdg-open").arg(url).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_works() {
        assert!(is_newer_version("0.2.0", "0.1.0"));
        assert!(is_newer_version("v1.0.0", "0.9.9"));
        assert!(is_newer_version("v0.1.1", "0.1.0"));
        assert!(!is_newer_version("v0.1.0", "0.1.0"));
        assert!(!is_newer_version("v0.0.9", "0.1.0"));
        assert!(is_newer_version("v0.2.0-rc1", "0.1.5"));
    }

    #[test]
    fn parses_github_release_and_picks_x64_msi() {
        let sample = r#"{
            "tag_name": "v0.2.0",
            "name": "Hitam v0.2.0",
            "body": "- Faster trim\n- Bug fixes",
            "html_url": "https://github.com/Kibo4aa/Hitam/releases/tag/v0.2.0",
            "assets": [
                {
                    "name": "Hitam-0.2.0-portable.zip",
                    "browser_download_url": "https://example.com/portable.zip",
                    "size": 12345
                },
                {
                    "name": "Hitam-0.2.0-x64.msi",
                    "browser_download_url": "https://example.com/Hitam-0.2.0-x64.msi",
                    "size": 45000000
                }
            ]
        }"#;
        let rel = parse_github_release_json(sample).expect("parse failed");
        assert_eq!(rel.version, "0.2.0");
        assert_eq!(rel.msi_name.as_deref(), Some("Hitam-0.2.0-x64.msi"));
        assert_eq!(
            rel.msi_download_url.as_deref(),
            Some("https://example.com/Hitam-0.2.0-x64.msi")
        );
        assert_eq!(rel.msi_size, 45_000_000);
    }
}
