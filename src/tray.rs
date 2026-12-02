//! Tray icon wrapper around `Shell_NotifyIconW`.

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_ERROR, NIIF_INFO, NIIF_NOSOUND, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{HICON, IDI_APPLICATION, LoadIconW, WM_APP};

use crate::logger;

pub const WM_APP_TRAY: u32 = WM_APP + 1;
pub const TRAY_ICON_ID: u32 = 1;

pub struct Tray {
    hwnd: HWND,
    icon: HICON,
    added: bool,
}

impl Tray {
    pub fn new(hwnd: HWND) -> Self {
        let icon = unsafe { LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) };
        Self {
            hwnd,
            icon,
            added: false,
        }
    }

    pub fn is_added(&self) -> bool {
        self.added
    }

    pub fn add(&mut self) -> bool {
        if self.added {
            return true;
        }

        let mut nid = self.base();
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_APP_TRAY;
        copy_wide(&mut nid.szTip, "SeewoWheelBridge");

        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) } != 0;
        self.added = ok;
        if !ok {
            logger::warn(&format!(
                "Shell_NotifyIcon(NIM_ADD) failed: {}",
                crate::winutil::format_error(&std::io::Error::last_os_error())
            ));
        }
        ok
    }

    pub fn re_add(&mut self) -> bool {
        self.added = false;
        self.add()
    }

    pub fn set_tip(&mut self, text: &str) {
        if !self.added {
            return;
        }

        let mut nid = self.base();
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_APP_TRAY;
        copy_wide(&mut nid.szTip, text);
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
    }

    pub fn balloon(&mut self, title: &str, text: &str, error: bool) {
        if !self.added {
            return;
        }

        let mut nid = self.base();
        nid.uFlags = NIF_INFO;
        copy_wide(&mut nid.szInfoTitle, title);
        copy_wide(&mut nid.szInfo, text);
        nid.dwInfoFlags = if error {
            NIIF_ERROR | NIIF_NOSOUND
        } else {
            NIIF_INFO | NIIF_NOSOUND
        };
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
    }

    pub fn remove(&mut self) {
        if self.added {
            let nid = self.base();
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
            self.added = false;
        }
    }

    fn base(&self) -> NOTIFYICONDATAW {
        // A zeroed NOTIFYICONDATAW is valid; only the fields below are used.
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = TRAY_ICON_ID;
        nid.hIcon = self.icon;
        nid
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove();
    }
}

fn copy_wide(destination: &mut [u16], source: &str) {
    if destination.is_empty() {
        return;
    }

    let encoded: Vec<u16> = source.encode_utf16().collect();
    let count = encoded.len().min(destination.len() - 1);
    destination[..count].copy_from_slice(&encoded[..count]);
    destination[count] = 0;
}
