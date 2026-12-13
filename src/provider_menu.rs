use std::cell::Cell;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy)]
struct ProviderItem {
    menu: HMENU,
    index: i32,
    command: u16,
    clicked: bool,
}

thread_local! {
    static ITEM: Cell<Option<ProviderItem>> = const { Cell::new(None) };
}

pub unsafe fn track(
    menu: HMENU,
    providers: HMENU,
    openrouter_index: i32,
    openrouter_command: u16,
    owner: HWND,
    point: POINT,
) -> u16 {
    ITEM.set(Some(ProviderItem {
        menu: providers,
        index: openrouter_index,
        command: openrouter_command,
        clicked: false,
    }));
    let hook = SetWindowsHookExW(WH_MSGFILTER, Some(filter), None, GetCurrentThreadId());
    let command = TrackPopupMenu(
        menu,
        TPM_RIGHTBUTTON | TPM_RETURNCMD,
        point.x,
        point.y,
        0,
        owner,
        None,
    )
    .0 as u16;
    if let Ok(hook) = hook {
        let _ = UnhookWindowsHookEx(hook);
    }
    let item = ITEM.take();
    item.filter(|item| item.clicked)
        .map(|item| item.command)
        .unwrap_or(command)
}

unsafe extern "system" fn filter(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == MSGF_MENU as i32 {
        let message = &*(lparam.0 as *const MSG);
        if message.message == WM_LBUTTONUP {
            if let Some(mut item) = ITEM.get() {
                if MenuItemFromPoint(HWND::default(), item.menu, message.pt) == item.index {
                    item.clicked = true;
                    ITEM.set(Some(item));
                    let _ = EndMenu();
                    return LRESULT(1);
                }
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::{w, PCWSTR};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;

    unsafe extern "system" fn preview_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        DefWindowProcW(hwnd, message, wparam, lparam)
    }

    #[test]
    #[ignore = "interactive menu check"]
    fn preview_provider_menu() {
        unsafe {
            let instance = GetModuleHandleW(PCWSTR::null()).unwrap();
            let class = w!("AgentLimitMonitor.MenuPreview");
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(preview_proc),
                hInstance: instance.into(),
                lpszClassName: class,
                ..Default::default()
            });
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                w!("Agent Limit Monitor — menu test"),
                WS_OVERLAPPEDWINDOW,
                300,
                240,
                460,
                300,
                HWND::default(),
                HMENU::default(),
                instance,
                None,
            )
            .unwrap();
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let menu = CreatePopupMenu().unwrap();
            let auth = CreatePopupMenu().unwrap();
            AppendMenuW(menu, MF_STRING, 60, w!("ChatGPT")).unwrap();
            AppendMenuW(auth, MF_STRING, 70, w!("Войти в OpenRouter")).unwrap();
            AppendMenuW(auth, MF_STRING, 71, w!("Подключить ключ…")).unwrap();
            AppendMenuW(
                menu,
                MF_POPUP | MF_CHECKED,
                auth.0 as usize,
                w!("OpenRouter"),
            )
            .unwrap();
            let command = track(menu, menu, 1, 66, hwnd, POINT { x: 340, y: 310 });
            println!("Provider menu selected command: {command}");
            let _ = DestroyMenu(menu);
            let _ = DestroyWindow(hwnd);
        }
    }
}
