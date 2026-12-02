//! Application state, message loop, tray menu and foreground hooks.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, HANDLE, HWND, LPARAM, LRESULT, SetLastError, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, EVENT_OBJECT_FOCUS, EVENT_SYSTEM_FOREGROUND, FindWindowW, GWLP_USERDATA,
    GetCursorPos, GetMessageW, GetWindowLongPtrW, HMENU, KillTimer, MENU_ITEM_FLAGS, MF_CHECKED,
    MF_DISABLED, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, OBJID_CLIENT, OBJID_WINDOW, PostMessageW,
    PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, SetTimer,
    SetWindowLongPtrW, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
    TranslateMessage, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_CLOSE,
    WM_CONTEXTMENU, WM_DESTROY, WM_ENDSESSION, WM_LBUTTONUP, WM_NULL, WM_QUERYENDSESSION,
    WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_OVERLAPPED,
};

use crate::ahk::AhkManager;
use crate::autostart;
use crate::config::{self, AppPaths, Config};
use crate::detect;
use crate::logger;
use crate::tray::{Tray, WM_APP_TRAY};
use crate::winutil;

const WINDOW_CLASS: &str = "SeewoWheelBridge.HiddenWindow";
const WINDOW_TITLE: &str = "SeewoWheelBridge";
const MUTEX_NAME: &str = "Local\\SeewoWheelBridge";
const TIMER_MAINTENANCE: usize = 1;
const RECHECK_MESSAGE: u32 = WM_APP + 2;

const CMD_STATUS: usize = 1;
const CMD_PAUSE: usize = 2;
const CMD_RELOAD: usize = 3;
const CMD_RESTART_AHK: usize = 4;
const CMD_OPEN_CONFIG: usize = 5;
const CMD_OPEN_LOG: usize = 6;
const CMD_AUTOSTART: usize = 7;
const CMD_EXIT: usize = 8;

static RECHECK_HWND: AtomicIsize = AtomicIsize::new(0);
static RECHECK_PENDING: AtomicBool = AtomicBool::new(false);
static PAUSED: AtomicBool = AtomicBool::new(false);

pub struct App {
    config: Config,
    paths: AppPaths,
    hwnd: HWND,
    tray: Tray,
    ahk: AhkManager,
    hooks: Vec<HWINEVENTHOOK>,
    active: bool,
    paused: bool,
    lock_present: bool,
    lock_error: Option<String>,
    last_lock_write: Instant,
    last_tip: String,
    last_ahk_error: Option<String>,
    taskbar_created_message: u32,
    last_tray_retry: Instant,
    mutex: HANDLE,
    self_exe: PathBuf,
    shutting_down: bool,
}

impl App {
    #[allow(clippy::too_many_arguments)]
    fn new(
        config: Config,
        paths: AppPaths,
        hwnd: HWND,
        tray: Tray,
        ahk: AhkManager,
        taskbar_created_message: u32,
        mutex: HANDLE,
        self_exe: PathBuf,
    ) -> Self {
        let last_ahk_error = ahk.last_error().map(str::to_string);
        Self {
            config,
            paths,
            hwnd,
            tray,
            ahk,
            hooks: Vec::with_capacity(2),
            active: false,
            paused: false,
            lock_present: false,
            lock_error: None,
            last_lock_write: Instant::now(),
            last_tip: String::new(),
            last_ahk_error,
            taskbar_created_message,
            last_tray_retry: Instant::now(),
            mutex,
            self_exe,
            shutting_down: false,
        }
    }

    fn install_hooks(&mut self) {
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        for event in [EVENT_SYSTEM_FOREGROUND, EVENT_OBJECT_FOCUS] {
            let hook = unsafe {
                SetWinEventHook(
                    event,
                    event,
                    std::ptr::null_mut(),
                    Some(win_event_proc),
                    0,
                    0,
                    flags,
                )
            };
            if hook.is_null() {
                logger::error(&format!(
                    "SetWinEventHook(0x{event:X}) failed: {}",
                    winutil::format_error(&std::io::Error::last_os_error())
                ));
            } else {
                self.hooks.push(hook);
            }
        }

        RECHECK_HWND.store(self.hwnd as isize, Ordering::Release);
    }

