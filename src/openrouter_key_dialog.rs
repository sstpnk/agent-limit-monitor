use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_FOCUS, ODS_SELECTED};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::{i18n, native_interop::wide_str, theme};

const EM_SETLIMITTEXT: u32 = 0x00C5;
const EM_SETMARGINS: u32 = 0x00D3;
const ID_LINK: usize = 101;

struct DialogState {
    edit: HWND,
    link: HWND,
    result: Option<String>,
    colors: theme::Palette,
    background: HBRUSH,
    input: HBRUSH,
    body_font: HFONT,
    title_font: HFONT,
}

pub fn show(owner: HWND) -> windows::core::Result<Option<String>> {
    unsafe { show_dialog(owner) }
}

unsafe fn show_dialog(owner: HWND) -> windows::core::Result<Option<String>> {
    let instance = GetModuleHandleW(PCWSTR::null())?;
    let class = w!("AgentLimitMonitor.OpenRouterKey");
    let _ = RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(dialog_proc),
        hInstance: instance.into(),
        lpszClassName: class,
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        ..Default::default()
    });
    let dark = theme::is_dark_mode();
    let colors = theme::palette(dark);
    let dpi = if owner.is_invalid() {
        GetDpiForSystem()
    } else {
        GetDpiForWindow(owner)
    }
    .max(96);
    let scale = |value: i32| (value as f64 * dpi as f64 / 96.0).round() as i32;
    let mut state = DialogState {
        edit: HWND::default(),
        link: HWND::default(),
        result: None,
        colors,
        background: CreateSolidBrush(COLORREF(colors.background.to_colorref())),
        input: CreateSolidBrush(COLORREF(colors.input.to_colorref())),
        body_font: theme::ui_font(dpi, -13, FW_NORMAL.0 as i32),
        title_font: theme::ui_font(dpi, -20, FW_SEMIBOLD.0 as i32),
    };
    let mut bounds = RECT {
        left: 0,
        top: 0,
        right: scale(560),
        bottom: scale(292),
    };
    let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
    let _ = AdjustWindowRectEx(&mut bounds, style, false, WS_EX_DLGMODALFRAME);
    let hwnd_result = CreateWindowExW(
        WS_EX_DLGMODALFRAME,
        class,
        w!("OpenRouter"),
        style,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        bounds.right - bounds.left,
        bounds.bottom - bounds.top,
        owner,
        HMENU::default(),
        instance,
        Some(&mut state as *mut _ as *const _),
    );
    let result = (|| -> windows::core::Result<Option<String>> {
        let hwnd = hwnd_result?;
        let dark = BOOL::from(dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const _,
            std::mem::size_of::<BOOL>() as u32,
        );
        let make_control = |class, text: &str, id: usize, style, x, y, width, height| {
            let text = wide_str(text);
            let control = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                PCWSTR(text.as_ptr()),
                WS_CHILD | WS_VISIBLE | style,
                scale(x),
                scale(y),
                scale(width),
                scale(height),
                hwnd,
                HMENU(id as *mut _),
                instance,
                None,
            )?;
            SendMessageW(
                control,
                WM_SETFONT,
                WPARAM(state.body_font.0 as usize),
                LPARAM(0),
            );
            Ok::<HWND, windows::core::Error>(control)
        };
        let controls = (|| -> windows::core::Result<()> {
            let title = make_control(
                w!("STATIC"),
                "OpenRouter",
                10,
                WINDOW_STYLE(0),
                24,
                20,
                512,
                28,
            )?;
            SendMessageW(
                title,
                WM_SETFONT,
                WPARAM(state.title_font.0 as usize),
                LPARAM(0),
            );
            make_control(
                w!("STATIC"),
                i18n::s().openrouter_key_help,
                11,
                WINDOW_STYLE(0),
                24,
                60,
                512,
                48,
            )?;
            state.link = make_control(
                w!("BUTTON"),
                "openrouter.ai/settings/keys ↗",
                ID_LINK,
                WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                24,
                110,
                340,
                24,
            )?;
            make_control(
                w!("STATIC"),
                "Management key",
                12,
                WINDOW_STYLE(0),
                24,
                150,
                512,
                20,
            )?;
            state.edit = make_control(
                w!("EDIT"),
                "",
                100,
                WS_TABSTOP | WS_BORDER | WINDOW_STYLE((ES_PASSWORD | ES_AUTOHSCROLL) as u32),
                24,
                174,
                512,
                32,
            )?;
            SendMessageW(state.edit, EM_SETLIMITTEXT, WPARAM(512), LPARAM(0));
            SendMessageW(
                state.edit,
                EM_SETMARGINS,
                WPARAM(3),
                LPARAM((scale(8) | (scale(8) << 16)) as isize),
            );
            make_control(
                w!("BUTTON"),
                i18n::s().cancel,
                2,
                WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                304,
                238,
                108,
                32,
            )?;
            make_control(
                w!("BUTTON"),
                i18n::s().save,
                1,
                WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                428,
                238,
                108,
                32,
            )?;
            Ok(())
        })();
        if let Err(error) = controls {
            let _ = DestroyWindow(hwnd);
            return Err(error);
        }
        let _ = EnableWindow(owner, false);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(state.edit);
        let mut message = MSG::default();
        while IsWindow(hwnd).as_bool() {
            let result = GetMessageW(&mut message, HWND::default(), 0, 0).0;
            if result <= 0 {
                if result == 0 {
                    PostQuitMessage(message.wParam.0 as i32);
                }
                break;
            }
            if message.message == WM_KEYDOWN && message.wParam.0 == 13 {
                let command = match GetDlgCtrlID(message.hwnd) {
                    2 => 2,
                    101 => ID_LINK,
                    _ => 1,
                };
                SendMessageW(hwnd, WM_COMMAND, WPARAM(command), LPARAM(0));
            } else if !IsDialogMessageW(hwnd, &message).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        let _ = EnableWindow(owner, true);
        if IsWindow(hwnd).as_bool() {
            let _ = DestroyWindow(hwnd);
        }
        Ok(state.result.take())
    })();
    for font in [state.body_font, state.title_font] {
        let _ = DeleteObject(font);
    }
    for brush in [state.background, state.input] {
        let _ = DeleteObject(brush);
    }
    result
}

