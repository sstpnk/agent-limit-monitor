use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};

use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::Shell::ExtractIconExW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::autostart;
use crate::config::{self, Config};
use crate::diagnose;
use crate::format::{row_reset, row_value};
use crate::i18n::{self, Lang};
use crate::models::{ProviderId, Reading, State};
use crate::monitors::{self, Monitor};
use crate::native_interop::{
    self, Color, TIMER_COUNTDOWN, TIMER_POLL, TIMER_RESET_POLL, WM_APP_TRAY,
    WM_APP_UPDATE_CHECKED, WM_APP_UPDATE_INSTALLED, WM_APP_USAGE_UPDATED,
};
use crate::providers;
use crate::theme;
use crate::tray;
use crate::updater;

const WIDGET_HEIGHT: i32 = 42;
const COMPACT_HEIGHT: i32 = 40;
const WIDGET_MIN_WIDTH: i32 = 140;
const TIP_PAD: i32 = 10;
const TIP_MAX_HEIGHT: i32 = 560;
const TIP_DELAY_MS: u32 = 350;

const TIMER_REPOSITION: usize = 10;
const TIMER_HOVER: usize = 11;
const TIMER_THEME: usize = 12;
const TIMER_TOPMOST: usize = 13;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

const IDM_REFRESH: u16 = 1;
const IDM_EXIT: u16 = 2;
const IDM_FREQ_1MIN: u16 = 10;
const IDM_FREQ_2MIN: u16 = 14;
const IDM_FREQ_5MIN: u16 = 11;
const IDM_FREQ_15MIN: u16 = 12;
const IDM_FREQ_1HOUR: u16 = 13;
const IDM_UPDATE_CHECK: u16 = 31;
const IDM_RESET_POSITION: u16 = 32;
const IDM_AUTOSTART: u16 = 33;
const IDM_LANG_SYSTEM: u16 = 40;
const IDM_LANG_EN: u16 = 41;
const IDM_LANG_ZH: u16 = 42;
const IDM_LANG_ES: u16 = 43;
const IDM_LANG_HI: u16 = 44;
const IDM_LANG_FR: u16 = 45;
const IDM_LANG_RU: u16 = 46;
const IDM_MODEL_CHATGPT: u16 = 60;
const IDM_MODEL_ZAI: u16 = 61;
const IDM_MODEL_DEEPSEEK: u16 = 62;
const IDM_MODEL_CLAUDE: u16 = 63;
const IDM_MODEL_ANTIGRAVITY: u16 = 64;
const IDM_MODEL_COPILOT: u16 = 65;
const IDM_MODEL_OPENROUTER: u16 = 66;
const IDM_OPENROUTER_WEB: u16 = 70;
const IDM_OPENROUTER_KEY: u16 = 71;
const IDM_OPENROUTER_REMOVE_KEY: u16 = 72;
const IDM_MONITOR_FIRST: u16 = 100;
const IDM_MONITOR_LAST: u16 = 355;

static CURRENT_DPI: AtomicU32 = AtomicU32::new(96);
static STATE: Mutex<Option<AppState>> = Mutex::new(None);

#[derive(Clone, Copy)]
struct SendHwnd(isize);

unsafe impl Send for SendHwnd {}

impl SendHwnd {
    fn from_hwnd(hwnd: HWND) -> Self {
        Self(hwnd.0 as isize)
    }

    fn to_hwnd(self) -> HWND {
        HWND(self.0 as *mut _)
    }
}

struct AppState {
    hwnd: SendHwnd,
    tip_hwnd: SendHwnd,
    taskbar_hwnd: Option<HWND>,
    monitor: Option<Monitor>,
    is_dark: bool,
    config: Config,
    config_path: PathBuf,
    readings: Vec<Reading>,
    poll_interval_ms: u32,
    polling: bool,
    poll_again: bool,
    tray_offset: i32,
    widget_width: i32,
    widget_height: i32,
    dragging: bool,
    drag_start_mouse_x: i32,
    drag_start_offset: i32,
    widget_visible: bool,
    tooltip_visible: bool,
    hover_armed: bool,
    hover_tracking: bool,
    update_checking: bool,
    update_installing: bool,
    update_check_result: Option<Result<Option<updater::Release>, String>>,
    update_install_result: Option<(updater::Release, Result<(), String>)>,
}

unsafe impl Send for AppState {}

fn lock_state() -> MutexGuard<'static, Option<AppState>> {
    STATE.lock().unwrap_or_else(|error| error.into_inner())
}

pub fn openrouter_updated() {
    let hwnd = lock_state().as_ref().map(|state| state.hwnd.to_hwnd());
    if let Some(hwnd) = hwnd {
        spawn_poll(hwnd);
    }
}

fn sc(px: i32) -> i32 {
    let dpi = CURRENT_DPI.load(Ordering::Relaxed);
    (px as f64 * dpi as f64 / 96.0).round() as i32
}

fn refresh_dpi() {
    let hwnd = lock_state()
        .as_ref()
        .map(|state| state.hwnd.to_hwnd());
    if let Some(hwnd) = hwnd {
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        if dpi > 0 {
            CURRENT_DPI.store(dpi, Ordering::Relaxed);
        }
    }
}

pub fn run() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CURRENT_DPI.store(GetDpiForSystem(), Ordering::Relaxed);
    }
    diagnose::log("window::run started");

    let mutex_name = native_interop::wide_str("Global\\AgentLimitMonitor");
    let _mutex = unsafe {
        match CreateMutexW(None, true, PCWSTR::from_raw(mutex_name.as_ptr())) {
            Ok(handle) => {
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    diagnose::log("another Agent Limit Monitor instance is already running");
                    return;
                }
                handle
            }
            Err(error) => {
                diagnose::log_error("unable to create single-instance mutex", error);
                return;
            }
        }
    };

    unsafe {
        let hinstance = GetModuleHandleW(PCWSTR::null()).unwrap();
        let (large_icon, small_icon) = load_icons();

        let widget_class = native_interop::wide_str("AgentLimitMonitor");
        let widget = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: HINSTANCE(hinstance.0),
            hIcon: large_icon,
            hIconSm: small_icon,
            hCursor: LoadCursorW(HINSTANCE::default(), IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH(std::ptr::null_mut()),
            lpszClassName: PCWSTR::from_raw(widget_class.as_ptr()),
            ..Default::default()
        };
        let atom = RegisterClassExW(&widget);
        if atom == 0 {
            diagnose::log_error(
                "RegisterClassExW(widget) failed",
                std::io::Error::last_os_error(),
            );
        } else {
            diagnose::log(format!("widget class registered atom={atom}"));
        }

        let tip_class = native_interop::wide_str("AgentLimitMonitor.Tooltip");
        let tooltip = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(tip_wnd_proc),
            hInstance: HINSTANCE(hinstance.0),
            hCursor: LoadCursorW(HINSTANCE::default(), IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH(std::ptr::null_mut()),
            lpszClassName: PCWSTR::from_raw(tip_class.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassExW(&tooltip);

        let (config, mut config_path) = config::load();
        i18n::set(i18n::for_config(&config.language));
        match config::save(&config, &config_path) {
            Ok(saved) => config_path = saved,
            Err(error) => diagnose::log_error("unable to save config", error),
        }
        let is_dark = theme::is_dark_mode();

        let title = native_interop::wide_str("Agent Limit Monitor");
        let hwnd = match CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE,
            PCWSTR::from_raw(widget_class.as_ptr()),
            PCWSTR::from_raw(title.as_ptr()),
            WS_POPUP,
            0,
            0,
            sc(WIDGET_MIN_WIDTH),
            sc(widget_height(&config)),
            HWND::default(),
            HMENU::default(),
            hinstance,
            None,
        ) {
            Ok(hwnd) => hwnd,
            Err(error) => {
                diagnose::log_error("unable to create widget window", error);
                diagnose::log_error(
                    "CreateWindowExW(widget) last error",
                    std::io::Error::last_os_error(),
                );
                return;
            }
        };

        set_window_icon(hwnd, large_icon, small_icon);

        let tip_hwnd = match CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOPMOST,
            PCWSTR::from_raw(tip_class.as_ptr()),
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            10,
            10,
            HWND::default(),
            HMENU::default(),
            hinstance,
            None,
        ) {
            Ok(hwnd) => hwnd,
            Err(error) => {
                diagnose::log_error("unable to create tooltip window", error);
                let _ = DestroyWindow(hwnd);
                return;
            }
        };

        let mut readings: Vec<Reading> = ProviderId::ALL
            .iter()
            .copied()
            .filter(|provider| providers::is_enabled(&config, *provider))
            .map(|provider| Reading::placeholder(provider, State::Loading))
            .collect();
        if readings.is_empty() {
            readings.push(Reading::placeholder(ProviderId::ChatGpt, State::Loading));
        }

        {
            let mut state = lock_state();
            *state = Some(AppState {
                hwnd: SendHwnd::from_hwnd(hwnd),
                tip_hwnd: SendHwnd::from_hwnd(tip_hwnd),
                taskbar_hwnd: None,
                monitor: None,
                is_dark,
                config: config.clone(),
                config_path,
                readings,
                poll_interval_ms: (config.poll_interval_secs * 1000) as u32,
                polling: false,
                poll_again: false,
                tray_offset: config.position.offset,
                widget_width: sc(WIDGET_MIN_WIDTH),
                widget_height: sc(WIDGET_HEIGHT),
                dragging: false,
                drag_start_mouse_x: 0,
                drag_start_offset: 0,
                widget_visible: true,
                tooltip_visible: false,
                hover_armed: false,
                hover_tracking: false,
                update_checking: false,
                update_installing: false,
                update_check_result: None,
                update_install_result: None,
            });
        }

        if config.providers.openrouter.enabled && !config.providers.openrouter.use_api_key {
            crate::openrouter_webview::start();
        }

        recover_taskbar_attachment(hwnd, &monitors::find(), &native_interop::find_taskbars());
        position_window();
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        render_widget();
        sync_tray(hwnd);

        SetTimer(
            hwnd,
            TIMER_POLL,
            (config.poll_interval_secs * 1000).min(u32::MAX as u64) as u32,
            None,
        );
        SetTimer(hwnd, TIMER_COUNTDOWN, 30_000, None);
        SetTimer(hwnd, TIMER_REPOSITION, 2_000, None);
        SetTimer(hwnd, TIMER_THEME, 5_000, None);

        spawn_poll(hwnd);

        diagnose::log("entering message loop");
        let mut message = MSG::default();
        while GetMessageW(&mut message, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        diagnose::log("message loop exited");
    }
}