    fn start_timer(&self) {
        let result = unsafe {
            SetTimer(
                self.hwnd,
                TIMER_MAINTENANCE,
                self.config.fallback_poll_ms,
                None,
            )
        };
        if result == 0 {
            logger::error(&format!(
                "SetTimer failed: {}",
                winutil::format_error(&std::io::Error::last_os_error())
            ));
        }
    }

    fn on_tick(&mut self) {
        if self.shutting_down {
            return;
        }

        self.ahk.ensure_running();
        self.refresh_ahk_error();
        self.on_recheck();

        if !self.tray.is_added() && self.last_tray_retry.elapsed() >= Duration::from_secs(5) {
            self.last_tray_retry = Instant::now();
            if self.tray.add() {
                self.last_tip.clear();
            }
        }

        self.update_tip();
    }

    fn on_taskbar_created(&mut self) {
        if self.tray.re_add() {
            self.last_tip.clear();
        }
        self.update_tip();
    }

    fn on_recheck(&mut self) {
        if self.shutting_down {
            return;
        }

        let found = if self.paused {
            None
        } else {
            detect::find_target(&self.config)
        };
        let should_be_active = found.is_some();
        if should_be_active != self.active {
            self.active = should_be_active;
            if self.active {
                match found {
                    Some(hit) => logger::info(&format!(
                        "MainInkBoardWindow matched (via={}); wheel mapping enabled: {}",
                        hit.via.label(),
                        detect::brief(hit.hwnd)
                    )),
                    None => logger::info("wheel mapping enabled"),
                }
                if let Some(lock_age) = config::file_age(&self.paths.lock) {
                    logger::info(&format!(
                        "  active.lock age before refresh: {:.2}s",
                        lock_age.as_secs_f64()
                    ));
                }
                // Start AHK immediately if it was closed earlier.
                self.ahk.ensure_running();
            } else {
                let foreground =
                    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
                logger::info(&format!(
                    "MainInkBoardWindow no longer matched; wheel mapping suspended (foreground: {})",
                    detect::brief(foreground)
                ));
            }
        }

        self.sync_lock();
        self.update_tip();
    }

    fn sync_lock(&mut self) {
        // If the file was removed externally, recreate it while active.
        if self.lock_present && !self.paths.lock.exists() {
            self.lock_present = false;
        }

        if self.active {
            let refresh =
                !self.lock_present || self.last_lock_write.elapsed() >= Duration::from_millis(1000);
            if refresh {
                match fs::write(&self.paths.lock, std::process::id().to_string()) {
                    Ok(()) => {
                        if !self.lock_present {
                            logger::info("active.lock created; AHK enabled");
                        }
                        self.lock_present = true;
                        self.last_lock_write = Instant::now();
                        if self.lock_error.take().is_some() {
                            logger::info("active.lock write recovered");
                        }
                    }
                    Err(err) => {
                        let message = format!("cannot create active.lock: {err}");
                        if self.lock_error.as_deref() != Some(message.as_str()) {
                            logger::error(&message);
                            self.tray.balloon("SeewoWheelBridge", &message, true);
                            self.lock_error = Some(message);
                        }
                    }
                }
            }
        } else if self.lock_present || self.paths.lock.exists() {
            match fs::remove_file(&self.paths.lock) {
                Ok(()) => {
                    self.lock_present = false;
                    if self.lock_error.take().is_some() {
                        logger::info("active.lock remove recovered");
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    self.lock_present = false;
                    self.lock_error = None;
                }
                Err(err) => {
                    let message = format!("cannot remove active.lock: {err}");
                    if self.lock_error.as_deref() != Some(message.as_str()) {
                        logger::error(&message);
                        self.lock_error = Some(message);
                    }
                }
            }
        }
    }

    fn refresh_ahk_error(&mut self) {
        let current = self.ahk.last_error().map(str::to_string);
        if current != self.last_ahk_error {
            if let Some(message) = &current {
                logger::error(message);
                self.tray.balloon("AutoHotkey 问题", message, true);
            } else {
                logger::info("AutoHotkey error cleared");
            }
            self.last_ahk_error = current;
        }
    }

    fn status_short(&self) -> &'static str {
        if self.paused {
            "已暂停"
        } else if self.ahk.last_error().is_some() {
            "AHK 异常"
        } else if !self.ahk.is_running() {
            "AHK 未运行"
        } else if self.active && self.lock_error.is_some() {
            "锁文件异常"
        } else if self.active {
            "已激活"
        } else {
            "未激活"
        }
    }