unsafe fn draw_button(state: &DialogState, item: &DRAWITEMSTRUCT) {
    let link = item.CtlID as usize == ID_LINK;
    let save = item.CtlID == 1;
    let mut rect = item.rcItem;
    let background = if link {
        state.colors.background
    } else if save {
        state.colors.accent
    } else {
        state.colors.button
    };
    let brush = CreateSolidBrush(COLORREF(background.to_colorref()));
    FillRect(item.hDC, &rect, brush);
    let _ = DeleteObject(brush);
    if !link && !save {
        let border = CreateSolidBrush(COLORREF(state.colors.border.to_colorref()));
        let _ = FrameRect(item.hDC, &rect, border);
        let _ = DeleteObject(border);
    }
    let text_color = if link {
        state.colors.accent
    } else if save {
        state.colors.input
    } else {
        state.colors.foreground
    };
    let _ = SetTextColor(item.hDC, COLORREF(text_color.to_colorref()));
    let _ = SetBkMode(item.hDC, TRANSPARENT);
    let old = SelectObject(item.hDC, state.body_font);
    if item.itemState.0 & ODS_SELECTED.0 != 0 {
        let _ = OffsetRect(&mut rect, 1, 1);
    }
    let mut text = vec![0u16; GetWindowTextLengthW(item.hwndItem) as usize + 1];
    let len = GetWindowTextW(item.hwndItem, &mut text) as usize;
    let _ = DrawTextW(
        item.hDC,
        &mut text[..len],
        &mut rect,
        DT_SINGLELINE | DT_VCENTER | if link { DT_LEFT } else { DT_CENTER },
    );
    SelectObject(item.hDC, old);
    if item.itemState.0 & ODS_FOCUS.0 != 0 {
        let _ = InflateRect(&mut rect, -3, -3);
        let _ = DrawFocusRect(item.hDC, &rect);
    }
}

unsafe extern "system" fn dialog_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let create = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
    }
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DialogState;
    if pointer.is_null() {
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    match message {
        WM_ERASEBKGND => {
            let mut rect = RECT::default();
            let _ = GetClientRect(hwnd, &mut rect);
            FillRect(HDC(wparam.0 as *mut _), &rect, (*pointer).background);
            return LRESULT(1);
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
            let state = &*pointer;
            let dc = HDC(wparam.0 as *mut _);
            let input = message == WM_CTLCOLOREDIT;
            let muted = GetDlgCtrlID(HWND(lparam.0 as *mut _)) == 11;
            let _ = SetTextColor(
                dc,
                COLORREF(
                    if muted {
                        state.colors.muted
                    } else {
                        state.colors.foreground
                    }
                    .to_colorref(),
                ),
            );
            let _ = SetBkColor(
                dc,
                COLORREF(
                    if input {
                        state.colors.input
                    } else {
                        state.colors.background
                    }
                    .to_colorref(),
                ),
            );
            return LRESULT(if input { state.input } else { state.background }.0 as isize);
        }
        WM_DRAWITEM => {
            draw_button(&*pointer, &*(lparam.0 as *const DRAWITEMSTRUCT));
            return LRESULT(1);
        }
        WM_SETCURSOR if HWND(wparam.0 as *mut _) == (*pointer).link => {
            if let Ok(cursor) = LoadCursorW(None, IDC_HAND) {
                SetCursor(cursor);
            }
            return LRESULT(1);
        }
        WM_COMMAND => match wparam.0 & 0xffff {
            ID_LINK => {
                ShellExecuteW(
                    hwnd,
                    w!("open"),
                    w!("https://openrouter.ai/settings/keys"),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                );
                return LRESULT(0);
            }
            1 => {
                let state = &mut *pointer;
                let mut text = vec![0u16; GetWindowTextLengthW(state.edit) as usize + 1];
                let len = GetWindowTextW(state.edit, &mut text) as usize;
                let key = String::from_utf16_lossy(&text[..len]).trim().to_string();
                text.fill(0);
                if key.starts_with("sk-or-") && !key.chars().any(char::is_whitespace) {
                    state.result = Some(key);
                    let _ = DestroyWindow(hwnd);
                } else {
                    let help = wide_str(i18n::s().openrouter_key_help);
                    MessageBoxW(
                        hwnd,
                        PCWSTR(help.as_ptr()),
                        w!("OpenRouter"),
                        MB_OK | MB_ICONWARNING,
                    );
                }
                return LRESULT(0);
            }
            2 => {
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            _ => {}
        },
        _ => {}
    }
    DefWindowProcW(hwnd, message, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "interactive visual check"]
    fn preview_key_dialog() {
        i18n::set(i18n::Lang::Ru);
        show(HWND::default()).unwrap();
    }
}
