#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[cfg(windows)]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(windows)]
use std::time::{Duration, Instant};
#[cfg(windows)]
use windows_sys::Win32::Foundation::HWND;
#[cfg(windows)]
use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
#[cfg(windows)]
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

#[cfg(windows)]
mod ahk;
#[cfg(windows)]
mod app;
#[cfg(windows)]
mod autostart;
#[cfg(windows)]
mod config;
#[cfg(windows)]
mod detect;
#[cfg(windows)]
mod logger;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod winutil;

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        let console = winutil::ensure_console();
        print_help();
        winutil::pause_before_close(console);
        return;
    }

    if args.iter().any(|arg| arg == "--version" || arg == "-V") {
        let console = winutil::ensure_console();
        println!("SeewoWheelBridge {}", env!("CARGO_PKG_VERSION"));
        winutil::pause_before_close(console);
        return;
    }

    if args.iter().any(|arg| arg == "--diagnose") {
        let console = winutil::ensure_console();
        let seconds = match parse_seconds(&args) {
            Ok(value) => value,
            Err(err) => {
                println!("{err}");
                winutil::pause_before_close(console);
                return;
            }
        };

        DIAGNOSE_STOP.store(false, Ordering::SeqCst);
        unsafe {
            SetConsoleCtrlHandler(Some(diagnose_ctrl_handler), 1);
        }

        // Diagnose used to be observation-only, which meant the wheel mapping
        // silently stopped working if the tray app happened to be closed. Start
        // the bridge in this process when no instance is running; otherwise
        // just observe the existing instance (it owns AHK and the lock file).
        let app_thread = if app::bridge_is_running() {
            println!("SeewoWheelBridge is already running; observing the existing instance.");
            println!("Wheel mapping is controlled by that instance.\n");
            None
        } else {
            println!("Starting SeewoWheelBridge with diagnostics; wheel mapping is enabled.\n");
            Some(std::thread::spawn(|| app::run(true)))
        };

        let app_hwnd = if app_thread.is_some() {
            wait_for_hidden_window(Duration::from_secs(5))
        } else {
            std::ptr::null_mut()
        };

        let result = run_diagnose(seconds, app_hwnd, app_thread.as_ref());

        if let Some(handle) = app_thread {
            if !app_hwnd.is_null() && !handle.is_finished() {
                unsafe {
                    PostMessageW(app_hwnd, WM_CLOSE, 0, 0);
                }
            }
            let _ = handle.join();
        }

        if let Err(err) = result {
            logger::error(&err);
            println!("{err}");
            winutil::message_box(&err, "SeewoWheelBridge --diagnose");
        }
        winutil::pause_before_close(console);
        return;
    }

    let autostart_flag = args.iter().any(|arg| arg == "--autostart");
    if let Err(err) = app::run(autostart_flag) {
        logger::error(&err);
        winutil::message_box(&err, "SeewoWheelBridge");
    }
}

static DIAGNOSE_STOP: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn diagnose_ctrl_handler(_ctrl_type: u32) -> i32 {
    // Returning TRUE keeps the process alive so the loop can finish cleanly and
    // the console window can stay open for reading.
    DIAGNOSE_STOP.store(true, Ordering::SeqCst);
    1
}

fn format_age(age: Option<Duration>) -> String {
    match age {
        Some(age) => format!("{:.2}s", age.as_secs_f64()),
        None => "?".to_string(),
    }
}

fn format_pid(path: &std::path::Path) -> String {
    match config::read_pid_file(path) {
        Some(pid) => format!(
            "{pid}({})",
            if winutil::process_alive(pid) {
                "alive"
            } else {
                "dead"
            }
        ),
        None => "-".to_string(),
    }
}