    fn update_tip(&mut self) {
        let tip = format!("SeewoWheelBridge: {}", self.status_short());
        if tip != self.last_tip {
            self.tray.set_tip(&tip);
            self.last_tip = tip;
        }
    }

    fn on_tray_event(&mut self, event: u32) {
        if event == WM_LBUTTONUP || event == WM_RBUTTONUP || event == WM_CONTEXTMENU {
            self.show_menu();
        }
    }

    fn show_menu(&mut self) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }

            append_menu(
                menu,
                MF_STRING | MF_DISABLED | MF_GRAYED,
                CMD_STATUS,
                &format!("状态: {}", self.status_short()),
            );
            append_separator(menu);

            let pause_flags = if self.paused {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            append_menu(
                menu,
                pause_flags,
                CMD_PAUSE,
                if self.paused {
                    "恢复滚轮映射"
                } else {
                    "暂停滚轮映射"
                },
            );
            append_menu(menu, MF_STRING, CMD_RELOAD, "重新加载配置");
            append_menu(menu, MF_STRING, CMD_RESTART_AHK, "重启 AutoHotkey");
            append_separator(menu);
            append_menu(menu, MF_STRING, CMD_OPEN_CONFIG, "打开配置文件");
            append_menu(menu, MF_STRING, CMD_OPEN_LOG, "打开日志");
            append_separator(menu);

            let autostart_flags = if autostart::is_enabled() {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            append_menu(menu, autostart_flags, CMD_AUTOSTART, "开机自启");
            append_separator(menu);
            append_menu(menu, MF_STRING, CMD_EXIT, "退出");

            let mut point = std::mem::zeroed();
            let _ = GetCursorPos(&mut point);
            let _ = SetForegroundWindow(self.hwnd);

            let selected = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
                point.x,
                point.y,
                0,
                self.hwnd,
                std::ptr::null(),
            ) as usize;

            let _ = DestroyMenu(menu);
            let _ = PostMessageW(self.hwnd, WM_NULL, 0, 0);

            if selected != 0 {
                self.handle_command(selected);
            }
        }
    }

    fn handle_command(&mut self, command: usize) {
        match command {
            CMD_PAUSE => {
                self.paused = !self.paused;
                PAUSED.store(self.paused, Ordering::Release);
                logger::info(if self.paused {
                    "paused by user"
                } else {
                    "resumed by user"
                });
                self.on_recheck();
            }
            CMD_RELOAD => self.reload_config(),
            CMD_RESTART_AHK => {
                logger::info("AHK restart requested from tray");
                self.ahk.force_restart(&self.config);
                self.refresh_ahk_error();
                self.on_recheck();
            }
            CMD_OPEN_CONFIG => {
                let path = self.paths.config.clone();
                self.open_path(&path);
            }
            CMD_OPEN_LOG => {
                let path = self.paths.log.clone();
                self.open_path(&path);
            }
            CMD_AUTOSTART => {
                let enable = !autostart::is_enabled();
                match autostart::set_enabled(enable, &self.self_exe) {
                    Ok(()) => {
                        logger::info(&format!(
                            "autostart {}",
                            if enable { "enabled" } else { "disabled" }
                        ));
                        self.tray.balloon(
                            "SeewoWheelBridge",
                            if enable {
                                "已开启开机自启"
                            } else {
                                "已关闭开机自启"
                            },
                            false,
                        );
                    }
                    Err(err) => {
                        logger::error(&err);
                        self.tray.balloon("开机自启设置失败", &err, true);
                    }
                }
            }
            CMD_EXIT => {
                logger::info("exit requested from tray");
                let _ = unsafe { PostMessageW(self.hwnd, WM_CLOSE, 0, 0) };
            }
            _ => {}
        }
    }

    fn reload_config(&mut self) {
        let outcome = config::load_or_create(&self.paths.config);
        for warning in &outcome.warnings {
            logger::warn(warning);
        }
        self.config = outcome.config;
        self.ahk.force_restart(&self.config);
        self.refresh_ahk_error();

        unsafe {
            KillTimer(self.hwnd, TIMER_MAINTENANCE);
            let result = SetTimer(
                self.hwnd,
                TIMER_MAINTENANCE,
                self.config.fallback_poll_ms,
                None,
            );
            if result == 0 {
                logger::error(&format!(
                    "SetTimer failed: {}",
                    winutil::format_error(&std::io::Error::last_os_error())
                ));
            }
        }

        self.on_recheck();
        self.tray
            .balloon("SeewoWheelBridge", "配置已重新加载", false);
        logger::info("configuration reloaded");
    }

    fn open_path(&mut self, path: &Path) {
        match Command::new("notepad.exe").arg(path).spawn() {
            Ok(_) => logger::info(&format!("opened {}", path.display())),
            Err(err) => {
                let message = format!("cannot open {}: {err}", path.display());
                logger::error(&message);
                self.tray.balloon("SeewoWheelBridge", &message, true);
            }
        }
    }

    fn prepare_for_exit(&mut self) {
        if self.shutting_down {
            return;
        }
        self.shutting_down = true;
        PAUSED.store(true, Ordering::Release);
        RECHECK_HWND.store(0, Ordering::Release);
        RECHECK_PENDING.store(false, Ordering::Release);

        let _ = fs::remove_file(&self.paths.lock);
        let _ = fs::remove_file(&self.paths.bridge_pid);
        self.lock_present = false;

        self.ahk.shutdown();

        for hook in self.hooks.drain(..) {
            unsafe {
                UnhookWinEvent(hook);
            }
        }

        unsafe {
            KillTimer(self.hwnd, TIMER_MAINTENANCE);
        }
        self.tray.remove();
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.prepare_for_exit();
        if !self.mutex.is_null() {
            unsafe {
                let _ = CloseHandle(self.mutex);
            }
            self.mutex = std::ptr::null_mut();
        }
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    _hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if event == EVENT_OBJECT_FOCUS && id_object != OBJID_WINDOW && id_object != OBJID_CLIENT {
        return;
    }
    if PAUSED.load(Ordering::Relaxed) {
        return;
    }

    let hwnd = RECHECK_HWND.load(Ordering::Relaxed) as HWND;
    if hwnd.is_null() {
        return;
    }

    if !RECHECK_PENDING.swap(true, Ordering::AcqRel) {
        unsafe {
            if PostMessageW(hwnd, RECHECK_MESSAGE, 0, 0) == 0 {
                RECHECK_PENDING.store(false, Ordering::Release);
            }
        }
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let app_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut App;
    if !app_ptr.is_null() {
        let app = unsafe { &mut *app_ptr };

        if message == RECHECK_MESSAGE {
            RECHECK_PENDING.store(false, Ordering::Release);
            app.on_recheck();
            return 0;
        }
        if message == WM_APP_TRAY {
            app.on_tray_event(lparam as u32);
            return 0;
        }
        if message == app.taskbar_created_message && message != 0 {
            app.on_taskbar_created();
            return 0;
        }

        match message {
            WM_TIMER => {
                if wparam == TIMER_MAINTENANCE {
                    app.on_tick();
                }
                return 0;
            }
            WM_QUERYENDSESSION => return 1,
            WM_ENDSESSION => {
                if wparam != 0 {
                    app.prepare_for_exit();
                    unsafe {
                        PostQuitMessage(0);
                    }
                }
                return 0;
            }
            WM_CLOSE => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return 0;
            }
            WM_DESTROY => {
                app.prepare_for_exit();
                unsafe {
                    PostQuitMessage(0);
                }
                return 0;
            }
            _ => {}
        }
    }

    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

fn append_menu(menu: HMENU, flags: MENU_ITEM_FLAGS, id: usize, text: &str) {
    let wide = winutil::to_wide(text);
    unsafe {
        AppendMenuW(menu, flags, id, wide.as_ptr());
    }
}

fn append_separator(menu: HMENU) {
    unsafe {
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    }
}

fn register_window_class(
    hinstance: windows_sys::Win32::Foundation::HINSTANCE,
) -> Result<(), String> {
    let class_name = winutil::to_wide(WINDOW_CLASS);
    let class = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_name.as_ptr(),
    };

    let atom = unsafe { RegisterClassW(&class) };
    if atom == 0 {
        let code = unsafe { GetLastError() };
        // 1410 = class already exists. This should not happen with the
        // single-instance mutex, but it is harmless if it does.
        if code != 1410 {
            return Err(format!(
                "RegisterClassW failed: {}",
                winutil::format_error(&std::io::Error::last_os_error())
            ));
        }
    }
    Ok(())
}

