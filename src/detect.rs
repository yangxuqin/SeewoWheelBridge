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

/// How the target window was found. Kept in logs/diagnostics so a brief match
/// can be told apart from a window that stays visible while another app owns
/// the foreground.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchVia {
    /// Foreground window, its focused child, or one of their ancestors.
    FocusChain,
    /// A visible matching window that is owner/parent related to the
    /// foreground window (the usual Seewo ink board overlay case).
    RelatedVisible,
    /// A visible matching top-level window (opt-in `match_visible_window`).
    Visible,
}

impl MatchVia {
    pub fn label(self) -> &'static str {
        match self {
            Self::FocusChain => "focus-chain",
            Self::RelatedVisible => "related-visible",
            Self::Visible => "visible-window",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TargetMatch {
    pub hwnd: HWND,
    pub via: MatchVia,
}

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

/// Return the first window that should enable the mapping, including how it
/// was found. `None` means the wheel mapping should be suspended.
pub fn find_target(config: &Config) -> Option<TargetMatch> {
    for hwnd in candidate_windows() {
        if window_matches(config, hwnd) {
            return Some(TargetMatch {
                hwnd,
                via: MatchVia::FocusChain,
            });
        }
    }

    // Seewo's ink board is an owned overlay. When the presentation window
    // takes the foreground (for example after PgDown flips a slide), the board
    // stays visible but drops out of the foreground/focus chain. Treat a
    // visible matching window that is owner/parent related to the foreground as
    // active, otherwise the wheel mapping is suspended after one scroll.
    let foreground = unsafe { GetForegroundWindow() };
    if !foreground.is_null() {
        if let Some(hwnd) = related_visible_target(config, foreground) {
            return Some(TargetMatch {
                hwnd,
                via: MatchVia::RelatedVisible,
            });
        }
    }

    if config.match_visible_window {
        if let Some(hwnd) = visible_target(config) {
            return Some(TargetMatch {
                hwnd,
                via: MatchVia::Visible,
            });
        }
    }

    None
}

fn window_is_visible(hwnd: HWND) -> bool {
    unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 }
}

fn related_visible_target(config: &Config, foreground: HWND) -> Option<HWND> {
    for hwnd in top_level_windows() {
        if hwnd == foreground || !window_is_visible(hwnd) {
            continue;
        }
        if window_matches(config, hwnd) && windows_related(hwnd, foreground) {
            return Some(hwnd);
        }
    }
    None
}

/// True when one window is the parent/owner of the other, directly or through
/// a short ancestor chain. This is deliberately narrower than
/// `match_visible_window`: it only keeps the mapping alive for a matching
/// overlay that belongs to the window the user is actually looking at.
fn windows_related(a: HWND, b: HWND) -> bool {
    chain_reaches(a, b) || chain_reaches(b, a)
}

fn chain_reaches(from: HWND, target: HWND) -> bool {
    let mut current = from;
    for _ in 0..(MAX_ANCESTORS * 2) {
        if current.is_null() {
            return false;
        }
        if current == target {
            return true;
        }

        unsafe {
            let parent = GetParent(current);
            let owner = GetWindow(current, GW_OWNER);
            let root = GetAncestor(current, GA_ROOT);
            let root_owner = GetAncestor(current, GA_ROOTOWNER);

            for next in [parent, owner, root, root_owner] {
                if !next.is_null() && next == target {
                    return true;
                }
            }

            current = if !parent.is_null() && parent != current {
                parent
            } else if !owner.is_null() && owner != current {
                owner
            } else if !root_owner.is_null() && root_owner != current {
                root_owner
            } else {
                return false;
            };
        }
    }
    false
}

/// Visible, non-minimized top-level window that matches the configured title,
/// class and process.
pub fn visible_target(config: &Config) -> Option<HWND> {
    for hwnd in top_level_windows() {
        if !window_is_visible(hwnd) {
            continue;
        }
        if window_matches(config, hwnd) {
            return Some(hwnd);
        }
    }
    None
}

/// One-line summary of a window, for change-only logging.
pub fn brief(hwnd: HWND) -> String {
    if hwnd.is_null() {
        return "<none>".to_string();
    }
    let info = window_info(hwnd);
    format!(
        "hwnd={} pid={} process={} title=\"{}\"",
        format_hwnd(hwnd),
        info.pid,
        info.process,
        info.title
    )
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
    let target = find_target(config);

    let foreground = unsafe { GetForegroundWindow() };
    match target {
        Some(found) => out.push_str(&format!(
            "target_active = true (via={}, {})\n",
            found.via.label(),
            brief(found.hwnd)
        )),
        None => out.push_str("target_active = false\n"),
    }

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

    // The ink board is often an owned overlay: it stays visible while the
    // presentation window owns the foreground. Print the owner chain so the
    // diagnose log shows whether that relationship exists on this machine.
    out.push_str("visible matching windows and owners:\n");
    let mut visible = 0usize;
    for hwnd in top_level_windows() {
        if !window_is_visible(hwnd) || !window_matches(config, hwnd) {
            continue;
        }
        let owner = unsafe { GetWindow(hwnd, GW_OWNER) };
        let root_owner = unsafe { GetAncestor(hwnd, GA_ROOTOWNER) };
        let relation = if hwnd == foreground {
            "foreground"
        } else if windows_related(hwnd, foreground) {
            "related-to-foreground"
        } else {
            "unrelated"
        };
        out.push_str(&format!(
            "  {} owner={} root_owner={} relation={}\n",
            brief(hwnd),
            format_hwnd(owner),
            format_hwnd(root_owner),
            relation
        ));
        visible += 1;
        if visible >= 10 {
            out.push_str("  ... (truncated)\n");
            break;
        }
    }
    if visible == 0 {
        out.push_str("  <none>\n");
    }

    out
}
