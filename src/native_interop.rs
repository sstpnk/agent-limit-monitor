use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_GETTASKBARPOS, APPBARDATA};
use windows::Win32::UI::WindowsAndMessaging::*;

// Window style constants
pub const WS_POPUP_STYLE: u32 = 0x80000000;
pub const WS_CHILD_STYLE: u32 = 0x40000000;
pub const WS_CLIPSIBLINGS_STYLE: u32 = 0x04000000;

// Timer IDs
pub const TIMER_POLL: usize = 1;
pub const TIMER_COUNTDOWN: usize = 2;
pub const TIMER_RESET_POLL: usize = 3;

// Custom messages
pub const WM_APP: u32 = 0x8000;
pub const WM_APP_USAGE_UPDATED: u32 = WM_APP + 1;
pub const WM_APP_TRAY: u32 = WM_APP + 3;
pub const WM_APP_UPDATE_CHECKED: u32 = WM_APP + 4;
pub const WM_APP_UPDATE_INSTALLED: u32 = WM_APP + 5;

#[derive(Clone, Copy, Debug)]
pub struct TaskbarWindow {
    pub hwnd: HWND,
    pub rect: RECT,
}

pub fn find_taskbars() -> Vec<TaskbarWindow> {
    let mut taskbars = Vec::new();
    // Explorer's taskbar leaves EnumWindows while Start is open on Windows 11.
    // Search the desktop's children directly, including secondary taskbars.
    for class_name in ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"] {
        let class_name = wide_str(class_name);
        let mut after = HWND::default();
        while let Ok(hwnd) = unsafe {
            FindWindowExW(
                HWND::default(),
                after,
                PCWSTR(class_name.as_ptr()),
                PCWSTR::null(),
            )
        } {
            after = hwnd;
            if let Some(rect) = get_taskbar_rect(hwnd).or_else(|| get_window_rect_safe(hwnd)) {
                taskbars.push(TaskbarWindow { hwnd, rect });
            }
        }
    }
    taskbars
}

/// Find a descendant window by class name.  Windows 11 nests the notification
/// area below several implementation windows, so looking only at direct
/// children of `Shell_TrayWnd` is not reliable.
pub fn find_descendant_window(parent: HWND, class_name: &str) -> Option<HWND> {
    // EnumChildWindows also omits Explorer's immersive-band children while
    // Start is open. Walk direct children without that enumeration filter.
    let mut parents = vec![parent];
    while let Some(parent) = parents.pop() {
        let mut after = HWND::default();
        while let Ok(child) = unsafe {
            FindWindowExW(parent, after, PCWSTR::null(), PCWSTR::null())
        } {
            after = child;
            let mut name = [0u16; 64];
            let len = unsafe { GetClassNameW(child, &mut name) };
            if len > 0 && String::from_utf16_lossy(&name[..len as usize]) == class_name {
                return Some(child);
            }
            parents.push(child);
        }
    }
    None
}

/// Get taskbar position via SHAppBarMessage
pub fn get_taskbar_rect(taskbar_hwnd: HWND) -> Option<RECT> {
    unsafe {
        let mut class_name = [0u16; 64];
        let len = GetClassNameW(taskbar_hwnd, &mut class_name);
        if len > 0 {
            let class_name = String::from_utf16_lossy(&class_name[..len as usize]);
            if class_name == "Shell_SecondaryTrayWnd" {
                return get_window_rect_safe(taskbar_hwnd);
            }
        }

        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: taskbar_hwnd,
            ..Default::default()
        };
        let result = SHAppBarMessage(ABM_GETTASKBARPOS, &mut abd);
        if result == 0 {
            return None;
        }
        Some(abd.rc)
    }
}

/// Get the bounding rectangle of a window
pub fn get_window_rect_safe(hwnd: HWND) -> Option<RECT> {
    unsafe {
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_ok() {
            Some(rect)
        } else {
            None
        }
    }
}

pub fn detach_from_taskbar(hwnd: HWND) {
    unsafe {
        if GetParent(hwnd).is_ok() {
            let _ = SetParent(hwnd, HWND::default());
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let restored = (style & !(WS_CHILD_STYLE | WS_CLIPSIBLINGS_STYLE)) | WS_POPUP_STYLE;
        if style != restored {
            let _ = SetWindowLongW(hwnd, GWL_STYLE, restored as i32);
        }
    }
}

pub fn attach_to_taskbar(hwnd: HWND, taskbar: HWND) -> bool {
    unsafe {
        let topmost = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
        if GetParent(hwnd).ok() == Some(taskbar) && !topmost {
            return true;
        }
        // A floating widget may already be topmost when Explorer appears.
        // Clear this top-level property before turning it into a child window.
        if topmost {
            if GetParent(hwnd).is_ok() {
                detach_from_taskbar(hwnd);
            }
            if SetWindowPos(
                hwnd, HWND_NOTOPMOST, 0, 0, 0, 0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            ).is_err() {
                return false;
            }
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let _ = SetWindowLongW(
            hwnd,
            GWL_STYLE,
            ((style & !WS_POPUP_STYLE) | WS_CHILD_STYLE | WS_CLIPSIBLINGS_STYLE) as i32,
        );
        let _ = SetParent(hwnd, taskbar);
        if GetParent(hwnd).ok() == Some(taskbar) {
            let _ = SetWindowPos(
                hwnd, HWND_TOP, 0, 0, 0, 0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            return true;
        }
        detach_from_taskbar(hwnd);
        false
    }
}

/// Convert a Rust string to a null-terminated wide string
pub fn wide_str(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an interactive Explorer desktop; also run with Start open"]
    fn primary_taskbar_is_found_with_start_open() {
        let class_name = wide_str("Shell_TrayWnd");
        let primary = unsafe { FindWindowW(PCWSTR(class_name.as_ptr()), PCWSTR::null()) }
            .expect("Explorer must be running");
        assert!(find_taskbars().iter().any(|taskbar| taskbar.hwnd == primary));
        let tray = find_descendant_window(primary, "TrayNotifyWnd")
            .expect("the primary taskbar notification area must remain discoverable");
        let taskbar_rect = get_taskbar_rect(primary)
            .or_else(|| get_window_rect_safe(primary)).unwrap();
        let tray_rect = get_window_rect_safe(tray).unwrap();
        assert!(tray_rect.left > taskbar_rect.left && tray_rect.right <= taskbar_rect.right);
    }
}

/// COLORREF wrapper (RGB packed into u32)
pub fn colorref(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

/// Color helper
#[derive(Clone, Copy, Debug)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Color {
    #[allow(dead_code)]
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub fn from_hex(hex: &str) -> Self {
        let hex = hex.trim_start_matches('#');
        let r = u8::from_str_radix(&hex[0..2], 16).unwrap_or(0);
        let g = u8::from_str_radix(&hex[2..4], 16).unwrap_or(0);
        let b = u8::from_str_radix(&hex[4..6], 16).unwrap_or(0);
        Self { r, g, b }
    }

    pub fn to_colorref(self) -> u32 {
        colorref(self.r, self.g, self.b)
    }
}
