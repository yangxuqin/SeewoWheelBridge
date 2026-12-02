//! Configuration and filesystem layout.
//!
//! The config format is intentionally a tiny `key = value` file instead of a
//! serde/TOML dependency. It keeps startup fast and the binary small.

use std::fs;
use std::path::{Path, PathBuf};

pub const APP_DIR_NAME: &str = "SeewoWheelBridge";

const DEFAULT_CONFIG: &str = r#"# SeewoWheelBridge configuration
#
# The window is matched by title and/or class. The default values target the
# ink board overlay shipped with SeewoIwbAssistant (希沃白板助手).
window_title = MainInkBoardWindow
process_name = SeewoIwbAssistant.exe

# Match the title and/or the Win32 class name. WPF uses a generated class name,
# so usually only window_title matches.
match_title = true
match_class = true
case_insensitive = true
require_process = true

# Optional fallback for overlays that never become the foreground window.
# When true, a visible non-minimized matching window also enables mapping.
match_visible_window = false

# AutoHotkey v2 executable. Leave empty to auto-detect the standard install.
ahk_path =

# How often the AHK script checks the active.lock file. Lower is more
# responsive but costs a little more CPU. 10..1000 ms.
ahk_poll_ms = 30

# AHK SendMode: Input, Event, Play, or InputThenPlay.
send_mode = Input

# Safety-net foreground check in Rust. Event hooks do the primary work.
fallback_poll_ms = 1000
"#;

#[derive(Debug, Clone)]
pub struct Config {
    pub window_title: String,
    pub process_name: String,
    pub match_title: bool,
    pub match_class: bool,
    pub case_insensitive: bool,
    pub require_process: bool,
    pub match_visible_window: bool,
    pub ahk_path: Option<PathBuf>,
    pub ahk_poll_ms: u32,
    pub send_mode: String,
    pub fallback_poll_ms: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            window_title: "MainInkBoardWindow".to_string(),
            process_name: "SeewoIwbAssistant.exe".to_string(),
            match_title: true,
            match_class: true,
            case_insensitive: true,
            require_process: true,
            match_visible_window: false,
            ahk_path: None,
            ahk_poll_ms: 30,
            send_mode: "Input".to_string(),
            fallback_poll_ms: 1000,
        }
    }
}

impl Config {
    pub fn from_text(text: &str) -> (Self, Vec<String>) {
        let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
        let mut config = Self::default();
        let mut warnings = Vec::new();

        for (line_index, raw_line) in text.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }

            let Some((raw_key, raw_value)) = line.split_once('=') else {
                warnings.push(format!("line {}: missing '='", line_index + 1));
                continue;
            };

            let key = raw_key.trim();
            let value = unquote(raw_value.trim());

