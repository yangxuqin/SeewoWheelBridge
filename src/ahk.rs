//! AutoHotkey v2 lifecycle management.
//!
//! Rust does not inject PgUp/PgDn itself. It writes a small `active.lock`
//! file and a resident AHK script toggles `Suspend` based on that file. This
//! keeps focus switching cheap: AHK is started once, never restarted per
//! window switch, and all global hotkeys are disabled while not needed.

use std::fs;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::config::{AppPaths, Config};
use crate::logger;

const MAX_FAILURES: usize = 5;
const FAILURE_WINDOW: Duration = Duration::from_secs(60);
const RESTART_DELAY: Duration = Duration::from_millis(800);

const SCRIPT_TEMPLATE: &str = r#"#Requires AutoHotkey v2.0
#SingleInstance Force
#NoTrayIcon

SendMode("__SEND_MODE__")
SetKeyDelay(0, 10)

global lockFile := "__LOCK_FILE__"
global ahkLogFile := "__AHK_LOG__"
global bridgePid := __BRIDGE_PID__

; Kept deliberately simple: the Rust side owns detection and this file only
; mirrors the active.lock heartbeat into Suspend state. LogLine records every
; state change and wheel event so bridge.log/ahk.log can explain failures.
LogLine(text) {
    global ahkLogFile
    try {
        if (FileExist(ahkLogFile) != "" && FileGetSize(ahkLogFile) > 1048576)
            FileDelete(ahkLogFile)
        FileAppend(FormatTime(A_Now, "yyyy-MM-dd HH:mm:ss") . " " . text . "`n", ahkLogFile, "UTF-8")
    }
}

LockAgeSeconds() {
    global lockFile
    ; An empty string means "missing/invalid", which must never be treated as
    ; fresh. Returning -1 here used to make a deleted lock look only 1 second
    ; old, so AHK stayed active forever after the first activation.
    if (FileExist(lockFile) == "")
        return ""
    mtime := FileGetTime(lockFile, "M")
    if (mtime == "")
        return ""
    return DateDiff(A_Now, mtime, "Seconds")
}

LockAgeText() {
    age := LockAgeSeconds()
    return (age == "" ? "missing" : (age . "s"))
}

LockFresh() {
    age := LockAgeSeconds()
    if (age == "")
        return false
    ; Rust refreshes active.lock once per second. A stale timestamp means the
    ; bridge crashed or is blocked, so do not leave a global wheel hook active.
    return age >= -1 && age <= 4
}

BridgeActive() {
    global bridgePid
    return ProcessExist(bridgePid) != 0 && LockFresh()
}

CheckBridge() {
    global bridgePid
    static wasActive := false

    ; If the Rust process disappears, do not leave a global wheel hook behind.
    if !ProcessExist(bridgePid) {
        LogLine("bridge pid " . bridgePid . " exited; AHK exiting")
        ExitApp()
    }

    activeNow := LockFresh()
    if (activeNow != wasActive) {
        LogLine((activeNow ? "activate" : "suspend") . " lock=" . LockAgeText() . " suspended=" . (!activeNow))
        Suspend(!activeNow)
        wasActive := activeNow
    }
}

WheelToKey(keyName, delta) {
    try {
        Send("{" . keyName . "}")
        LogLine("wheel delta=" . delta . " sent " . keyName)
    } catch as err {
        LogLine("send " . keyName . " failed: " . err.Message)
    }
}

; Ctrl/Shift/Alt + wheel is passed through so whiteboard zoom/navigation keeps
; working. BridgeActive() is a second safety net in case Suspend is stale.
#HotIf !GetKeyState("Ctrl", "P") && !GetKeyState("Shift", "P") && !GetKeyState("Alt", "P") && BridgeActive()
WheelUp::WheelToKey("PgUp", A_EventInfo)
WheelDown::WheelToKey("PgDn", A_EventInfo)
#HotIf

LogLine("AHK started pid=" . ProcessExist() . " bridgePid=" . bridgePid . " sendMode=" . A_SendMode)
SetTimer(CheckBridge, __POLL_MS__)
Suspend(true)
LogLine("startup suspended; poll=" . __POLL_MS__ . "ms lock=" . lockFile)
"#;