fn create_hidden_window(
    hinstance: windows_sys::Win32::Foundation::HINSTANCE,
) -> Result<HWND, String> {
    let class_name = winutil::to_wide(WINDOW_CLASS);
    let window_title = winutil::to_wide(WINDOW_TITLE);
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            window_title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        )
    };

    if hwnd.is_null() {
        Err(format!(
            "CreateWindowExW failed: {}",
            winutil::format_error(&std::io::Error::last_os_error())
        ))
    } else {
        Ok(hwnd)
    }
}

/// True when another SeewoWheelBridge instance already owns the single-instance
/// mutex. `--diagnose` uses this to decide whether to start the bridge or only
/// observe the existing instance.
pub fn bridge_is_running() -> bool {
    let name = winutil::to_wide(MUTEX_NAME);
    unsafe {
        SetLastError(0);
    }
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if handle.is_null() {
        return false;
    }
    let already_exists = unsafe { GetLastError() } == 183; // ERROR_ALREADY_EXISTS
    unsafe {
        let _ = CloseHandle(handle);
    }
    already_exists
}

/// HWND of the hidden message window, or null when the app has not created it.
pub fn hidden_window() -> HWND {
    let class_name = winutil::to_wide(WINDOW_CLASS);
    let window_title = winutil::to_wide(WINDOW_TITLE);
    unsafe { FindWindowW(class_name.as_ptr(), window_title.as_ptr()) }
}