fn load_icons() -> (HICON, HICON) {
    unsafe {
        let mut path = [0u16; 260];
        let len = GetModuleFileNameW(None, &mut path) as usize;
        if len == 0 {
            return (HICON::default(), HICON::default());
        }
        let mut large = HICON::default();
        let mut small = HICON::default();
        let count = ExtractIconExW(
            PCWSTR::from_raw(path.as_ptr()),
            0,
            Some(&mut large),
            Some(&mut small),
            1,
        );
        if count == 0 {
            (HICON::default(), HICON::default())
        } else {
            (large, small)
        }
    }
}

unsafe fn set_window_icon(hwnd: HWND, large: HICON, small: HICON) {
    if !large.is_invalid() {
        let _ = SendMessageW(
            hwnd,
            WM_SETICON,
            WPARAM(ICON_BIG as usize),
            LPARAM(large.0 as isize),
        );
    }
    if !small.is_invalid() {
        let _ = SendMessageW(
            hwnd,
            WM_SETICON,
            WPARAM(ICON_SMALL as usize),
            LPARAM(small.0 as isize),
        );
    }
}

fn widget_height(config: &Config) -> i32 {
    if config.display.compact {
        COMPACT_HEIGHT
    } else {
        WIDGET_HEIGHT
    }
}

#[derive(Clone, Copy)]
struct WidgetLayout {
    width: i32,
    label_w: i32,
    value_w: i32,
    reset_w: i32,
    height: i32,
    rows: usize,
    column_width: i32,
    col_gap: i32,
}

fn widget_font_height(config: &Config) -> i32 {
    if config.display.compact { -10 } else { -11 }
}

fn measure_text(hdc: HDC, font: HFONT, text: &str) -> i32 {
    unsafe {
        let old = SelectObject(hdc, font);
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut rect = RECT::default();
        let _ = DrawTextW(
            hdc,
            &mut wide,
            &mut rect,
            DT_CALCRECT | DT_SINGLELINE,
        );
        SelectObject(hdc, old);
        rect.right
    }
}

fn layout_widget(hdc: HDC, readings: &[Reading], config: &Config) -> WidgetLayout {
    let font = create_font(widget_font_height(config), FW_MEDIUM.0 as i32);
    let mut label_w = 0;
    let mut value_w = 0;
    let mut reset_w = 0;
    for reading in readings {
        let label = if config.display.labels == "short" {
            reading.provider.short_label()
        } else {
            reading.provider.label()
        };
        label_w = label_w.max(measure_text(hdc, font, label));
        value_w = value_w.max(measure_text(hdc, font, &row_value(reading)));
        let reset = row_reset(reading);
        if !reset.is_empty() {
            reset_w = reset_w.max(measure_text(hdc, font, &reset));
        }
    }
    unsafe {
        let _ = DeleteObject(font);
    }

    let pad_left = sc(10);
    let pad_right = sc(8);
    let label_gap = sc(9);
    let reset_gap = sc(6);
    let mut column_width = pad_left + label_w + label_gap + value_w + pad_right;
    if reset_w > 0 {
        column_width += reset_gap + reset_w;
    }
    let count = readings.len().max(1);
    let cols = if count > 3 { 2 } else { 1 };
    let rows = count.div_ceil(cols);
    let row_height = if config.display.compact {
        sc(12)
    } else {
        sc(13)
    };
    let height = sc(widget_height(config)).max(row_height * rows as i32 + sc(4));
    let col_gap = sc(14);
    let width = cols as i32 * column_width + (cols.saturating_sub(1)) as i32 * col_gap;
    WidgetLayout {
        width: (width + sc(4)).max(sc(WIDGET_MIN_WIDTH)),
        label_w,
        value_w,
        reset_w,
        height,
        rows,
        column_width,
        col_gap,
    }
}

fn attach_to_monitor(
    hwnd: HWND,
    monitor: Option<&Monitor>,
    taskbars: &[native_interop::TaskbarWindow],
    taskbar_mode: bool,
) {
    let taskbar = monitor
        .filter(|_| taskbar_mode)
        .and_then(|monitor| monitors::taskbar(monitor, taskbars));
    // Keep ownership of the window: Explorer destroys child windows when a
    // disconnected display's taskbar disappears.
    native_interop::detach_from_taskbar(hwnd);
    if let Some(state) = lock_state().as_mut() {
        state.monitor = monitor.cloned();
        state.taskbar_hwnd = taskbar.map(|taskbar| taskbar.hwnd);
    }
}

fn recover_taskbar_attachment(
    hwnd: HWND,
    monitors: &[Monitor],
    taskbars: &[native_interop::TaskbarWindow],
) {
    let (monitor, taskbar_mode) = {
        let state = lock_state();
        let Some(state) = state.as_ref() else {
            return;
        };
        let monitor = monitors::selected(monitors, &state.config.position);
        let taskbar_mode = state.config.display.dock == "taskbar";
        let taskbar = monitor
            .filter(|_| taskbar_mode)
            .and_then(|monitor| monitors::taskbar(monitor, taskbars));
        let unchanged = match (state.monitor.as_ref(), monitor) {
            (Some(current), Some(selected)) => {
                current.id == selected.id
                    && current.rect == selected.rect
                    && current.work == selected.work
            }
            (None, None) => true,
            _ => false,
        };
        if unchanged
            && state.taskbar_hwnd == taskbar.map(|taskbar| taskbar.hwnd)
            && unsafe { GetParent(hwnd).is_err() }
        {
            return;
        }
        (monitor.cloned(), taskbar_mode)
    };
    attach_to_monitor(hwnd, monitor.as_ref(), taskbars, taskbar_mode);
}

fn position_window() {
    refresh_dpi();
    let (hwnd, offset, taskbar_hwnd, monitor, width, height) = {
        let state = lock_state();
        let Some(state) = state.as_ref() else {
            return;
        };
        (
            state.hwnd.to_hwnd(),
            state.tray_offset,
            state.taskbar_hwnd,
            state.monitor.clone(),
            state.widget_width,
            state.widget_height,
        )
    };
    if let Some(taskbar) = taskbar_hwnd {
        position_taskbar_overlay(hwnd, taskbar, width, height, offset);
    } else {
        position_floating(
            hwnd,
            width,
            height,
            offset,
            monitor.map(|monitor| monitor.work),
        );
    }
}

fn taskbar_tray_left(taskbar_hwnd: HWND, taskbar_rect: RECT) -> i32 {
    native_interop::find_descendant_window(taskbar_hwnd, "TrayNotifyWnd")
        .and_then(native_interop::get_window_rect_safe)
        .map(|tray_rect| tray_rect.left.clamp(taskbar_rect.left, taskbar_rect.right))
        .unwrap_or(taskbar_rect.right)
}

/// Overlay the selected taskbar immediately left of its notification area.
fn position_taskbar_overlay(
    hwnd: HWND,
    taskbar_hwnd: HWND,
    width: i32,
    height: i32,
    offset: i32,
) {
    let Some(taskbar_rect) = native_interop::get_taskbar_rect(taskbar_hwnd)
        .or_else(|| native_interop::get_window_rect_safe(taskbar_hwnd))
    else {
        return;
    };
    let tray_left = taskbar_tray_left(taskbar_hwnd, taskbar_rect);
    let max_offset = (tray_left - taskbar_rect.left - width).max(0);
    let offset = offset.clamp(0, max_offset);
    let changed = if let Some(state) = lock_state().as_mut() {
        if state.tray_offset != offset {
            state.tray_offset = offset;
            state.config.position.offset = offset;
            true
        } else {
            false
        }
    } else {
        false
    };
    if changed {
        save_config();
    }
    let x = tray_left - width - offset;
    let y = taskbar_rect.top
        + ((taskbar_rect.bottom - taskbar_rect.top - height) / 2).max(0);
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE,
        );
    }
}

fn position_floating(hwnd: HWND, width: i32, height: i32, offset: i32, work: Option<RECT>) {
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work = if let Some(work) = work {
            work
        } else if GetMonitorInfoW(monitor, &mut info).as_bool() {
            info.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: GetSystemMetrics(SM_CXSCREEN),
                bottom: GetSystemMetrics(SM_CYSCREEN),
            }
        };
        let max_offset = (work.right - work.left - width - sc(24)).max(0);
        let x = (work.right - width - sc(24) - offset.clamp(0, max_offset)).max(work.left);
        let y = (work.bottom - height - sc(24)).max(work.top);
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, width, height, SWP_NOACTIVATE);
    }
}