            match key {
                "window_title" => {
                    if value.is_empty() {
                        warnings.push("window_title is empty; keeping default".to_string());
                    } else {
                        config.window_title = value.to_string();
                    }
                }
                "process_name" => {
                    // An empty process name disables the process check.
                    config.process_name = value.to_string();
                }
                "match_title" => match parse_bool(value) {
                    Some(v) => config.match_title = v,
                    None => warnings.push(format!("invalid match_title: {value}")),
                },
                "match_class" => match parse_bool(value) {
                    Some(v) => config.match_class = v,
                    None => warnings.push(format!("invalid match_class: {value}")),
                },
                "case_insensitive" => match parse_bool(value) {
                    Some(v) => config.case_insensitive = v,
                    None => warnings.push(format!("invalid case_insensitive: {value}")),
                },
                "require_process" => match parse_bool(value) {
                    Some(v) => config.require_process = v,
                    None => warnings.push(format!("invalid require_process: {value}")),
                },
                "match_visible_window" => match parse_bool(value) {
                    Some(v) => config.match_visible_window = v,
                    None => warnings.push(format!("invalid match_visible_window: {value}")),
                },
                "ahk_path" => {
                    config.ahk_path = if value.is_empty() {
                        None
                    } else {
                        Some(PathBuf::from(value))
                    };
                }
                "ahk_poll_ms" => match value.parse::<u32>() {
                    Ok(v) => {
                        config.ahk_poll_ms = v.clamp(10, 1000);
                        if config.ahk_poll_ms != v {
                            warnings
                                .push(format!("ahk_poll_ms {v} clamped to {}", config.ahk_poll_ms));
                        }
                    }
                    Err(_) => warnings.push(format!("invalid ahk_poll_ms: {value}")),
                },
                "send_mode" => {
                    let mode = value.to_ascii_lowercase();
                    config.send_mode = match mode.as_str() {
                        "input" => "Input",
                        "event" => "Event",
                        "play" => "Play",
                        "inputthenplay" => "InputThenPlay",
                        _ => {
                            warnings.push(format!("invalid send_mode: {value}; using Input"));
                            "Input"
                        }
                    }
                    .to_string();
                }
                "fallback_poll_ms" => match value.parse::<u32>() {
                    Ok(v) => {
                        config.fallback_poll_ms = v.clamp(100, 10_000);
                        if config.fallback_poll_ms != v {
                            warnings.push(format!(
                                "fallback_poll_ms {v} clamped to {}",
                                config.fallback_poll_ms
                            ));
                        }
                    }
                    Err(_) => warnings.push(format!("invalid fallback_poll_ms: {value}")),
                },
                other => warnings.push(format!("line {}: unknown key '{other}'", line_index + 1)),
            }
        }

        if !config.match_title && !config.match_class {
            warnings
                .push("both match_title and match_class are false; enabling match_title".into());
            config.match_title = true;
        }
        if config.window_title.is_empty() {
            config.window_title = Config::default().window_title;
        }

        (config, warnings)
    }

    pub fn contains_title(&self, candidate: &str) -> bool {
        self.match_title && contains(candidate, &self.window_title, self.case_insensitive)
    }

    pub fn contains_class(&self, candidate: &str) -> bool {
        self.match_class && contains(candidate, &self.window_title, self.case_insensitive)
    }

    pub fn process_enabled(&self) -> bool {
        self.require_process && !self.process_name.is_empty()
    }
}

fn contains(haystack: &str, needle: &str, case_insensitive: bool) -> bool {
    if needle.is_empty() {
        return false;
    }
    // The common case is an exact-case match. Avoid allocating lowercase
    // copies on every focus event.
    if haystack.contains(needle) {
        return true;
    }
    if !case_insensitive {
        return false;
    }
    haystack
        .to_ascii_lowercase()
        .contains(&needle.to_ascii_lowercase())
}

fn unquote(value: &str) -> &str {
    let bytes = value.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        &value[1..value.len() - 1]
    } else {
        value
    }
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

pub struct LoadOutcome {
    pub config: Config,
    pub created: bool,
    pub warnings: Vec<String>,
}

