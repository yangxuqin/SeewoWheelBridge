//! Foreground/focus detection.
//!
//! The critical detail is that WPF's top-level window class is generated
//! (`HwndWrapper[...]`), while the window title is `MainInkBoardWindow`. Focus
//! can also live on a child HWND, so we inspect the focused window and all of
//! its ancestors instead of only `GetForegroundWindow()`.

use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GA_ROOT, GA_ROOTOWNER, GUITHREADINFO, GW_OWNER, GetAncestor, GetForegroundWindow,
    GetGUIThreadInfo, GetParent, GetWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
};

use crate::config::Config;
use crate::winutil::{self, format_hwnd};

const MAX_ANCESTORS: usize = 12;

#[derive(Debug, Clone)]
pub struct WindowInfo {
    pub hwnd: HWND,
    pub title: String,
    pub class: String,
    pub pid: u32,
    pub process: String,
    pub visible: bool,
}

pub fn window_info(hwnd: HWND) -> WindowInfo {
    let mut pid = 0;
    if !hwnd.is_null() {
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
        }
    }

    WindowInfo {
        hwnd,
        title: winutil::window_title(hwnd),
        class: winutil::window_class(hwnd),
        pid,
        process: winutil::process_path(pid)
            .map(|path| {
                path.rsplit(['\\', '/'])
                    .next()
                    .unwrap_or(path.as_str())
                    .to_string()
            })
            .unwrap_or_else(|| "?".to_string()),
        visible: unsafe { IsWindowVisible(hwnd) != 0 },
    }
}

fn push_unique(list: &mut Vec<HWND>, hwnd: HWND) {
    if hwnd.is_null() || !winutil::hwnd_is_valid(hwnd) {
        return;
    }
    if !list.contains(&hwnd) {
        list.push(hwnd);
    }
}

fn add_ancestors(list: &mut Vec<HWND>, seed: HWND) {
    if seed.is_null() {
        return;
    }

    push_unique(list, seed);
    push_unique(list, unsafe { GetAncestor(seed, GA_ROOT) });
    push_unique(list, unsafe { GetAncestor(seed, GA_ROOTOWNER) });
    push_unique(list, unsafe { GetWindow(seed, GW_OWNER) });

    let mut current = seed;
    for _ in 0..MAX_ANCESTORS {
        let parent = unsafe { GetParent(current) };
        if parent.is_null() || parent == current {
            break;
        }
        push_unique(list, parent);
        current = parent;
    }
}

/// Collect the windows worth inspecting for the current foreground state.
pub fn candidate_windows() -> Vec<HWND> {
    let mut list = Vec::with_capacity(24);

    unsafe {
        let foreground = GetForegroundWindow();
        if foreground.is_null() {
            return list;
        }
        push_unique(&mut list, foreground);

        let mut pid = 0;
        let thread_id = GetWindowThreadProcessId(foreground, &mut pid);
        if thread_id != 0 {
            let mut info = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            if GetGUIThreadInfo(thread_id, &mut info) != 0 {
                push_unique(&mut list, info.hwndActive);
                push_unique(&mut list, info.hwndFocus);
            }
        }

        // Snapshot before walking so newly added ancestors do not mutate the
        // input while iterating.
        let seeds = list.clone();
        for seed in seeds {
            add_ancestors(&mut list, seed);
        }
    }

    list
}

pub fn is_target(config: &Config) -> bool {
    let candidates = candidate_windows();
    for hwnd in candidates {
        if window_matches(config, hwnd) {
            return true;
        }
    }

    config.match_visible_window && visible_target_exists(config)
}

fn visible_target_exists(config: &Config) -> bool {
    for hwnd in top_level_windows() {
        if unsafe { IsWindowVisible(hwnd) } == 0 || unsafe { IsIconic(hwnd) } != 0 {
            continue;
        }
        if window_matches(config, hwnd) {
            return true;
        }
    }
    false
}

fn window_matches(config: &Config, hwnd: HWND) -> bool {
    let title = winutil::window_title(hwnd);
    let class = winutil::window_class(hwnd);
    let text_hit = config.contains_title(&title) || config.contains_class(&class);
    if !text_hit {
        return false;
    }

    if !config.process_enabled() {
        return true;
    }

    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    if winutil::same_process_name(pid, &config.process_name) {
        return true;
    }

    // Some overlays are owned by a window from another process. Check the
    // top-level root as a fallback, but never traverse into an unrelated app
    // beyond one level (the root is by definition one level).
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    if !root.is_null() && root != hwnd {
        let mut root_pid = 0;
        unsafe {
            GetWindowThreadProcessId(root, &mut root_pid);
        }
        return winutil::same_process_name(root_pid, &config.process_name);
    }

    false
}

unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> i32 {
    let windows = unsafe { &mut *(lparam as *mut Vec<HWND>) };
    windows.push(hwnd);
    1
}

fn top_level_windows() -> Vec<HWND> {
    let mut windows = Vec::with_capacity(128);
    unsafe {
        EnumWindows(
            Some(enum_window_proc),
            &mut windows as *mut Vec<HWND> as LPARAM,
        );
    }
    windows
}

fn chain_for(seed: HWND) -> Vec<(HWND, usize)> {
    let mut chain = Vec::with_capacity(MAX_ANCESTORS + 4);
    let mut seen: Vec<HWND> = Vec::with_capacity(MAX_ANCESTORS + 4);

    let mut push = |hwnd: HWND, depth: usize| {
        if hwnd.is_null() || !winutil::hwnd_is_valid(hwnd) {
            return;
        }
        if !seen.contains(&hwnd) {
            seen.push(hwnd);
            chain.push((hwnd, depth));
        }
    };

    push(seed, 0);
    push(unsafe { GetAncestor(seed, GA_ROOT) }, 1);
    push(unsafe { GetAncestor(seed, GA_ROOTOWNER) }, 1);
    push(unsafe { GetWindow(seed, GW_OWNER) }, 1);

    let mut current = seed;
    for depth in 1..=MAX_ANCESTORS {
        let parent = unsafe { GetParent(current) };
        if parent.is_null() || parent == current {
            break;
        }
        push(parent, depth);
        current = parent;
    }

    chain
}

fn describe(config: &Config, hwnd: HWND, depth: usize) -> String {
    let info = window_info(hwnd);
    let title_hit = config.contains_title(&info.title);
    let class_hit = config.contains_class(&info.class);
    let process_hit =
        !config.process_enabled() || winutil::same_process_name(info.pid, &config.process_name);

    format!(
        "{indent}hwnd={hwnd} pid={pid} visible={visible} process={process}\n\
         {indent}  title=\"{title}\" (match={title_hit})\n\
         {indent}  class=\"{class}\" (match={class_hit}, process_match={process_hit})",
        indent = "  ".repeat(depth + 1),
        hwnd = format_hwnd(info.hwnd),
        pid = info.pid,
        visible = info.visible,
        process = info.process,
        title = info.title,
        class = info.class,
        title_hit = title_hit,
        class_hit = class_hit,
        process_hit = process_hit,
    )
}

/// Human-readable snapshot used by `--diagnose`.
pub fn diagnose_report(config: &Config) -> String {
    let mut out = String::new();
    let target = is_target(config);

    let foreground = unsafe { GetForegroundWindow() };
    out.push_str(&format!("target_active = {target}\n"));

    if foreground.is_null() {
        out.push_str("foreground = <none>\n");
        return out;
    }

    out.push_str(&format!(
        "foreground = {}\n",
        describe(config, foreground, 0)
    ));

    let thread_id = unsafe { GetWindowThreadProcessId(foreground, std::ptr::null_mut()) };
    if thread_id != 0 {
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let ok = unsafe { GetGUIThreadInfo(thread_id, &mut info) };
        if ok != 0 {
            out.push_str(&format!(
                "focus = {}\n",
                if info.hwndFocus.is_null() {
                    "<none>".to_string()
                } else {
                    format!("\n{}", describe(config, info.hwndFocus, 0))
                }
            ));
            out.push_str(&format!(
                "active = {}\n",
                if info.hwndActive.is_null() {
                    "<none>".to_string()
                } else {
                    format!("\n{}", describe(config, info.hwndActive, 0))
                }
            ));

            if !info.hwndFocus.is_null() {
                out.push_str("focus chain:\n");
                for (hwnd, depth) in chain_for(info.hwndFocus) {
                    out.push_str(&describe(config, hwnd, depth));
                    out.push('\n');
                }
            }
        }
    }

    out.push_str("foreground chain:\n");
    for (hwnd, depth) in chain_for(foreground) {
        out.push_str(&describe(config, hwnd, depth));
        out.push('\n');
    }

    out.push_str("candidate top-level windows:\n");
    let mut found = 0usize;
    for hwnd in top_level_windows() {
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            continue;
        }
        let info = window_info(hwnd);
        let process_hit = !config.process_name.is_empty()
            && info.process.eq_ignore_ascii_case(&config.process_name);
        let text_hit = config.contains_title(&info.title) || config.contains_class(&info.class);
        if process_hit || text_hit {
            out.push_str(&describe(config, hwnd, 0));
            out.push('\n');
            found += 1;
            if found >= 30 {
                out.push_str("  ... (truncated)\n");
                break;
            }
        }
    }
    if found == 0 {
        out.push_str("  <none>\n");
    }

    out
}