pub struct AhkManager {
    exe: Option<PathBuf>,
    script_path: PathBuf,
    lock_path: PathBuf,
    ahk_log_path: PathBuf,
    ahk_pid_path: PathBuf,
    poll_ms: u32,
    send_mode: String,
    child: Option<Child>,
    last_start: Option<Instant>,
    failures: Vec<Instant>,
    disabled: bool,
    running: bool,
    error: Option<String>,
}

impl AhkManager {
    pub fn new(paths: &AppPaths, config: &Config) -> Self {
        let (exe, error) = match resolve_exe(config) {
            Ok(path) => (Some(path), None),
            Err(message) => (None, Some(message)),
        };

        let mut manager = Self {
            exe,
            script_path: paths.script.clone(),
            lock_path: paths.lock.clone(),
            ahk_log_path: paths.ahk_log.clone(),
            ahk_pid_path: paths.ahk_pid.clone(),
            poll_ms: config.ahk_poll_ms,
            send_mode: config.send_mode.clone(),
            child: None,
            last_start: None,
            failures: Vec::new(),
            disabled: false,
            running: false,
            error,
        };

        if manager.error.is_some() {
            manager.disabled = true;
        }
        manager
    }

    pub fn exe_path(&self) -> Option<&Path> {
        self.exe.as_deref()
    }

    pub fn script_path(&self) -> &Path {
        &self.script_path
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn last_error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn apply_config(&mut self, config: &Config) {
        self.poll_ms = config.ahk_poll_ms;
        self.send_mode = config.send_mode.clone();
        let (exe, error) = match resolve_exe(config) {
            Ok(path) => (Some(path), None),
            Err(message) => (None, Some(message)),
        };
        self.exe = exe;
        self.error = error;
    }

    pub fn start(&mut self) -> bool {
        if self.exe.is_none() {
            self.disabled = true;
            self.running = false;
            if self.error.is_none() {
                self.error = Some("AutoHotkey v2 not found".to_string());
            }
            return false;
        }

        if let Err(err) = self.write_script() {
            let message = format!("cannot write AHK script: {err}");
            logger::error(&message);
            self.error = Some(message);
            self.failures.push(Instant::now());
            return false;
        }

        let exe = self.exe.as_ref().expect("checked above");
        let mut command = Command::new(exe);
        command
            .arg(&self.script_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);

        match command.spawn() {
            Ok(child) => {
                logger::info(&format!(
                    "AHK started: pid={} exe={} script={} log={}",
                    child.id(),
                    exe.display(),
                    self.script_path.display(),
                    self.ahk_log_path.display()
                ));
                let _ = fs::write(&self.ahk_pid_path, child.id().to_string());
                self.child = Some(child);
                self.last_start = Some(Instant::now());
                self.running = true;
                self.error = None;
                true
            }
            Err(err) => {
                let message = format!("cannot start AHK {}: {err}", exe.display());
                logger::error(&message);
                self.error = Some(message);
                self.running = false;
                self.failures.push(Instant::now());
                false
            }
        }
    }

    /// Called from the 1 Hz maintenance timer. Restarts AHK if it exited
    /// unexpectedly, with a bounded backoff to avoid restart storms.
    pub fn ensure_running(&mut self) {
        if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(None) => {
                    self.running = true;
                    return;
                }
                Ok(Some(status)) => {
                    logger::warn(&format!("AHK exited: {status}; will restart if possible"));
                    self.child = None;
                    self.remove_pid_file();
                    self.running = false;
                    self.failures.push(Instant::now());
                }
                Err(err) => {
                    logger::error(&format!("cannot query AHK process: {err}"));
                    self.child = None;
                    self.remove_pid_file();
                    self.running = false;
                    self.failures.push(Instant::now());
                }
            }
        } else {
            self.running = false;
        }

        if self.disabled {
            return;
        }

        let now = Instant::now();
        self.failures
            .retain(|failed_at| now.duration_since(*failed_at) < FAILURE_WINDOW);

