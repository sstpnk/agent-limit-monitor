use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{
    EDD_GET_DEVICE_INTERFACE_NAME, MONITORINFOF_PRIMARY,
};

use crate::config::PositionConfig;
use crate::native_interop::{wide_str, TaskbarWindow};

#[derive(Clone, Debug)]
pub struct Monitor {
    pub id: String,
    pub number: u32,
    pub rect: RECT,
    pub work: RECT,
    pub primary: bool,
}

pub fn find() -> Vec<Monitor> {
    unsafe extern "system" fn enumerate(
        monitor: HMONITOR,
        _: HDC,
        _: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let monitors = &mut *(data.0 as *mut Vec<Monitor>);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(monitor, &mut info.monitorInfo).as_bool() {
            return BOOL(1);
        }
        let device = from_wide(&info.szDevice);
        let mut adapter = DISPLAY_DEVICEW::default();
        adapter.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
        // Ignore mirror-driver pseudo-monitors; clones share one desktop surface.
        if EnumDisplayDevicesW(
            PCWSTR(wide_str(&device).as_ptr()),
            0,
            &mut adapter,
            EDD_GET_DEVICE_INTERFACE_NAME,
        )
        .as_bool()
            && adapter.StateFlags & DISPLAY_DEVICE_MIRRORING_DRIVER != 0
        {
            return BOOL(1);
        }
        let id = from_wide(&adapter.DeviceID);
        let rect = info.monitorInfo.rcMonitor;
        if rect.right > rect.left && rect.bottom > rect.top {
            monitors.push(Monitor {
                id: if id.is_empty() { device.clone() } else { id },
                number: device
                    .strip_prefix(r"\\.\DISPLAY")
                    .and_then(|number| number.parse().ok())
                    .unwrap_or(u32::MAX),
                rect,
                work: info.monitorInfo.rcWork,
                primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            });
        }
        BOOL(1)
    }
    let mut monitors = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(enumerate),
            LPARAM(&mut monitors as *mut _ as isize),
        );
    }
    normalize(monitors)
}

fn normalize(mut monitors: Vec<Monitor>) -> Vec<Monitor> {
    monitors.sort_by_key(|monitor| monitor.number);
    let mut unique: Vec<Monitor> = Vec::new();
    for monitor in monitors {
        if !unique.iter().any(|other| other.rect == monitor.rect) {
            unique.push(monitor);
        }
    }
    unique
}

fn from_wide(value: &[u16]) -> String {
    String::from_utf16_lossy(&value[..value.iter().position(|ch| *ch == 0).unwrap_or(value.len())])
}

pub fn selected<'a>(monitors: &'a [Monitor], position: &PositionConfig) -> Option<&'a Monitor> {
    if !position.monitor_id.is_empty() {
        if let Some(monitor) = monitors
            .iter()
            .find(|monitor| monitor.id == position.monitor_id)
        {
            return Some(monitor);
        }
    } else if position.taskbar_index > 0 {
        // Preserve explicitly configured selections from older versions.
        if let Some(monitor) = monitors.get(position.taskbar_index) {
            return Some(monitor);
        }
    }
    monitors
        .iter()
        .find(|monitor| monitor.number == 1)
        .or_else(|| monitors.iter().find(|monitor| monitor.primary))
        .or_else(|| monitors.first())
}

pub fn taskbar(monitor: &Monitor, taskbars: &[TaskbarWindow]) -> Option<TaskbarWindow> {
    taskbars.iter().copied().find(|taskbar| {
        let x = taskbar.rect.left + (taskbar.rect.right - taskbar.rect.left) / 2;
        let y = taskbar.rect.top + (taskbar.rect.bottom - taskbar.rect.top) / 2;
        x >= monitor.rect.left
            && x < monitor.rect.right
            && y >= monitor.rect.top
            && y < monitor.rect.bottom
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(number: u32, primary: bool) -> Monitor {
        Monitor {
            id: format!("screen-{number}"),
            number,
            rect: RECT::default(),
            work: RECT::default(),
            primary,
        }
    }

    #[test]
    fn selection_survives_reordering_disconnect_and_reconnection() {
        let mut position = PositionConfig::default();
        let screens = [monitor(2, true), monitor(1, false), monitor(3, false)];
        assert_eq!(selected(&screens, &position).unwrap().number, 1);
        position.monitor_id = "screen-3".to_string();
        assert_eq!(selected(&screens, &position).unwrap().number, 3);
        assert_eq!(selected(&screens[..2], &position).unwrap().number, 1);
        assert_eq!(selected(&screens[..1], &position).unwrap().number, 2);
        assert_eq!(selected(&screens, &position).unwrap().number, 3);
        assert!(selected(&[], &position).is_none());
        let saved: PositionConfig =
            serde_json::from_str(&serde_json::to_string(&position).unwrap()).unwrap();
        assert_eq!(saved.monitor_id, "screen-3");
    }

    #[test]
    fn cloned_desktop_has_one_choice_and_extended_screens_follow_windows_numbers() {
        let mut first = monitor(1, true);
        first.rect = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let mut clone = first.clone();
        clone.number = 2;
        clone.id = "clone".into();
        assert_eq!(normalize(vec![clone.clone(), first.clone()]).len(), 1);
        clone.rect = RECT {
            left: -1280,
            top: -720,
            right: 0,
            bottom: 0,
        };
        let extended = normalize(vec![clone, first]);
        assert_eq!(extended.len(), 2);
        assert_eq!(extended[0].number, 1);
        assert_eq!(extended[1].number, 2);
    }
}