fn save_config() {
    let (config, path, hwnd) = {
        let state = lock_state();
        let Some(state) = state.as_ref() else {
            return;
        };
        (state.config.clone(), state.config_path.clone(), state.hwnd.to_hwnd())
    };
    match config::save(&config, &path) {
        Ok(saved) => {
            if let Some(state) = lock_state().as_mut() { state.config_path = saved; }
        }
        Err(error) => {
            diagnose::log_error("unable to save config", &error);
            show_message(hwnd, i18n::s().settings, &error, MB_OK | MB_ICONERROR);
        }
    }
}

fn spawn_poll(hwnd: HWND) {
    {
        let mut state = lock_state();
        let Some(state) = state.as_mut() else {
            return;
        };
        if state.polling {
            state.poll_again = true;
            return;
        }
        state.polling = true;
    }
    let send = SendHwnd::from_hwnd(hwnd);
    std::thread::spawn(move || do_poll(send));
}

fn do_poll(send: SendHwnd) {
    let hwnd = send.to_hwnd();
    let config = {
        let state = lock_state();
        let Some(state) = state.as_ref() else {
            return;
        };
        state.config.clone()
    };

    let readings = providers::poll_all(&config);
    diagnose::log(format!(
        "poll finished: {}",
        readings
            .iter()
            .map(|reading| format!(
                "{}={:?}/{:?}",
                reading.provider.label(),
                reading.state,
                reading.value
            ))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    {
        let mut guard = lock_state();
        let Some(state) = guard.as_mut() else {
            return;
        };
        let mut merged = readings;
        for reading in &mut merged {
            let previous = state
                .readings
                .iter()
                .find(|previous| previous.provider == reading.provider)
                .cloned();
            if reading.state.is_error()
                && !reading.state.is_missing()
                && previous.as_ref().is_some_and(|previous| previous.has_value())
            {
                let mut stale = previous.unwrap();
                stale.state = State::Stale;
                stale.title = reading.title.clone();
                stale.detail = reading.detail.clone();
                *reading = stale;
            }
        }
        state.readings = merged;
        state.polling = false;
        let again = std::mem::take(&mut state.poll_again);
        if again {
            // The configuration changed while this poll was running.
            // Drop the state lock before starting the replacement poll.
            drop(guard);
            spawn_poll(hwnd);
            return;
        }
    }
    unsafe {
        let _ = PostMessageW(hwnd, WM_APP_USAGE_UPDATED, WPARAM(0), LPARAM(0));
    }
}

fn sync_tray(hwnd: HWND) {
    let tooltip = tray_summary();
    tray::sync(hwnd, &tooltip);
}

fn tray_summary() -> String {
    let state = lock_state();
    let Some(state) = state.as_ref() else {
        return "Agent Limit Monitor".to_string();
    };
    let mut parts = Vec::new();
    for reading in &state.readings {
        let value = row_value(reading);
        let reset = row_reset(reading);
        if reset.is_empty() {
            parts.push(format!("{} {value}", reading.provider.label()));
        } else {
            parts.push(format!("{} {value} {reset}", reading.provider.label()));
        }
    }
    parts.join(" · ")
}

fn render_widget() {
    refresh_dpi();
    let (hwnd, is_dark, readings, config) = {
        let state = lock_state();
        let Some(state) = state.as_ref() else {
            return;
        };
        (
            state.hwnd.to_hwnd(),
            state.is_dark,
            state.readings.clone(),
            state.config.clone(),
        )
    };

    let layout = unsafe {
        let screen = GetDC(hwnd);
        let layout = layout_widget(screen, &readings, &config);
        ReleaseDC(hwnd, screen);
        layout
    };
    let width = layout.width;
    let height = layout.height;
    let resized = {
        let mut state = lock_state();
        match state.as_mut() {
            Some(state) if state.widget_width != width || state.widget_height != height => {
                state.widget_width = width;
                state.widget_height = height;
                true
            }
            _ => false,
        }
    };
    if resized {
        position_window();
    }
    let bg = if is_dark {
        Color::from_hex("#1C1C1C")
    } else {
        Color::from_hex("#F3F3F3")
    };

    unsafe {
        let screen = GetDC(hwnd);
        let mem = CreateCompatibleDC(screen);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: 0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let dib =
            CreateDIBSection(mem, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap_or_default();
        if dib.is_invalid() || bits.is_null() {
            let _ = DeleteDC(mem);
            ReleaseDC(hwnd, screen);
            return;
        }
        let old = SelectObject(mem, dib);
        paint_widget(mem, width, height, is_dark, &readings, &config, &bg, &layout);

        let bg_ref = bg.to_colorref();
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (width * height) as usize);
        for pixel in pixels.iter_mut() {
            let rgb = *pixel & 0x00FF_FFFF;
            // Alpha zero makes Windows pass mouse input through a layered
            // window.  Keep a single, visually imperceptible alpha unit so
            // the transparent taskbar surface remains draggable everywhere.
            *pixel = if config.display.dock == "taskbar" && rgb == bg_ref {
                0x0100_0000
            } else {
                rgb | 0xFF00_0000
            };
        }

        let size = SIZE { cx: width, cy: height };
        let source = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: 0,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: 1,
        };
        let _ = UpdateLayeredWindow(
            hwnd,
            screen,
            None,
            Some(&size),
            mem,
            Some(&source),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );

        SelectObject(mem, old);
        let _ = DeleteObject(dib);
        let _ = DeleteDC(mem);
        ReleaseDC(hwnd, screen);
    }

    if is_tooltip_visible() {
        render_tooltip();
    }
}

fn paint_widget(
    hdc: HDC,
    width: i32,
    height: i32,
    is_dark: bool,
    readings: &[Reading],
    config: &Config,
    bg: &Color,
    layout: &WidgetLayout,
) {
    unsafe {
        let rect = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        let brush = CreateSolidBrush(COLORREF(bg.to_colorref()));
        FillRect(hdc, &rect, brush);
        let _ = DeleteObject(brush);

        let grip = CreateSolidBrush(COLORREF(native_interop::colorref(
            if is_dark { 90 } else { 180 },
            if is_dark { 90 } else { 180 },
            if is_dark { 90 } else { 180 },
        )));
        let grip_rect = RECT {
            left: 0,
            top: sc(8),
            right: sc(2),
            bottom: height - sc(8),
        };
        FillRect(hdc, &grip_rect, grip);
        let _ = DeleteObject(grip);

        let fg = if is_dark {
            Color::from_hex("#F2F2F2")
        } else {
            Color::from_hex("#1A1A1A")
        };
        let muted = if is_dark {
            Color::from_hex("#9A9A9A")
        } else {
            Color::from_hex("#6B6B6B")
        };
        let warning = if is_dark {
            Color::from_hex("#E5B567")
        } else {
            Color::from_hex("#9A5B00")
        };
        let critical = if is_dark {
            Color::from_hex("#F07167")
        } else {
            Color::from_hex("#B42318")
        };

        let _ = SetBkMode(hdc, TRANSPARENT);
        let font = create_font(widget_font_height(config), FW_MEDIUM.0 as i32);
        let old_font = SelectObject(hdc, font);

        let row_height = if config.display.compact {
            sc(12)
        } else {
            sc(13)
        };
        let top = (height - row_height * layout.rows as i32) / 2;

        for (index, reading) in readings.iter().enumerate() {
            let column = index / layout.rows;
            let row = index % layout.rows;
            let base_x = sc(4) + column as i32 * (layout.column_width + layout.col_gap);
            let label_left = base_x + sc(10);
            let label_right = label_left + layout.label_w;
            let value_left = label_right + sc(9);
            let value_right = value_left + layout.value_w;
            let reset_left = value_right + sc(6);
            let reset_right = reset_left + layout.reset_w;
            let row_top = top + row as i32 * row_height;
            let row_bottom = row_top + row_height;
            let label = if config.display.labels == "short" {
                reading.provider.short_label()
            } else {
                reading.provider.label()
            };
            let mut label_rect = RECT {
                left: label_left,
                top: row_top,
                right: label_right,
                bottom: row_bottom,
            };
            draw_text(
                hdc,
                label,
                &mut label_rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                muted,
            );

            let value = row_value(reading);
            let color = if reading.state.is_missing()
                || matches!(reading.state, State::Stale | State::Loading)
            {
                muted
            } else {
                match reading.state {
                    State::Critical => critical,
                    State::Warning => warning,
                    _ => fg,
                }
            };
            let mut value_rect = RECT {
                left: value_left,
                top: row_top,
                right: value_right,
                bottom: row_bottom,
            };
            draw_text(
                hdc,
                &value,
                &mut value_rect,
                DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
                color,
            );

            let reset = row_reset(reading);
            if !reset.is_empty() {
                let mut reset_rect = RECT {
                    left: reset_left,
                    top: row_top,
                    right: reset_right,
                    bottom: row_bottom,
                };
                draw_text(
                    hdc,
                    &reset,
                    &mut reset_rect,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                    muted,
                );
            }
        }

        SelectObject(hdc, old_font);
        let _ = DeleteObject(font);
    }
}

fn create_font(height: i32, weight: i32) -> HFONT {
    theme::ui_font(CURRENT_DPI.load(Ordering::Relaxed), height, weight)
}

fn draw_text(hdc: HDC, text: &str, rect: &mut RECT, flags: DRAW_TEXT_FORMAT, color: Color) {
    unsafe {
        let _ = SetTextColor(hdc, COLORREF(color.to_colorref()));
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let _ = DrawTextW(hdc, &mut wide, rect, flags);
    }
}

fn is_tooltip_visible() -> bool {
    lock_state()
        .as_ref()
        .map(|state| state.tooltip_visible)
        .unwrap_or(false)
}

enum TipRow {
    Title { text: String, color: Color },
    Detail {
        label: String,
        value: String,
        reset: Option<String>,
        color: Color,
    },
    Gap,
}

fn tip_lines(readings: &[Reading], is_dark: bool) -> Vec<TipRow> {
    let fg = if is_dark {
        Color::from_hex("#F2F2F2")
    } else {
        Color::from_hex("#1A1A1A")
    };
    let muted = if is_dark {
        Color::from_hex("#9A9A9A")
    } else {
        Color::from_hex("#6B6B6B")
    };
    let mut rows = Vec::new();
    for (index, reading) in readings.iter().enumerate() {
        if index > 0 {
            rows.push(TipRow::Gap);
        }
        rows.push(TipRow::Title {
            text: reading.title.clone(),
            color: fg,
        });
        if reading.detail.is_empty() {
            rows.push(TipRow::Detail {
                label: String::new(),
                value: row_value(reading),
                reset: None,
                color: muted,
            });
        } else {
            for line in &reading.detail {
                rows.push(TipRow::Detail {
                    label: line.label.clone(),
                    value: line.value.clone(),
                    reset: line.reset.clone(),
                    color: if reading.state.is_missing() {
                        muted
                    } else {
                        fg
                    },
                });
            }
        }
        if reading.state == State::Stale {
            rows.push(TipRow::Detail {
                label: String::new(),
                value: i18n::s().stale.to_string(),
                reset: None,
                color: muted,
            });
        }
    }

    rows
}

struct TipLayout {
    width: i32,
    height: i32,
    label_w: i32,
}

fn tip_layout(hdc: HDC, rows: &[TipRow]) -> TipLayout {
    let body = create_font(-11, FW_NORMAL.0 as i32);
    let title = create_font(-12, FW_SEMIBOLD.0 as i32);
    let mut label_w = 0;
    let mut content_w = 0;
    for row in rows {
        match row {
            TipRow::Title { text, .. } => content_w = content_w.max(measure_text(hdc, title, text)),
            TipRow::Detail { label, .. } if !label.is_empty() => {
                label_w = label_w.max(measure_text(hdc, body, label));
            }
            TipRow::Detail { value, .. } => {
                content_w = content_w.max(measure_text(hdc, body, value));
            }
            TipRow::Gap => {}
        }
    }
    label_w += sc(8);

    let mut row_width = 0;
    for row in rows {
        if let TipRow::Detail {
            label,
            value,
            reset,
            ..
        } = row
        {
            if label.is_empty() {
                continue;
            }
            let mut width = label_w + sc(8) + measure_text(hdc, body, value);
            if let Some(reset) = reset {
                width += sc(10) + measure_text(hdc, body, reset);
            }
            row_width = row_width.max(width);
        }
    }
    let width = (TIP_PAD * 2 + row_width)
        .max(content_w + TIP_PAD * 2)
        .max(sc(250))
        .min(sc(580));

    let mut height = TIP_PAD * 2;
    for row in rows {
        height += match row {
            TipRow::Title { .. } => sc(18),
            TipRow::Detail { .. } => sc(16),
            TipRow::Gap => sc(6),
        };
    }
    unsafe {
        let _ = DeleteObject(body);
        let _ = DeleteObject(title);
    }
    TipLayout {
        width,
        height: height.clamp(sc(72), sc(TIP_MAX_HEIGHT)),
        label_w,
    }
}

fn render_tooltip() {
    let (hwnd, readings, is_dark, widget) = {
        let state = lock_state();
        let Some(state) = state.as_ref() else {
            return;
        };
        (
            state.tip_hwnd.to_hwnd(),
            state.readings.clone(),
            state.is_dark,
            state.hwnd.to_hwnd(),
        )
    };
    if !is_tooltip_visible() {
        return;
    }

    let rows = tip_lines(&readings, is_dark);
    let layout = unsafe {
        let screen = GetDC(hwnd);
        let layout = tip_layout(screen, &rows);
        ReleaseDC(hwnd, screen);
        layout
    };
    let width = layout.width;
    let height = layout.height;
    let bg = if is_dark {
        Color::from_hex("#2B2B2B")
    } else {
        Color::from_hex("#FFFFFF")
    };
    let border = if is_dark {
        Color::from_hex("#3C3C3C")
    } else {
        Color::from_hex("#D8D8D8")
    };

    unsafe {
        let screen = GetDC(hwnd);
        let mem = CreateCompatibleDC(screen);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: 0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let dib =
            CreateDIBSection(mem, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap_or_default();
        if dib.is_invalid() || bits.is_null() {
            let _ = DeleteDC(mem);
            ReleaseDC(hwnd, screen);
            return;
        }
        let old = SelectObject(mem, dib);

        let full = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        let brush = CreateSolidBrush(COLORREF(bg.to_colorref()));
        FillRect(mem, &full, brush);
        let _ = DeleteObject(brush);
        let border_brush = CreateSolidBrush(COLORREF(border.to_colorref()));
        let _ = FrameRect(mem, &full, border_brush);
        let _ = DeleteObject(border_brush);

        let fg = if is_dark {
            Color::from_hex("#F2F2F2")
        } else {
            Color::from_hex("#1A1A1A")
        };
        let muted = if is_dark {
            Color::from_hex("#9A9A9A")
        } else {
            Color::from_hex("#6B6B6B")
        };
        let _ = SetBkMode(mem, TRANSPARENT);
        let body = create_font(-11, FW_NORMAL.0 as i32);
        let title_font = create_font(-12, FW_SEMIBOLD.0 as i32);
        let old_font = SelectObject(mem, body);

        let title_line = sc(18);
        let detail_line = sc(16);
        let gap_line = sc(6);
        let label_left = TIP_PAD;
        let label_right = label_left + layout.label_w;
        let value_left = label_right + sc(8);

        let mut y = TIP_PAD;
        for row in &rows {
            match row {
                TipRow::Title { text, color } => {
                    SelectObject(mem, title_font);
                    let mut rect = RECT {
                        left: TIP_PAD,
                        top: y,
                        right: width - TIP_PAD,
                        bottom: y + title_line,
                    };
                    draw_text(
                        mem,
                        text,
                        &mut rect,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                        *color,
                    );
                    SelectObject(mem, body);
                    y += title_line;
                }
                TipRow::Detail {
                    label,
                    value,
                    reset,
                    color,
                } => {
                    if label.is_empty() {
                        let mut rect = RECT {
                            left: TIP_PAD,
                            top: y,
                            right: width - TIP_PAD,
                            bottom: y + detail_line,
                        };
                        draw_text(
                            mem,
                            value,
                            &mut rect,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                            *color,
                        );
                    } else {
                        let mut label_rect = RECT {
                            left: label_left,
                            top: y,
                            right: label_right,
                            bottom: y + detail_line,
                        };
                        draw_text(
                            mem,
                            label,
                            &mut label_rect,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                            muted,
                        );
                        let value_width = measure_text(mem, body, value);
                        let reset_left = value_left + value_width + sc(10);
                        let right = if reset.is_some() {
                            reset_left - sc(6)
                        } else {
                            width - TIP_PAD
                        };
                        let mut value_rect = RECT {
                            left: value_left,
                            top: y,
                            right: right,
                            bottom: y + detail_line,
                        };
                        draw_text(
                            mem,
                            value,
                            &mut value_rect,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                            *color,
                        );
                        if let Some(reset) = reset {
                            let reset_width = measure_text(mem, body, reset) + sc(4);
                            let mut reset_rect = RECT {
                                left: reset_left,
                                top: y,
                                right: reset_left + reset_width,
                                bottom: y + detail_line,
                            };
                            draw_text(
                                mem,
                                reset,
                                &mut reset_rect,
                                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                                muted,
                            );
                        }
                    }
                    y += detail_line;
                }
                TipRow::Gap => {
                    y += gap_line;
                }
            }
        }

        SelectObject(mem, old_font);
        let _ = DeleteObject(body);
        let _ = DeleteObject(title_font);
        let _ = fg;

        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (width * height) as usize);
        for pixel in pixels.iter_mut() {
            *pixel = (*pixel & 0x00FF_FFFF) | 0xD900_0000;
        }

        let (x, y_pos) = tooltip_position(widget, width, height);
        let size = SIZE {
            cx: width,
            cy: height,
        };
        let source = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: 0,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: 1,
        };
        let _ = UpdateLayeredWindow(
            hwnd,
            screen,
            Some(&POINT { x, y: y_pos }),
            Some(&size),
            mem,
            Some(&source),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y_pos,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );

        SelectObject(mem, old);
        let _ = DeleteObject(dib);
        let _ = DeleteDC(mem);
        ReleaseDC(hwnd, screen);
    }
}