        if self.failures.len() >= MAX_FAILURES {
            let message =
                "AHK failed repeatedly; automatic restart stopped. Use the tray menu to retry."
                    .to_string();
            logger::error(&message);
            self.error = Some(message);
            self.disabled = true;
            return;
        }

        if let Some(started) = self.last_start {
            if now.duration_since(started) < RESTART_DELAY {
                return;
            }
        }

        let _ = self.start();
    }

    pub fn force_restart(&mut self, config: &Config) {
        self.stop_child();
        self.failures.clear();
        self.disabled = false;
        self.error = None;
        self.apply_config(config);
        let _ = self.start();
    }

    pub fn shutdown(&mut self) {
        self.stop_child();
    }

    fn remove_pid_file(&self) {
        let _ = fs::remove_file(&self.ahk_pid_path);
    }

    fn stop_child(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
            logger::info(&format!("AHK stopped (pid={})", child.id()));
        }
        self.remove_pid_file();
        self.running = false;
    }

    fn write_script(&self) -> std::io::Result<()> {
        if let Some(parent) = self.script_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let lock_file = ahk_escape(&self.lock_path);
        let ahk_log = ahk_escape(&self.ahk_log_path);
        let script = SCRIPT_TEMPLATE
            .replace("__SEND_MODE__", &self.send_mode)
            .replace("__LOCK_FILE__", &lock_file)
            .replace("__AHK_LOG__", &ahk_log)
            .replace("__BRIDGE_PID__", &std::process::id().to_string())
            .replace("__POLL_MS__", &self.poll_ms.to_string());

        let mut file = fs::File::create(&self.script_path)?;
        // UTF-8 BOM keeps non-ASCII paths (for example a Chinese user profile)
        // readable by every AHK v2 build.
        file.write_all(&[0xEF, 0xBB, 0xBF])?;
        file.write_all(script.as_bytes())?;
        file.flush()?;
        logger::info(&format!(
            "AHK script written: {} (poll={}ms send_mode={})",
            self.script_path.display(),
            self.poll_ms,
            self.send_mode
        ));
        Ok(())
    }
}

impl Drop for AhkManager {
    fn drop(&mut self) {
        self.stop_child();
    }
}

fn ahk_escape(path: &Path) -> String {
    path.to_string_lossy()
        .replace('`', "``")
        .replace('"', "`\"")
}

fn resolve_exe(config: &Config) -> Result<PathBuf, String> {
    if let Some(custom) = &config.ahk_path {
        if custom.is_file() {
            return Ok(custom.clone());
        }
        if custom.is_dir() {
            for name in ["AutoHotkey64.exe", "AutoHotkey.exe"] {
                let candidate = custom.join(name);
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
        }
        return Err(format!(
            "configured ahk_path does not exist: {}",
            custom.display()
        ));
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    for env_name in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
        if let Some(root) = std::env::var_os(env_name) {
            let root = PathBuf::from(root);
            candidates.push(root.join(r"AutoHotkey\v2\AutoHotkey64.exe"));
            candidates.push(root.join(r"AutoHotkey\v2\AutoHotkey.exe"));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let root = PathBuf::from(local);
        candidates.push(root.join(r"Programs\AutoHotkey\v2\AutoHotkey64.exe"));
        candidates.push(root.join(r"Programs\AutoHotkey\v2\AutoHotkey.exe"));
    }
    candidates.push(PathBuf::from(
        r"C:\Program Files\AutoHotkey\v2\AutoHotkey64.exe",
    ));
    candidates.push(PathBuf::from(
        r"C:\Program Files\AutoHotkey\v2\AutoHotkey.exe",
    ));

    for candidate in &candidates {
        if candidate.is_file() {
            return Ok(candidate.clone());
        }
    }

    let searched = candidates
        .iter()
        .map(|p| format!("  {}", p.display()))
        .collect::<Vec<_>>()
        .join("\n");
    Err(format!(
        "AutoHotkey v2 not found. Install it or set ahk_path in config.ini.\nSearched:\n{searched}"
    ))
}
