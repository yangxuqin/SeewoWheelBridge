//! Small Win32 helpers shared by the rest of the program.

use std::io::{self, Write};

use windows_sys::Win32::Foundation::{
    CloseHandle, GENERIC_READ, GENERIC_WRITE, HWND, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AllocConsole, AttachConsole, GetStdHandle, STD_ERROR_HANDLE,
    STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleCP, SetConsoleOutputCP, SetStdHandle,
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetWindowTextLengthW, GetWindowTextW, MB_ICONINFORMATION, MB_OK, MB_TOPMOST,
    MessageBoxW,
};

/// Encode a Rust string as a NUL terminated UTF-16 buffer for Win32 `W` APIs.
pub fn to_wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Decode a UTF-16 buffer, stopping at the first NUL.
pub fn from_wide(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

pub fn hwnd_is_valid(hwnd: HWND) -> bool {
    !hwnd.is_null()
}

pub fn format_hwnd(hwnd: HWND) -> String {
    format!("0x{:X}", hwnd as usize)
}

pub fn format_error(err: &io::Error) -> String {
    match err.raw_os_error() {
        Some(code) => format!("{err} (0x{code:X})"),
        None => err.to_string(),
    }
}

/// Read a window title. Cross-process calls return the cached title and do not
/// block on a hung application.
pub fn window_title(hwnd: HWND) -> String {
    if hwnd.is_null() {
        return String::new();
    }

    unsafe {
        let length = GetWindowTextLengthW(hwnd);
        if length <= 0 {
            return String::new();
        }

        // Cap the allocation; window titles are normally far shorter.
        let capacity = (length as usize + 1).min(4096);
        let mut buffer = vec![0u16; capacity];
        let copied = GetWindowTextW(hwnd, buffer.as_mut_ptr(), capacity as i32);
        if copied <= 0 {
            String::new()
        } else {
            from_wide(&buffer[..copied as usize])
        }
    }
}

pub fn window_class(hwnd: HWND) -> String {
    if hwnd.is_null() {
        return String::new();
    }

    let mut buffer = [0u16; 256];
    unsafe {
        let copied = GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32);
        if copied <= 0 {
            String::new()
        } else {
            from_wide(&buffer[..copied as usize])
        }
    }
}

/// Return the full executable path for a process, if it can be opened.
pub fn process_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }

    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }

        let mut buffer = vec![0u16; 4096];
        let mut size = buffer.len() as u32;
        let ok =
            QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut size);
        let _ = CloseHandle(handle);

        if ok == 0 {
            None
        } else {
            Some(String::from_utf16_lossy(&buffer[..size as usize]))
        }
    }
}

/// Return only the file name (for example `SeewoIwbAssistant.exe`).
pub fn process_name(pid: u32) -> Option<String> {
    process_path(pid).map(|path| {
        path.rsplit(['\\', '/'])
            .next()
            .unwrap_or(path.as_str())
            .to_string()
    })
}

/// Best-effort liveness check for a PID. Used by diagnostics to show whether
/// the bridge/AHK processes referenced by the lock and pid files still exist.
pub fn process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let _ = CloseHandle(handle);
        true
    }
}

pub fn same_process_name(pid: u32, expected: &str) -> bool {
    match process_name(pid) {
        Some(actual) => actual.eq_ignore_ascii_case(expected),
        None => false,
    }
}

/// How the diagnostic console was obtained.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleMode {
    /// Reused the console of the cmd/PowerShell window that launched us.
    Parent,
    /// Allocated a new console window (double-click / Run dialog). The window
    /// closes as soon as this process exits, so callers should pause first.
    Allocated,
}

fn std_handle_is_valid(which: u32) -> bool {
    let handle = unsafe { GetStdHandle(which) };
    !handle.is_null() && handle != INVALID_HANDLE_VALUE
}

fn open_console_device(name: &str) -> windows_sys::Win32::Foundation::HANDLE {
    let name = to_wide(name);
    unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    }
}

/// Attach to the parent console when started from cmd/PowerShell, otherwise
/// allocate a console. Used by `--diagnose` and `--help`.
///
/// A GUI-subsystem process does not inherit standard handles, so after
/// attaching we must open `CONIN$`/`CONOUT$` and install them as stdin/stdout/
/// stderr. Existing handles (for example `> out.txt`) are kept.
pub fn ensure_console() -> ConsoleMode {
    unsafe {
        let attached = AttachConsole(ATTACH_PARENT_PROCESS) != 0;
        if !attached {
            let _ = AllocConsole();
        }

        if !std_handle_is_valid(STD_OUTPUT_HANDLE) || !std_handle_is_valid(STD_ERROR_HANDLE) {
            let handle = open_console_device("CONOUT$");
            if handle != INVALID_HANDLE_VALUE {
                if !std_handle_is_valid(STD_OUTPUT_HANDLE) {
                    let _ = SetStdHandle(STD_OUTPUT_HANDLE, handle);
                }
                if !std_handle_is_valid(STD_ERROR_HANDLE) {
                    let _ = SetStdHandle(STD_ERROR_HANDLE, handle);
                }
            }
        }

        if !std_handle_is_valid(STD_INPUT_HANDLE) {
            let handle = open_console_device("CONIN$");
            if handle != INVALID_HANDLE_VALUE {
                let _ = SetStdHandle(STD_INPUT_HANDLE, handle);
            }
        }

        // Make Chinese window titles readable in cmd.exe.
        let _ = SetConsoleOutputCP(65001);
        let _ = SetConsoleCP(65001);

        if attached {
            ConsoleMode::Parent
        } else {
            ConsoleMode::Allocated
        }
    }
}

/// Keep a self-allocated console window open so the user can read the output.
/// Consoles inherited from cmd/PowerShell are left alone.
pub fn pause_before_close(mode: ConsoleMode) {
    if mode != ConsoleMode::Allocated {
        return;
    }

    print!("\n按 Enter 键关闭窗口...");
    let _ = io::stdout().flush();

    let mut line = String::new();
    let _ = io::stdin().read_line(&mut line);
}

pub fn message_box(text: &str, title: &str) {
    let text = to_wide(text);
    let title = to_wide(title);
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONINFORMATION | MB_TOPMOST,
        );
    }
}

/// Local timestamp without pulling in a date/time dependency.
pub fn timestamp() -> String {
    let mut st = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut st) };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond, st.wMilliseconds
    )
}