fn acquire_single_instance() -> Result<Option<HANDLE>, String> {
    let name = winutil::to_wide(MUTEX_NAME);
    unsafe {
        SetLastError(0);
    }
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if handle.is_null() {
        return Err(format!(
            "CreateMutexW failed: {}",
            winutil::format_error(&std::io::Error::last_os_error())
        ));
    }

    let already_exists = unsafe { GetLastError() } == 183; // ERROR_ALREADY_EXISTS
    if already_exists {
        unsafe {
            let _ = CloseHandle(handle);
        }
        Ok(None)
    } else {
        Ok(Some(handle))
    }
}

pub fn run(autostart_flag: bool) -> Result<(), String> {
    let self_exe = std::env::current_exe()
        .map_err(|err| format!("cannot resolve current executable: {err}"))?;
    let paths = AppPaths::resolve();
    paths
        .ensure_dirs()
        .map_err(|err| format!("cannot create {}: {err}", paths.base_dir.display()))?;

    if let Err(err) = logger::init(&paths.log) {
        // Continue without a log; the program can still work.
        let _ = err;
    }
    logger::info(&format!(
        "starting SeewoWheelBridge {} ({})",
        env!("CARGO_PKG_VERSION"),
        self_exe.display()
    ));

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let Some(mutex) = acquire_single_instance()? else {
        if !autostart_flag {
            winutil::message_box("SeewoWheelBridge 已经在运行。", "SeewoWheelBridge");
        }
        return Ok(());
    };

    let outcome = config::load_or_create(&paths.config);
    if outcome.created {
        logger::info(&format!(
            "created default config: {}",
            paths.config.display()
        ));
    }
    for warning in &outcome.warnings {
        logger::warn(warning);
    }
    logger::info(&format!(
        "detect config: title={:?} process={:?} match_title={} match_class={} require_process={} match_visible_window={} case_insensitive={}",
        outcome.config.window_title,
        outcome.config.process_name,
        outcome.config.match_title,
        outcome.config.match_class,
        outcome.config.require_process,
        outcome.config.match_visible_window,
        outcome.config.case_insensitive,
    ));
    logger::info(&format!(
        "ahk config: send_mode={} ahk_poll_ms={} fallback_poll_ms={}",
        outcome.config.send_mode, outcome.config.ahk_poll_ms, outcome.config.fallback_poll_ms,
    ));

    let mut autostart_warning = None;
    let autostart_result = if outcome.created {
        autostart::set_enabled(true, &self_exe)
    } else {
        autostart::refresh_if_enabled(&self_exe)
    };
    if let Err(err) = autostart_result {
        logger::error(&err);
        autostart_warning = Some(err);
    }

    if paths.lock.exists() {
        let _ = fs::remove_file(&paths.lock);
        logger::info("removed stale active.lock");
    }

    let hinstance = unsafe { GetModuleHandleW(std::ptr::null()) };
    if hinstance.is_null() {
        unsafe {
            let _ = CloseHandle(mutex);
        }
        return Err("GetModuleHandleW failed".to_string());
    }

    if let Err(err) = register_window_class(hinstance) {
        unsafe {
            let _ = CloseHandle(mutex);
        }
        return Err(err);
    }

    let hwnd = match create_hidden_window(hinstance) {
        Ok(hwnd) => hwnd,
        Err(err) => {
            unsafe {
                let _ = CloseHandle(mutex);
            }
            return Err(err);
        }
    };

    let taskbar_created_message = {
        let name = winutil::to_wide("TaskbarCreated");
        unsafe { RegisterWindowMessageW(name.as_ptr()) }
    };

    let mut tray = Tray::new(hwnd);
    tray.add();

    let mut ahk = AhkManager::new(&paths, &outcome.config);
    let ahk_started = ahk.start();
    if !ahk_started {
        logger::warn("AHK did not start; detection and tray remain active");
    }

    let mut app = Box::new(App::new(
        outcome.config,
        paths.clone(),
        hwnd,
        tray,
        ahk,
        taskbar_created_message,
        mutex,
        self_exe,
    ));

    let app_ptr = &mut *app as *mut App;
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize);
    }
    let _ = fs::write(&paths.bridge_pid, std::process::id().to_string());

    app.install_hooks();
    app.start_timer();
    app.on_tick();

    if let Some(err) = autostart_warning {
        app.tray.balloon("开机自启设置失败", &err, true);
    }
    if let Some(err) = app.ahk.last_error() {
        logger::error(err);
        app.tray.balloon("AutoHotkey 不可用", err, true);
        app.last_ahk_error = Some(err.to_string());
    }

    let mut message: MSG = unsafe { std::mem::zeroed() };
    loop {
        let result = unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) };
        if result <= 0 {
            break;
        }
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    }
    drop(app);

    logger::info("SeewoWheelBridge stopped");
    Ok(())
}
