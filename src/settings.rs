//! Preferences that survive a restart, kept in a small text file in the user's config folder.

use std::path::PathBuf;

fn settings_file() -> Option<PathBuf> {
    #[cfg(windows)]
    let dir = PathBuf::from(std::env::var_os("APPDATA")?).join("Hitam");
    #[cfg(target_os = "macos")]
    let dir = PathBuf::from(std::env::var_os("HOME")?).join("Library/Application Support/Hitam");
    #[cfg(all(unix, not(target_os = "macos")))]
    let dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?
        .join("hitam");
    Some(dir.join("settings.txt"))
}

/// Whether the video should repeat when it ends.
pub fn loop_video() -> bool {
    settings_file()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .is_some_and(|text| text.lines().any(|line| line.trim() == "loop=yes"))
}

/// Best effort: if the file can't be written, the choice just lasts until the app closes.
pub fn set_loop_video(on: bool) {
    let Some(path) = settings_file() else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, if on { "loop=yes\n" } else { "loop=no\n" });
}