fn wait_for_hidden_window(timeout: Duration) -> HWND {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let hwnd = app::hidden_window();
        if !hwnd.is_null() {
            return hwnd;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    std::ptr::null_mut()
}

/// One compact line per sample, printed before the verbose window report.
fn diagnose_status(paths: &config::AppPaths, config: &config::Config) -> String {
    let lock_age = config::file_age(&paths.lock);
    let script_age = config::file_age(&paths.script);
    let bridge =
        config::read_pid_file(&paths.bridge_pid).or_else(|| config::read_pid_file(&paths.lock));
    let bridge_text = match bridge {
        Some(pid) => format!(
            "{pid}({})",
            if winutil::process_alive(pid) {
                "alive"
            } else {
                "dead"
            }
        ),
        None => "-".to_string(),
    };
    let mut status = format!(
        "[{}] bridge: pid={} | lock: exists={} age={} pid={} | ahk: pid={} log_age={} | script_age={}",
        winutil::timestamp(),
        bridge_text,
        paths.lock.exists(),
        format_age(lock_age),
        format_pid(&paths.lock),
        format_pid(&paths.ahk_pid),
        format_age(config::file_age(&paths.ahk_log)),
        format_age(script_age),
    );

    if bridge.is_none() && !app::bridge_is_running() {
        status.push_str(
            "\n  warning: no SeewoWheelBridge process is running; wheel mapping is inactive.",
        );
        status.push_str("\n           Start SeewoWheelBridge.exe (tray) or run --diagnose again.");
    }

    if detect::find_target(config).is_none() {
        if let Some(hwnd) = detect::visible_target(config) {
            status.push_str(&format!(
                "\n  hint: visible matching window is not in the focus chain: {}",
                detect::brief(hwnd)
            ));
            status.push_str("\n        set match_visible_window = true to map the wheel while the overlay stays visible.");
        }
    }

    status
}

#[cfg(windows)]
fn run_diagnose(
    seconds: Option<u64>,
    app_hwnd: HWND,
    app_thread: Option<&std::thread::JoinHandle<Result<(), String>>>,
) -> Result<(), String> {
    let paths = config::AppPaths::resolve();
    paths
        .ensure_dirs()
        .map_err(|err| format!("cannot create {}: {err}", paths.base_dir.display()))?;
    let _ = logger::init(&paths.log);

    let config = {
        let (config, warnings) = config::load_existing_or_default(&paths.config);
        for warning in &warnings {
            println!("config warning: {warning}");
            logger::warn(warning);
        }
        config
    };

    let ahk = ahk::AhkManager::new(&paths, &config);
    println!("SeewoWheelBridge {} diagnose", env!("CARGO_PKG_VERSION"));
    println!("config:       {}", paths.config.display());
    println!("log:          {}", paths.log.display());
    println!("diagnose log: {}", paths.diagnose_log.display());
    println!("AHK script:   {}", ahk.script_path().display());
    println!("AHK log:      {}", paths.ahk_log.display());
    println!(
        "bridge:       {}",
        if app_thread.is_some() {
            "started in this process (wheel mapping active)"
        } else {
            "existing instance (wheel mapping controlled by it)"
        }
    );
    println!(
        "detect:       title={:?} process={:?} match_title={} match_class={} require_process={} match_visible_window={}",
        config.window_title,
        config.process_name,
        config.match_title,
        config.match_class,
        config.require_process,
        config.match_visible_window,
    );
    println!(
        "ahk:          send_mode={} poll_ms={} fallback_poll_ms={}",
        config.send_mode, config.ahk_poll_ms, config.fallback_poll_ms,
    );
    match ahk.exe_path() {
        Some(path) => println!("AutoHotkey:   {}", path.display()),
        None => println!(
            "AutoHotkey:   not found ({})",
            ahk.last_error().unwrap_or("unknown error")
        ),
    }
    match seconds {
        Some(seconds) => {
            println!("sampling every 500 ms for {seconds}s; Ctrl+C or close the window to stop\n")
        }
        None => println!("sampling every 500 ms until Ctrl+C or the window is closed\n"),
    }
    logger::diagnose(
        &paths.diagnose_log,
        &format!(
            "diagnose started (seconds={:?}, version={})",
            seconds,
            env!("CARGO_PKG_VERSION")
        ),
    );

    let started = Instant::now();
    loop {
        if DIAGNOSE_STOP.load(Ordering::SeqCst) {
            break;
        }
        if let Some(seconds) = seconds {
            if started.elapsed() >= Duration::from_secs(seconds) {
                break;
            }
        }
        if let Some(handle) = app_thread {
            if handle.is_finished() {
                println!("bridge exited; ending diagnostics");
                break;
            }
        }

        let status = diagnose_status(&paths, &config);
        let report = detect::diagnose_report(&config);
        println!("{status}\n{report}");
        logger::diagnose(&paths.diagnose_log, &status);
        logger::diagnose(&paths.diagnose_log, &report);
        std::thread::sleep(Duration::from_millis(500));
    }

    if !app_hwnd.is_null() && app_thread.is_none_or(|handle| !handle.is_finished()) {
        println!("stopping bridge...");
        unsafe {
            PostMessageW(app_hwnd, WM_CLOSE, 0, 0);
        }
    }

    println!(
        "\ndiagnose finished after {:.1}s",
        started.elapsed().as_secs_f64()
    );
    logger::diagnose(
        &paths.diagnose_log,
        &format!(
            "diagnose finished after {:.1}s",
            started.elapsed().as_secs_f64()
        ),
    );
    Ok(())
}

#[cfg(windows)]
fn parse_seconds(args: &[String]) -> Result<Option<u64>, String> {
    for (index, arg) in args.iter().enumerate() {
        let raw = if arg == "--seconds" {
            match args.get(index + 1) {
                Some(value) => value.as_str(),
                None => return Err("--seconds needs a value, for example --seconds 30".into()),
            }
        } else if let Some(value) = arg.strip_prefix("--seconds=") {
            value
        } else {
            continue;
        };

        let seconds = raw
            .parse::<u64>()
            .map_err(|_| format!("invalid --seconds value: {raw}"))?;
        return Ok(Some(seconds.clamp(1, 86_400)));
    }
    Ok(None)
}

#[cfg(windows)]
fn print_help() {
    println!(
        r#"SeewoWheelBridge {version}

Bind the mouse wheel to PgUp/PgDn while the Seewo MainInkBoardWindow is focused.
The program runs in the notification area and uses AutoHotkey v2 for key injection.

Usage:
  SeewoWheelBridge.exe                 Run the tray application
  SeewoWheelBridge.exe --autostart     Run silently when started by Windows
  SeewoWheelBridge.exe --diagnose      Run with diagnostics until Ctrl+C
                                       (starts the bridge if no instance is running)
  SeewoWheelBridge.exe --diagnose --seconds 30
  SeewoWheelBridge.exe --version
  SeewoWheelBridge.exe --help

Config and logs:
  %LOCALAPPDATA%\SeewoWheelBridge\config.ini
  %LOCALAPPDATA%\SeewoWheelBridge\bridge.log
  %LOCALAPPDATA%\SeewoWheelBridge\diagnose.log
  %LOCALAPPDATA%\SeewoWheelBridge\ahk.log

The tray menu can pause the mapping, reload the config, restart AutoHotkey,
toggle autostart, open the config/log, or exit.
"#,
        version = env!("CARGO_PKG_VERSION")
    );
}

#[cfg(not(windows))]
fn main() {
    eprintln!("SeewoWheelBridge only runs on Windows.");
}
