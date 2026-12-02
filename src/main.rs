#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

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
        winutil::ensure_console();
        print_help();
        return;
    }

    if args.iter().any(|arg| arg == "--version" || arg == "-V") {
        winutil::ensure_console();
        println!("SeewoWheelBridge {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    if args.iter().any(|arg| arg == "--diagnose") {
        let seconds = parse_seconds(&args).unwrap_or(10);
        if let Err(err) = run_diagnose(seconds) {
            logger::error(&err);
            winutil::message_box(&err, "SeewoWheelBridge --diagnose");
        }
        return;
    }

    let autostart_flag = args.iter().any(|arg| arg == "--autostart");
    if let Err(err) = app::run(autostart_flag) {
        logger::error(&err);
        winutil::message_box(&err, "SeewoWheelBridge");
    }
}

#[cfg(windows)]
fn run_diagnose(seconds: u64) -> Result<(), String> {
    winutil::ensure_console();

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
    println!("config: {}", paths.config.display());
    println!("log: {}", paths.log.display());
    println!("diagnose log: {}", paths.diagnose_log.display());
    match ahk.exe_path() {
        Some(path) => println!("AutoHotkey: {}", path.display()),
        None => println!(
            "AutoHotkey: not found ({})",
            ahk.last_error().unwrap_or("unknown error")
        ),
    }
    println!("AHK script: {}", ahk.script_path().display());
    println!("sampling every 500 ms for {seconds}s; Ctrl+C or close the window to stop\n");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    while std::time::Instant::now() < deadline {
        let report = detect::diagnose_report(&config);
        println!("{report}");
        logger::diagnose(&paths.diagnose_log, &report);
        std::thread::sleep(std::time::Duration::from_millis(500));
    }

    Ok(())
}

#[cfg(windows)]
fn parse_seconds(args: &[String]) -> Option<u64> {
    let value = args.iter().enumerate().find_map(|(index, arg)| {
        if arg == "--seconds" {
            args.get(index + 1)?.parse::<u64>().ok()
        } else {
            arg.strip_prefix("--seconds=")?.parse::<u64>().ok()
        }
    })?;
    Some(value.clamp(1, 3600))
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
  SeewoWheelBridge.exe --diagnose      Print foreground/focus window diagnostics
  SeewoWheelBridge.exe --diagnose --seconds 30
  SeewoWheelBridge.exe --version
  SeewoWheelBridge.exe --help

Config and logs:
  %LOCALAPPDATA%\SeewoWheelBridge\config.ini
  %LOCALAPPDATA%\SeewoWheelBridge\bridge.log
  %LOCALAPPDATA%\SeewoWheelBridge\diagnose.log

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