pub fn load_or_create(path: &Path) -> LoadOutcome {
    match fs::read_to_string(path) {
        Ok(text) => {
            let (config, warnings) = Config::from_text(&text);
            LoadOutcome {
                config,
                created: false,
                warnings,
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let mut warnings = Vec::new();
            if let Some(parent) = path.parent() {
                if let Err(e) = fs::create_dir_all(parent) {
                    warnings.push(format!("cannot create config directory: {e}"));
                }
            }
            if let Err(e) = fs::write(path, DEFAULT_CONFIG.replace('\n', "\r\n")) {
                warnings.push(format!("cannot write default config: {e}"));
            }
            LoadOutcome {
                config: Config::default(),
                created: true,
                warnings,
            }
        }
        Err(err) => LoadOutcome {
            config: Config::default(),
            created: false,
            warnings: vec![format!("cannot read config: {err}; using defaults")],
        },
    }
}

/// Read an existing config without creating one. Used by `--diagnose` so a
/// diagnostic run does not consume the "first run" marker that enables
/// autostart.
pub fn load_existing_or_default(path: &Path) -> (Config, Vec<String>) {
    match fs::read_to_string(path) {
        Ok(text) => Config::from_text(&text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => (Config::default(), Vec::new()),
        Err(err) => (
            Config::default(),
            vec![format!("cannot read config: {err}; using defaults")],
        ),
    }
}

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub base_dir: PathBuf,
    pub config: PathBuf,
    pub log: PathBuf,
    pub diagnose_log: PathBuf,
    pub script: PathBuf,
    pub lock: PathBuf,
    pub ahk_log: PathBuf,
    pub ahk_pid: PathBuf,
    pub bridge_pid: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Self {
        let base_dir = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(Path::to_path_buf))
                    .unwrap_or_else(std::env::temp_dir)
                    .join(".seewo-wheel-bridge")
            })
            .join(APP_DIR_NAME);

        Self {
            config: base_dir.join("config.ini"),
            log: base_dir.join("bridge.log"),
            diagnose_log: base_dir.join("diagnose.log"),
            script: base_dir.join("wheel.ahk"),
            lock: base_dir.join("active.lock"),
            ahk_log: base_dir.join("ahk.log"),
            ahk_pid: base_dir.join("ahk.pid"),
            bridge_pid: base_dir.join("bridge.pid"),
            base_dir,
        }
    }

    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        fs::create_dir_all(&self.base_dir)
    }
}

/// Age of a file's modification time, used by diagnostics. Returns `None` when
/// the file does not exist or its timestamp is in the future.
pub fn file_age(path: &Path) -> Option<std::time::Duration> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    std::time::SystemTime::now().duration_since(modified).ok()
}

/// Read a PID written by one of our pid files.
pub fn read_pid_file(path: &Path) -> Option<u32> {
    let text = fs::read_to_string(path).ok()?;
    text.trim().parse::<u32>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_seewo_ink_board() {
        let (config, warnings) = Config::from_text("");
        assert!(warnings.is_empty());
        assert_eq!(config.window_title, "MainInkBoardWindow");
        assert_eq!(config.process_name, "SeewoIwbAssistant.exe");
        assert!(config.match_title);
        assert!(config.match_class);
        assert!(!config.match_visible_window);
        assert_eq!(config.ahk_poll_ms, 30);
        assert_eq!(config.send_mode, "Input");
    }

    #[test]
    fn parses_overrides_and_quotes() {
        let (config, warnings) = Config::from_text(
            r#"
window_title = "My Board"
process_name = Target.exe
match_title = false
match_class = true
case_insensitive = no
require_process = 0
match_visible_window = yes
ahk_path = "C:\Tools\AutoHotkey\AutoHotkey64.exe"
send_mode = event
"#,
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(config.window_title, "My Board");
        assert_eq!(config.process_name, "Target.exe");
        assert!(!config.match_title);
        assert!(!config.case_insensitive);
        assert!(!config.require_process);
        assert!(config.match_visible_window);
        assert_eq!(config.send_mode, "Event");
        assert_eq!(
            config.ahk_path.as_deref(),
            Some(std::path::Path::new(
                r"C:\Tools\AutoHotkey\AutoHotkey64.exe"
            ))
        );
    }

    #[test]
    fn clamps_intervals_and_rejects_invalid_modes() {
        let (config, warnings) =
            Config::from_text("ahk_poll_ms = 1\nfallback_poll_ms = 99999\nsend_mode = nonsense\n");
        assert_eq!(config.ahk_poll_ms, 10);
        assert_eq!(config.fallback_poll_ms, 10_000);
        assert_eq!(config.send_mode, "Input");
        assert_eq!(warnings.len(), 3);
    }

    #[test]
    fn tolerates_utf8_bom_and_unknown_keys() {
        let (config, warnings) =
            Config::from_text("\u{FEFF}window_title = MainInkBoardWindow\nfuture_key = 1\n");
        assert_eq!(config.window_title, "MainInkBoardWindow");
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn empty_title_falls_back_to_default() {
        let (config, warnings) = Config::from_text("window_title =\n");
        assert_eq!(config.window_title, "MainInkBoardWindow");
        assert_eq!(warnings.len(), 1);
    }
}