fn tooltip_position(widget: HWND, width: i32, height: i32) -> (i32, i32) {
    unsafe {
        let mut rect = RECT::default();
        let _ = GetWindowRect(widget, &mut rect);
        let monitor = MonitorFromWindow(widget, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work = if GetMonitorInfoW(monitor, &mut info).as_bool() {
            info.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: GetSystemMetrics(SM_CXSCREEN),
                bottom: GetSystemMetrics(SM_CYSCREEN),
            }
        };
        let mut x = rect.left;
        if x + width > work.right {
            x = work.right - width;
        }
        x = x.max(work.left);
        let mut y = rect.bottom + sc(6);
        if y + height > work.bottom {
            y = rect.top - height - sc(20);
        }
        y = y.max(work.top);
        (x, y)
    }
}

fn show_tooltip() {
    let tip = {
        let mut state = lock_state();
        let Some(state) = state.as_mut() else {
            return;
        };
        state.tooltip_visible = true;
        state.tip_hwnd.to_hwnd()
    };
    render_tooltip();
    unsafe {
        let _ = SetWindowPos(
            tip,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        let _ = SetTimer(
            lock_state()
                .as_ref()
                .map(|state| state.hwnd.to_hwnd())
                .unwrap_or_default(),
            TIMER_TOPMOST,
            200,
            None,
        );
    }
}

fn hide_tooltip() {
    let tip = {
        let mut state = lock_state();
        let Some(state) = state.as_mut() else {
            return;
        };
        if !state.tooltip_visible {
            return;
        }
        state.tooltip_visible = false;
        state.hover_armed = false;
        state.tip_hwnd.to_hwnd()
    };
    unsafe {
        let _ = ShowWindow(tip, SW_HIDE);
        if let Some(state) = lock_state().as_ref() {
            let _ = KillTimer(state.hwnd.to_hwnd(), TIMER_TOPMOST);
        }
    }
}

fn cursor_inside(hwnd: HWND) -> bool {
    unsafe {
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err() {
            return false;
        }
        point.x >= rect.left
            && point.x < rect.right
            && point.y >= rect.top
            && point.y < rect.bottom
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        // The widget is a per-pixel layered window.  Make its entire bounds
        // an input target, including the intentionally transparent background.
        WM_NCHITTEST => LRESULT(HTCLIENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut paint);
            let _ = EndPaint(hwnd, &paint);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
            recover_taskbar_attachment(hwnd, &monitors::find(), &native_interop::find_taskbars());
            refresh_dpi();
            position_window();
            render_widget();
            LRESULT(0)
        }
        WM_DPICHANGED => {
            CURRENT_DPI.store((wparam.0 & 0xFFFF) as u32, Ordering::Relaxed);
            position_window();
            render_widget();
            LRESULT(0)
        }
        WM_TIMER => {
            match wparam.0 {
                TIMER_POLL => spawn_poll(hwnd),
                TIMER_COUNTDOWN => render_widget(),
                TIMER_RESET_POLL => spawn_poll(hwnd),
                TIMER_REPOSITION => {
                    recover_taskbar_attachment(hwnd, &monitors::find(), &native_interop::find_taskbars());
                    position_window();
                }
                TIMER_THEME => {
                    let changed = {
                        let mut state = lock_state();
                        let Some(state) = state.as_mut() else {
                            return LRESULT(0);
                        };
                        let dark = theme::is_dark_mode();
                        if state.is_dark != dark {
                            state.is_dark = dark;
                            true
                        } else {
                            false
                        }
                    };
                    if changed {
                        render_widget();
                    }
                }
                TIMER_TOPMOST => {
                    let tip = lock_state()
                        .as_ref()
                        .map(|state| state.tip_hwnd.to_hwnd())
                        .unwrap_or_default();
                    if is_tooltip_visible() {
                        let _ = SetWindowPos(
                            tip,
                            HWND_TOPMOST,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                        );
                    }
                }
                TIMER_HOVER => {
                    let visible = is_tooltip_visible();
                    if !visible && cursor_inside(hwnd) {
                        show_tooltip();
                    }
                    if let Some(state) = lock_state().as_mut() {
                        state.hover_armed = false;
                    }
                    let _ = KillTimer(hwnd, TIMER_HOVER);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_APP_USAGE_UPDATED => {
            render_widget();
            if is_tooltip_visible() {
                render_tooltip();
            }
            sync_tray(hwnd);
            LRESULT(0)
        }
        WM_APP_UPDATE_CHECKED => {
            handle_update_check_result(hwnd);
            LRESULT(0)
        }
        WM_APP_UPDATE_INSTALLED => {
            handle_update_install_result(hwnd);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let dragging = {
                let state = lock_state();
                state
                    .as_ref()
                    .map(|state| state.dragging)
                    .unwrap_or(false)
            };
            if dragging {
                drag_widget();
                return LRESULT(0);
            }

            let (armed, visible, tracking) = {
                let state = lock_state();
                state
                    .as_ref()
                    .map(|state| {
                        (
                            state.hover_armed,
                            state.tooltip_visible,
                            state.hover_tracking,
                        )
                    })
                    .unwrap_or((false, false, false))
            };
            if !tracking {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut track);
                if let Some(state) = lock_state().as_mut() {
                    state.hover_tracking = true;
                }
            }
            if !visible && !armed {
                let _ = SetTimer(hwnd, TIMER_HOVER, TIP_DELAY_MS, None);
                if let Some(state) = lock_state().as_mut() {
                    state.hover_armed = true;
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE_MSG => {
            let _ = KillTimer(hwnd, TIMER_HOVER);
            if let Some(state) = lock_state().as_mut() {
                state.hover_armed = false;
                state.hover_tracking = false;
            }
            hide_tooltip();
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            hide_tooltip();
            let mut point = POINT::default();
            let _ = GetCursorPos(&mut point);
            if let Some(state) = lock_state().as_mut() {
                state.dragging = true;
                state.drag_start_mouse_x = point.x;
                state.drag_start_offset = state.tray_offset;
            }
            let _ = SetCapture(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            finish_drag();
            LRESULT(0)
        }
        WM_CAPTURECHANGED | WM_CANCELMODE => {
            finish_drag();
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            hide_tooltip();
            show_context_menu(hwnd);
            LRESULT(0)
        }
        WM_COMMAND => {
            handle_menu_command(hwnd, wparam.0 as u16);
            LRESULT(0)
        }
        _ if msg == WM_APP_TRAY => {
            match tray::handle_message(lparam) {
                tray::TrayAction::ToggleWidget => toggle_widget(hwnd),
                tray::TrayAction::ShowContextMenu => show_context_menu(hwnd),
                tray::TrayAction::None => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            diagnose::log("WM_DESTROY received");
            crate::openrouter_webview::stop();
            tray::remove(hwnd);
            let _ = KillTimer(hwnd, TIMER_POLL);
            let _ = KillTimer(hwnd, TIMER_COUNTDOWN);
            let _ = KillTimer(hwnd, TIMER_RESET_POLL);
            let _ = KillTimer(hwnd, TIMER_REPOSITION);
            let _ = KillTimer(hwnd, TIMER_THEME);
            let _ = KillTimer(hwnd, TIMER_HOVER);
            let _ = KillTimer(hwnd, TIMER_TOPMOST);
            if let Some(tip) = lock_state()
                .as_ref()
                .map(|state| state.tip_hwnd.to_hwnd())
            {
                let _ = DestroyWindow(tip);
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn drag_widget() {
    let mut point = POINT::default();
    let _ = unsafe { GetCursorPos(&mut point) };
    {
        let mut state = lock_state();
        let Some(state) = state.as_mut() else {
            return;
        };
        let delta = state.drag_start_mouse_x - point.x;
        state.tray_offset = state.drag_start_offset.saturating_add(delta).max(0);
        state.config.position.offset = state.tray_offset;
    }
    position_window();
}

fn finish_drag() {
    let (hwnd, changed) = {
        let mut state = lock_state();
        match state.as_mut() {
            Some(state) if state.dragging => {
                state.dragging = false;
                (
                    state.hwnd.to_hwnd(),
                    state.tray_offset != state.drag_start_offset,
                )
            }
            _ => return,
        }
    };
    unsafe {
        if GetCapture() == hwnd {
            let _ = ReleaseCapture();
        }
    }
    if changed {
        save_config();
    }
}

fn toggle_widget(hwnd: HWND) {
    let visible = {
        let mut state = lock_state();
        let Some(state) = state.as_mut() else {
            return;
        };
        state.widget_visible = !state.widget_visible;
        if !state.widget_visible {
            state.tooltip_visible = false;
        }
        state.widget_visible
    };
    if visible {
        position_window();
        let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        render_widget();
    } else {
        hide_tooltip();
        let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
    }
}

fn show_context_menu(hwnd: HWND) {
    let monitors = monitors::find();
    let (interval, config) = {
        let state = lock_state();
        match state.as_ref() {
            Some(state) => (state.config.poll_interval_secs, state.config.clone()),
            None => (120, Config::default()),
        }
    };
    let ui = i18n::s();
    let autostart_enabled = autostart::is_enabled();

    unsafe {
        let menu = CreatePopupMenu().unwrap();
        append_menu(menu, MENU_ITEM_FLAGS(0), IDM_REFRESH, ui.refresh);

        let settings_menu = CreatePopupMenu().unwrap();

        let freq_menu = CreatePopupMenu().unwrap();
        for (id, secs, label) in [
            (IDM_FREQ_1MIN, 60u64, ui.min1),
            (IDM_FREQ_2MIN, 120, ui.min2),
            (IDM_FREQ_5MIN, 300, ui.min5),
            (IDM_FREQ_15MIN, 900, ui.min15),
            (IDM_FREQ_1HOUR, 3600, ui.hour1),
        ] {
            let flags = if interval == secs { MF_CHECKED } else { MENU_ITEM_FLAGS(0) };
            append_menu(freq_menu, flags, id, label);
        }
        append_submenu(settings_menu, freq_menu, ui.interval);

        let models_menu = CreatePopupMenu().unwrap();
        let openrouter_menu = CreatePopupMenu().unwrap();
        append_menu(openrouter_menu, MENU_ITEM_FLAGS(0), IDM_OPENROUTER_WEB, ui.openrouter_web);
        append_menu(openrouter_menu, MENU_ITEM_FLAGS(0), IDM_OPENROUTER_KEY, ui.openrouter_key);
        append_menu(openrouter_menu, MENU_ITEM_FLAGS(0), IDM_OPENROUTER_REMOVE_KEY, ui.openrouter_remove_key);
        let mut openrouter_index = 0;
        for (id, provider, label) in [
            (IDM_MODEL_CHATGPT, ProviderId::ChatGpt, "ChatGPT"),
            (IDM_MODEL_ZAI, ProviderId::Zai, "Z.AI AutoClaw"),
            (IDM_MODEL_DEEPSEEK, ProviderId::DeepSeek, "DeepSeek"),
            (IDM_MODEL_CLAUDE, ProviderId::Claude, "Claude Code"),
            (IDM_MODEL_ANTIGRAVITY, ProviderId::Antigravity, "Antigravity"),
            (IDM_MODEL_COPILOT, ProviderId::Copilot, "GitHub Copilot"),
            (IDM_MODEL_OPENROUTER, ProviderId::OpenRouter, "OpenRouter"),
        ] {
            let flags = if providers::is_enabled(&config, provider) {
                MF_CHECKED
            } else {
                MENU_ITEM_FLAGS(0)
            };
            if provider == ProviderId::OpenRouter {
                openrouter_index = GetMenuItemCount(models_menu);
                let label = native_interop::wide_str(label);
                let _ = AppendMenuW(models_menu, flags | MF_POPUP, openrouter_menu.0 as usize, PCWSTR(label.as_ptr()));
            } else {
                append_menu(models_menu, flags, id, label);
            }
        }
        append_submenu(settings_menu, models_menu, ui.models);
        if let Some(monitor_menu) = create_monitor_menu(&monitors, &config.position) {
            append_submenu(settings_menu, monitor_menu, ui.monitor);
        }

        let auto_flags = if autostart_enabled {
            MF_CHECKED
        } else {
            MENU_ITEM_FLAGS(0)
        };
        append_menu(settings_menu, auto_flags, IDM_AUTOSTART, ui.autostart);

        let language_menu = CreatePopupMenu().unwrap();
        let system_flags = if config.language.trim().is_empty()
            || config.language.eq_ignore_ascii_case("system")
        {
            MF_CHECKED
        } else {
            MENU_ITEM_FLAGS(0)
        };
        append_menu(
            language_menu,
            system_flags,
            IDM_LANG_SYSTEM,
            ui.system_default,
        );
        for (id, lang) in [
            (IDM_LANG_EN, Lang::En),
            (IDM_LANG_ZH, Lang::Zh),
            (IDM_LANG_ES, Lang::Es),
            (IDM_LANG_HI, Lang::Hi),
            (IDM_LANG_FR, Lang::Fr),
            (IDM_LANG_RU, Lang::Ru),
        ] {
            let flags = if Lang::from_code(&config.language) == Some(lang) {
                MF_CHECKED
            } else {
                MENU_ITEM_FLAGS(0)
            };
            append_menu(language_menu, flags, id, lang.native_label());
        }
        append_submenu(settings_menu, language_menu, ui.language);

        append_submenu(menu, settings_menu, ui.settings);
        append_menu(menu, MENU_ITEM_FLAGS(0), IDM_RESET_POSITION, ui.reset_position);

        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_menu(
            menu,
            MENU_ITEM_FLAGS(0),
            IDM_UPDATE_CHECK,
            &format!("{} (v {})", ui.update_app, env!("CARGO_PKG_VERSION")),
        );
        append_menu(menu, MENU_ITEM_FLAGS(0), IDM_EXIT, ui.exit);

        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        let _ = SetForegroundWindow(hwnd);
        let command = crate::provider_menu::track(
            menu, models_menu, openrouter_index, IDM_MODEL_OPENROUTER, hwnd, point,
        );
        let _ = DestroyMenu(menu);
        if (IDM_MONITOR_FIRST..=IDM_MONITOR_LAST).contains(&command) {
            if let Some(monitor) = monitors.get((command - IDM_MONITOR_FIRST) as usize) {
                set_monitor(hwnd, &monitor.id, &monitors::find(), &native_interop::find_taskbars());
            }
        } else {
            handle_menu_command(hwnd, command);
        }
    }
}

unsafe fn create_monitor_menu(
    monitors: &[Monitor],
    position: &config::PositionConfig,
) -> Option<HMENU> {
    if monitors.len() <= 1 {
        return None;
    }
    let menu = CreatePopupMenu().ok()?;
    let selected = monitors::selected(monitors, position);
    for (index, monitor) in monitors
        .iter()
        .take((IDM_MONITOR_LAST - IDM_MONITOR_FIRST + 1) as usize)
        .enumerate()
    {
        let flags = if selected.is_some_and(|selected| selected.id == monitor.id) {
            MF_CHECKED
        } else {
            MENU_ITEM_FLAGS(0)
        };
        let primary = if monitor.primary {
            format!(" ({})", i18n::s().primary_monitor)
        } else {
            String::new()
        };
        let label = format!(
            "{} {}{} — {} × {}",
            i18n::s().monitor,
            monitor.number,
            primary,
            monitor.rect.right - monitor.rect.left,
            monitor.rect.bottom - monitor.rect.top
        );
        append_menu(menu, flags, IDM_MONITOR_FIRST + index as u16, &label);
    }
    Some(menu)
}

unsafe fn append_menu(menu: HMENU, flags: MENU_ITEM_FLAGS, id: u16, label: &str) {
    let wide = native_interop::wide_str(label);
    let _ = AppendMenuW(menu, flags, id as usize, PCWSTR::from_raw(wide.as_ptr()));
}

unsafe fn append_submenu(menu: HMENU, submenu: HMENU, label: &str) {
    let wide = native_interop::wide_str(label);
    let _ = AppendMenuW(
        menu,
        MF_POPUP,
        submenu.0 as usize,
        PCWSTR::from_raw(wide.as_ptr()),
    );
}

fn handle_menu_command(hwnd: HWND, id: u16) {
    diagnose::log(format!("menu command id={id}"));
    match id {
        IDM_REFRESH => {
            spawn_poll(hwnd);
        }
        IDM_EXIT => {
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        IDM_FREQ_1MIN => set_poll_interval(hwnd, 60),
        IDM_FREQ_2MIN => set_poll_interval(hwnd, 120),
        IDM_FREQ_5MIN => set_poll_interval(hwnd, 300),
        IDM_FREQ_15MIN => set_poll_interval(hwnd, 900),
        IDM_FREQ_1HOUR => set_poll_interval(hwnd, 3600),
        IDM_MODEL_CHATGPT => toggle_provider(hwnd, ProviderId::ChatGpt),
        IDM_MODEL_ZAI => toggle_provider(hwnd, ProviderId::Zai),
        IDM_MODEL_DEEPSEEK => toggle_provider(hwnd, ProviderId::DeepSeek),
        IDM_MODEL_CLAUDE => toggle_provider(hwnd, ProviderId::Claude),
        IDM_MODEL_ANTIGRAVITY => toggle_provider(hwnd, ProviderId::Antigravity),
        IDM_MODEL_COPILOT => toggle_provider(hwnd, ProviderId::Copilot),
        IDM_MODEL_OPENROUTER => toggle_provider(hwnd, ProviderId::OpenRouter),
        IDM_OPENROUTER_WEB => set_openrouter_mode(hwnd, false),
        IDM_OPENROUTER_KEY => connect_openrouter_key(hwnd),
        IDM_OPENROUTER_REMOVE_KEY => {
            match crate::credentials::delete_generic(providers::openrouter::KEY_TARGET) {
                Ok(()) => set_openrouter_mode(hwnd, false),
                Err(error) => { show_message(hwnd, "OpenRouter", &error, MB_OK | MB_ICONERROR); }
            }
        }
        IDM_UPDATE_CHECK => check_updates(hwnd),
        IDM_AUTOSTART => toggle_autostart(hwnd),
        IDM_LANG_SYSTEM => set_language(hwnd, "system"),
        IDM_LANG_EN => set_language(hwnd, "en"),
        IDM_LANG_ZH => set_language(hwnd, "zh"),
        IDM_LANG_ES => set_language(hwnd, "es"),
        IDM_LANG_HI => set_language(hwnd, "hi"),
        IDM_LANG_FR => set_language(hwnd, "fr"),
        IDM_LANG_RU => set_language(hwnd, "ru"),
        IDM_RESET_POSITION => reset_position(hwnd, &monitors::find(), &native_interop::find_taskbars()),
        _ => {}
    }
}

fn toggle_autostart(hwnd: HWND) {
    let enabled = autostart::is_enabled();
    if let Err(_) = autostart::set_enabled(!enabled) {
        show_message(
            hwnd,
            i18n::s().autostart,
            i18n::s().autostart_failed,
            MB_OK | MB_ICONWARNING,
        );
    }
}

fn set_language(hwnd: HWND, code: &str) {
    {
        let mut state = lock_state();
        let Some(state) = state.as_mut() else {
            return;
        };
        state.config.language = code.to_string();
    }
    i18n::set(i18n::for_config(code));
    save_config();
    render_widget();
    sync_tray(hwnd);
    if is_tooltip_visible() {
        render_tooltip();
    }
    spawn_poll(hwnd);
}

fn set_poll_interval(hwnd: HWND, secs: u64) {
    {
        let mut state = lock_state();
        let Some(state) = state.as_mut() else {
            return;
        };
        state.config.poll_interval_secs = secs;
        state.poll_interval_ms = (secs * 1000) as u32;
        unsafe {
            let _ = SetTimer(hwnd, TIMER_POLL, state.poll_interval_ms, None);
        }
    }
    save_config();
    spawn_poll(hwnd);
}

fn toggle_provider(hwnd: HWND, provider: ProviderId) {
    let (currently, active) = {
        let state = lock_state();
        let Some(state) = state.as_ref() else {
            return;
        };
        (
            providers::is_enabled(&state.config, provider),
            ProviderId::ALL
                .iter()
                .filter(|candidate| providers::is_enabled(&state.config, **candidate))
                .count(),
        )
    };
    if currently && active <= 1 {
        return;
    }
    let mut openrouter_enabled = None;
    if let Some(state) = lock_state().as_mut() {
        let enabled = !currently;
        match provider {
            ProviderId::ChatGpt => state.config.providers.chatgpt.enabled = enabled,
            ProviderId::Zai => state.config.providers.zai.enabled = enabled,
            ProviderId::DeepSeek => state.config.providers.deepseek.enabled = enabled,
            ProviderId::Claude => state.config.providers.claude.enabled = enabled,
            ProviderId::Antigravity => state.config.providers.antigravity.enabled = enabled,
            ProviderId::Copilot => state.config.providers.copilot.enabled = enabled,
            ProviderId::OpenRouter => {
                state.config.providers.openrouter.enabled = enabled;
                openrouter_enabled = Some(enabled && !state.config.providers.openrouter.use_api_key);
            }
        }
    }
    save_config();
    if let Some(enabled) = openrouter_enabled {
        if enabled {
            crate::openrouter_webview::start();
        } else {
            crate::openrouter_webview::stop();
        }
    }
    spawn_poll(hwnd);
}

fn set_openrouter_mode(hwnd: HWND, use_api_key: bool) {
    if let Some(state) = lock_state().as_mut() {
        state.config.providers.openrouter.enabled = true;
        state.config.providers.openrouter.use_api_key = use_api_key;
    }
    save_config();
    if use_api_key {
        crate::openrouter_webview::stop();
    } else {
        crate::openrouter_webview::start();
    }
    spawn_poll(hwnd);
}

fn connect_openrouter_key(hwnd: HWND) {
    match crate::openrouter_key_dialog::show(hwnd) {
        Ok(Some(key)) => {
            match crate::credentials::write_generic(providers::openrouter::KEY_TARGET, &key) {
                Ok(()) => set_openrouter_mode(hwnd, true),
                Err(error) => { show_message(hwnd, "OpenRouter", &error, MB_OK | MB_ICONERROR); }
            }
        }
        Ok(None) => {},
        Err(error) => { show_message(hwnd, "OpenRouter", &error.to_string(), MB_OK | MB_ICONERROR); }
    }
}

fn set_monitor(
    hwnd: HWND,
    id: &str,
    monitors: &[Monitor],
    taskbars: &[native_interop::TaskbarWindow],
) {
    if let Some(state) = lock_state().as_mut() {
        state.config.position.monitor_id = id.to_string();
    }
    reset_position(hwnd, monitors, taskbars);
}

fn reset_position(hwnd: HWND, monitors: &[Monitor], taskbars: &[native_interop::TaskbarWindow]) {
    hide_tooltip();
    let (monitor, taskbar_mode) = {
        let mut state = lock_state();
        let Some(state) = state.as_mut() else {
            return;
        };
        state.dragging = false;
        state.widget_visible = true;
        state.tray_offset = 0;
        state.config.position.offset = 0;
        let monitor = monitors::selected(monitors, &state.config.position);
        state.config.position.monitor_id = monitor
            .map(|monitor| monitor.id.clone())
            .unwrap_or_default();
        state.config.position.taskbar_index = monitor
            .and_then(|selected| {
                monitors
                    .iter()
                    .position(|monitor| monitor.id == selected.id)
            })
            .unwrap_or(0);
        (monitor.cloned(), state.config.display.dock == "taskbar")
    };
    unsafe {
        if GetCapture() == hwnd {
            let _ = ReleaseCapture();
        }
    }
    attach_to_monitor(hwnd, monitor.as_ref(), taskbars, taskbar_mode);
    position_window();
    let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
    render_widget();
    save_config();
}

fn check_updates(hwnd: HWND) {
    let started = {
        let mut state = lock_state();
        let Some(state) = state.as_mut() else {
            return;
        };
        if state.update_checking || state.update_installing {
            false
        } else {
            state.update_checking = true;
            true
        }
    };
    if !started {
        return;
    }

    let send = SendHwnd::from_hwnd(hwnd);
    std::thread::spawn(move || {
        let result = updater::check();
        if let Some(state) = lock_state().as_mut() {
            state.update_checking = false;
            state.update_check_result = Some(result);
        }
        unsafe {
            let _ = PostMessageW(
                send.to_hwnd(),
                WM_APP_UPDATE_CHECKED,
                WPARAM(0),
                LPARAM(0),
            );
        }
    });
}

fn handle_update_check_result(hwnd: HWND) {
    let result = lock_state()
        .as_mut()
        .and_then(|state| state.update_check_result.take());
    let Some(result) = result else {
        return;
    };

    let ui = i18n::s();
    match result {
        Ok(Some(release)) => {
            let version = release
                .name
                .clone()
                .unwrap_or_else(|| release.tag_name.clone());
            let text = format!(
                "{}: {version}\n{} {}.\n\n{}",
                ui.update_available,
                ui.version,
                env!("CARGO_PKG_VERSION"),
                ui.update_confirm
            );
            let result = show_message(hwnd, ui.update_title, &text, MB_YESNO | MB_ICONINFORMATION);
            if result == IDYES {
                install_update(hwnd, release);
            }
        }
        Ok(None) => {
            show_message(
                hwnd,
                ui.update_title,
                ui.last_version,
                MB_OK | MB_ICONINFORMATION,
            );
        }
        Err(error) => {
            show_message(
                hwnd,
                ui.update_title,
                &format!("{}: {error}", ui.update_failed),
                MB_OK | MB_ICONWARNING,
            );
        }
    }
}

fn install_update(hwnd: HWND, release: updater::Release) {
    if let Some(state) = lock_state().as_mut() {
        if state.update_installing {
            return;
        }
        state.update_installing = true;
    } else {
        return;
    }

    let send = SendHwnd::from_hwnd(hwnd);
    std::thread::spawn(move || {
        let result = updater::install(&release);
        if let Some(state) = lock_state().as_mut() {
            state.update_installing = false;
            state.update_install_result = Some((release, result));
        }
        unsafe {
            let _ = PostMessageW(
                send.to_hwnd(),
                WM_APP_UPDATE_INSTALLED,
                WPARAM(0),
                LPARAM(0),
            );
        }
    });
}

fn handle_update_install_result(hwnd: HWND) {
    let result = lock_state()
        .as_mut()
        .and_then(|state| state.update_install_result.take());
    let Some((release, result)) = result else {
        return;
    };

    match result {
        Ok(()) => {
            show_message(
                hwnd,
                i18n::s().update_title,
                i18n::s().update_downloaded,
                MB_OK | MB_ICONINFORMATION,
            );
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        Err(error) => {
            show_message(
                hwnd,
                i18n::s().update_title,
                &error,
                MB_OK | MB_ICONWARNING,
            );
            updater::open_release(&release);
        }
    }
}

fn show_message(hwnd: HWND, title: &str, text: &str, flags: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    let title = native_interop::wide_str(title);
    let text = native_interop::wide_str(text);
    unsafe {
        MessageBoxW(
            hwnd,
            PCWSTR::from_raw(text.as_ptr()),
            PCWSTR::from_raw(title.as_ptr()),
            flags,
        )
    }
}

unsafe extern "system" fn tip_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut paint);
            let _ = EndPaint(hwnd, &paint);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;
    use windows::core::w;

    #[test]
    fn drag_and_taskbar_recovery_complete_without_relocking_state() {
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || unsafe {
            let instance = GetModuleHandleW(PCWSTR::null()).unwrap();
            let classes: [(PCWSTR, WNDPROC); 2] = [
                (w!("Shell_SecondaryTrayWnd"), Some(tip_wnd_proc)),
                (w!("AgentLimitMonitor.DragTest"), Some(wnd_proc)),
            ];
            for (name, procedure) in classes {
                assert_ne!(
                    RegisterClassW(&WNDCLASSW {
                        lpfnWndProc: procedure,
                        hInstance: instance.into(),
                        lpszClassName: name,
                        ..Default::default()
                    }),
                    0
                );
            }
            let create = |class| {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    class,
                    PCWSTR::null(),
                    WS_POPUP,
                    0,
                    0,
                    1800,
                    48,
                    HWND::default(),
                    HMENU::default(),
                    instance,
                    None,
                )
                .unwrap()
            };
            let taskbar = create(w!("Shell_SecondaryTrayWnd"));
            let hwnd = create(w!("AgentLimitMonitor.DragTest"));
            let config_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!("alm-drag-test-{}.json", std::process::id()));
            *lock_state() = Some(AppState {
                hwnd: SendHwnd::from_hwnd(hwnd),
                tip_hwnd: SendHwnd::from_hwnd(HWND::default()),
                taskbar_hwnd: Some(taskbar),
                monitor: None,
                is_dark: true,
                config: Config::default(),
                config_path: config_path.clone(),
                readings: Vec::new(),
                poll_interval_ms: 120_000,
                polling: false,
                poll_again: false,
                tray_offset: 0,
                widget_width: 140,
                widget_height: 42,
                dragging: false,
                drag_start_mouse_x: 0,
                drag_start_offset: 0,
                widget_visible: false,
                tooltip_visible: false,
                hover_armed: false,
                hover_tracking: false,
                update_checking: false,
                update_installing: false,
                update_check_result: None,
                update_install_result: None,
            });
            {
                let mut state = lock_state();
                let state = state.as_mut().unwrap();
                state.config.providers.openrouter.enabled = true;
                state.config.providers.openrouter.use_api_key = true;
                state.polling = true;
            }
            handle_menu_command(hwnd, IDM_REFRESH);
            {
                let mut state = lock_state();
                let state = state.as_mut().unwrap();
                assert!(state.config.providers.openrouter.enabled);
                assert!(state.config.providers.openrouter.use_api_key);
                assert!(state.poll_again);
                state.polling = false;
                state.poll_again = false;
            }
            SendMessageW(hwnd, WM_LBUTTONDOWN, WPARAM(1), LPARAM(0));
            assert_eq!(GetCapture(), hwnd);
            SendMessageW(hwnd, WM_LBUTTONUP, WPARAM(0), LPARAM(0));
            assert!(
                !config_path.exists(),
                "a stationary click must not write config"
            );
            assert_ne!(GetCapture(), hwnd);
            for _ in 0..2 {
                SendMessageW(hwnd, WM_LBUTTONDOWN, WPARAM(1), LPARAM(0));
                assert!(lock_state().as_ref().unwrap().dragging);
                {
                    let mut state = lock_state();
                    let state = state.as_mut().unwrap();
                    state.drag_start_mouse_x += 80;
                }
                SendMessageW(hwnd, WM_MOUSEMOVE, WPARAM(1), LPARAM(0));
                let offset = lock_state().as_ref().unwrap().tray_offset;
                assert!(offset >= 80);
                let release = if config_path.is_file() {
                    use std::os::windows::fs::OpenOptionsExt;
                    let reader = std::fs::OpenOptions::new()
                        .read(true)
                        .share_mode(3)
                        .open(&config_path)
                        .unwrap();
                    Some(std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(120));
                        drop(reader);
                    }))
                } else {
                    None
                };
                SendMessageW(hwnd, WM_LBUTTONUP, WPARAM(0), LPARAM(0));
                if let Some(release) = release {
                    release.join().unwrap();
                }
                assert!(!lock_state().as_ref().unwrap().dragging);
                assert_ne!(GetCapture(), hwnd);
                let saved: Config =
                    serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
                assert_eq!(saved.position.offset, offset);
            }
            SendMessageW(hwnd, WM_LBUTTONDOWN, WPARAM(1), LPARAM(0));
            SendMessageW(hwnd, WM_CANCELMODE, WPARAM(0), LPARAM(0));
            assert!(!lock_state().as_ref().unwrap().dragging);
            let _ = ReleaseCapture();

            let second_taskbar = create(w!("Shell_SecondaryTrayWnd"));
            MoveWindow(second_taskbar, 100, 400, 1800, 48, true).unwrap();
            let taskbars = [taskbar, second_taskbar].map(|hwnd| native_interop::TaskbarWindow {
                hwnd,
                rect: native_interop::get_window_rect_safe(hwnd).unwrap(),
            });
            let discovered = native_interop::find_taskbars();
            for expected in taskbars {
                assert!(discovered.iter().any(|found| {
                    found.hwnd == expected.hwnd && found.rect == expected.rect
                }));
            }
            let monitors = [
                Monitor {
                    id: "screen-1".into(),
                    number: 1,
                    primary: true,
                    rect: RECT {
                        left: 0,
                        top: 0,
                        right: 1800,
                        bottom: 400,
                    },
                    work: RECT {
                        left: 0,
                        top: 48,
                        right: 1800,
                        bottom: 400,
                    },
                },
                Monitor {
                    id: "screen-2".into(),
                    number: 2,
                    primary: false,
                    rect: RECT {
                        left: 100,
                        top: 400,
                        right: 1900,
                        bottom: 800,
                    },
                    work: RECT {
                        left: 100,
                        top: 448,
                        right: 1900,
                        bottom: 800,
                    },
                },
            ];
            assert!(
                create_monitor_menu(&monitors[..1], &config::PositionConfig::default()).is_none()
            );
            let menu = create_monitor_menu(&monitors, &config::PositionConfig::default()).unwrap();
            assert_eq!(GetMenuItemCount(menu), 2);
            assert_ne!(
                GetMenuState(menu, IDM_MONITOR_FIRST as u32, MF_BYCOMMAND) & MF_CHECKED.0,
                0
            );
            DestroyMenu(menu).unwrap();

            reset_position(hwnd, &monitors, &taskbars);
            assert_eq!(
                lock_state()
                    .as_ref()
                    .unwrap()
                    .monitor
                    .as_ref()
                    .unwrap()
                    .number,
                1
            );
            assert_eq!(lock_state().as_ref().unwrap().taskbar_hwnd, Some(taskbar));
            set_monitor(hwnd, "screen-2", &monitors, &taskbars);
            assert!(GetParent(hwnd).is_err());
            assert_eq!(
                lock_state().as_ref().unwrap().taskbar_hwnd,
                Some(second_taskbar)
            );
            let saved: Config =
                serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
            assert_eq!(saved.position.monitor_id, "screen-2");
            assert_eq!(saved.position.taskbar_index, 1);
            let width = lock_state().as_ref().unwrap().widget_width;
            assert_eq!(
                native_interop::get_window_rect_safe(hwnd).unwrap().left,
                1900 - width
            );

            // Reordering enumeration must not change the selected physical screen.
            recover_taskbar_attachment(
                hwnd,
                &[monitors[1].clone(), monitors[0].clone()],
                &[taskbars[1], taskbars[0]],
            );
            assert_eq!(
                lock_state().as_ref().unwrap().taskbar_hwnd,
                Some(second_taskbar)
            );

            // Temporary disconnection keeps the preference and falls back to Monitor 1.
            recover_taskbar_attachment(hwnd, &monitors[..1], &taskbars[..1]);
            assert_eq!(lock_state().as_ref().unwrap().taskbar_hwnd, Some(taskbar));
            assert_eq!(
                lock_state().as_ref().unwrap().config.position.monitor_id,
                "screen-2"
            );
            recover_taskbar_attachment(hwnd, &monitors, &taskbars);
            assert_eq!(
                lock_state().as_ref().unwrap().taskbar_hwnd,
                Some(second_taskbar)
            );

            // A selected screen without a taskbar still gets a visible widget.
            recover_taskbar_attachment(hwnd, &monitors, &[]);
            position_window();
            assert!(lock_state().as_ref().unwrap().taskbar_hwnd.is_none());
            assert!(GetParent(hwnd).is_err());
            let rect = native_interop::get_window_rect_safe(hwnd).unwrap();
            assert!(rect.left >= monitors[1].work.left && rect.right <= monitors[1].work.right);
            assert!(rect.top >= monitors[1].work.top && rect.bottom <= monitors[1].work.bottom);
            recover_taskbar_attachment(hwnd, &monitors, &taskbars);

            // Reset during disconnection commits the available screen, clears drag
            // capture and offset, and does not jump back when the old screen returns.
            SendMessageW(hwnd, WM_LBUTTONDOWN, WPARAM(1), LPARAM(0));
            reset_position(hwnd, &monitors[..1], &taskbars[..1]);
            assert_ne!(GetCapture(), hwnd);
            assert!(!lock_state().as_ref().unwrap().dragging);
            assert!(lock_state().as_ref().unwrap().widget_visible);
            assert_eq!(lock_state().as_ref().unwrap().tray_offset, 0);
            let saved: Config =
                serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
            assert_eq!(saved.position.monitor_id, "screen-1");
            assert_eq!(saved.position.taskbar_index, 0);
            assert_eq!(saved.position.offset, 0);
            recover_taskbar_attachment(hwnd, &monitors, &taskbars);
            assert_eq!(lock_state().as_ref().unwrap().taskbar_hwnd, Some(taskbar));

            let _ = ShowWindow(hwnd, SW_HIDE);
            recover_taskbar_attachment(hwnd, &monitors, &taskbars);
            position_window();
            assert!(!IsWindowVisible(hwnd).as_bool());

            // Losing Explorer's taskbar must not destroy our window.
            set_monitor(hwnd, "screen-2", &monitors, &taskbars);
            DestroyWindow(second_taskbar).unwrap();
            assert!(IsWindow(hwnd).as_bool());
            recover_taskbar_attachment(hwnd, &monitors[..1], &taskbars[..1]);
            assert_eq!(lock_state().as_ref().unwrap().taskbar_hwnd, Some(taskbar));

            lock_state().as_mut().unwrap().config.display.dock = "floating".to_string();
            reset_position(hwnd, &monitors[..1], &taskbars[..1]);
            assert!(lock_state().as_ref().unwrap().taskbar_hwnd.is_none());
            assert!(GetParent(hwnd).is_err());
            assert_eq!(
                lock_state().as_ref().unwrap().config.display.dock,
                "floating"
            );
            *lock_state() = None;
            let _ = DestroyWindow(hwnd);
            let _ = DestroyWindow(taskbar);
            let _ = std::fs::remove_file(config_path);
            sender.send(()).unwrap();
        });
        receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("drag handler blocked the UI thread (possible state mutex deadlock)");
    }
}
