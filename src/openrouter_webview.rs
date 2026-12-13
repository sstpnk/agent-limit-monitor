use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Deserialize;
use webview2::Environment;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::UpdateWindow;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    PostMessageW, PostQuitMessage, RegisterClassW, ShowWindow, TranslateMessage, CS_HREDRAW,
    CS_VREDRAW, CW_USEDEFAULT, HMENU, MSG, SW_HIDE, SW_SHOW, WINDOW_EX_STYLE, WM_CLOSE, WM_DESTROY,
    WNDCLASSW, WS_CAPTION, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
};

const CREDITS_URL: &str = "https://openrouter.ai/settings/credits";
const CLASS_NAME: PCWSTR = w!("AgentLimitMonitor.OpenRouterBrowser");
const WINDOW_TITLE: PCWSTR = w!("Agent Limit Monitor — OpenRouter sign in");
static STARTED: AtomicBool = AtomicBool::new(false);
static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);
static BROWSER_WINDOW: AtomicIsize = AtomicIsize::new(0);
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);

#[derive(Deserialize)]
struct BrowserMessage {
    url: String,
    text: String,
    #[serde(default)]
    needs_attention: bool,
}

pub fn start() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    STOP_REQUESTED.store(false, Ordering::Release);
    *LAST_ERROR.lock().unwrap_or_else(|error| error.into_inner()) = None;
    std::thread::spawn(run);
}

pub fn last_error() -> Option<String> {
    LAST_ERROR
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

fn report_error(error: impl std::fmt::Display) {
    let message = format!("OpenRouter WebView2: {error}");
    {
        let mut current = LAST_ERROR.lock().unwrap_or_else(|error| error.into_inner());
        if current.as_ref() == Some(&message) {
            return;
        }
        *current = Some(message.clone());
    }
    crate::diagnose::log(&message);
    crate::window::openrouter_updated();
}

pub fn stop() {
    STOP_REQUESTED.store(true, Ordering::Release);
    let hwnd = BROWSER_WINDOW.load(Ordering::Acquire);
    if hwnd != 0 {
        unsafe {
            let _ = PostMessageW(HWND(hwnd as *mut _), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

fn run() {
    unsafe {
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
            report_error("unable to initialize the COM apartment");
            STARTED.store(false, Ordering::Release);
            return;
        }
    }

    let result = create_window_and_webview();
    if let Err(error) = result {
        report_error(error);
    }
    unsafe { CoUninitialize() };
    STARTED.store(false, Ordering::Release);
}

fn create_window_and_webview() -> Result<(), String> {
    let profile = crate::providers::openrouter::snapshot_path()
        .parent()
        .map(|parent| parent.join("openrouter-webview"))
        .ok_or_else(|| "OpenRouter profile path is unavailable".to_string())?;
    std::fs::create_dir_all(&profile).map_err(|error| error.to_string())?;
    let hinstance =
        unsafe { GetModuleHandleW(PCWSTR::null()) }.map_err(|error| error.to_string())?;
    let class = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(browser_wnd_proc),
        hInstance: HINSTANCE(hinstance.0),
        lpszClassName: CLASS_NAME,
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&class);
    }
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            CLASS_NAME,
            WINDOW_TITLE,
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            900,
            680,
            HWND::default(),
            HMENU::default(),
            hinstance,
            None,
        )
    }
    .map_err(|error| error.to_string())?;
    BROWSER_WINDOW.store(hwnd.0 as isize, Ordering::Release);
    if STOP_REQUESTED.load(Ordering::Acquire) {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        BROWSER_WINDOW.store(0, Ordering::Release);
        return Ok(());
    }

    if !crate::providers::openrouter::snapshot_path().is_file() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
    }

    let controller: Rc<RefCell<Option<webview2::Controller>>> = Rc::new(RefCell::new(None));
    let controller_slot = controller.clone();
    let environment_result = Environment::builder()
        .with_user_data_folder(&profile)
        .with_language("en-US")
        .build(move |environment| {
            let environment = match environment {
                Ok(environment) => environment,
                Err(error) => return browser_failed(hwnd, error),
            };
            crate::diagnose::log("OpenRouter: browser environment ready");
            environment.create_controller(hwnd.0 as _, move |controller_result| {
                let controller_value = match controller_result {
                    Ok(controller) => controller,
                    Err(error) => return browser_failed(hwnd, error),
                };
                crate::diagnose::log("OpenRouter: browser controller ready");
                let mut bounds = RECT::default();
                let _ = unsafe { GetClientRect(hwnd, &mut bounds) };
                let mut controller_bounds = controller_value.get_bounds()?;
                controller_bounds.left = bounds.left;
                controller_bounds.top = bounds.top;
                controller_bounds.right = bounds.right;
                controller_bounds.bottom = bounds.bottom;
                controller_value.put_bounds(controller_bounds)?;
                controller_value.put_is_visible(true)?;
                let webview = controller_value.get_webview()?;
                let last_balance = Cell::new(None);
                let last_saved = Cell::new(Instant::now());

                webview.add_web_message_received(move |webview, args| {
                    let source = args.get_source()?;
                    if !is_openrouter_url(&source) || webview.get_source()? != source {
                        return Ok(());
                    }
                    let Ok(message) = args.try_get_web_message_as_string() else {
                        return Ok(());
                    };
                    let Ok(message) = serde_json::from_str::<BrowserMessage>(&message) else {
                        return Ok(());
                    };
                    if message.url != source {
                        return Ok(());
                    }
                    if is_credits_url(&source) {
                        if message.text.contains("Sorry, you have been blocked") {
                            report_error(crate::i18n::s().openrouter_blocked);
                            return Ok(());
                        }
                        if let Some(balance_cents) = extract_balance_cents(&message.text) {
                            if last_balance.get() == Some(balance_cents)
                                && last_saved.get().elapsed() < Duration::from_secs(60)
                            {
                                return Ok(());
                            }
                            if let Err(error) =
                                crate::providers::openrouter::save_snapshot(balance_cents)
                            {
                                crate::diagnose::log(format!(
                                    "OpenRouter cache write failed: {error}"
                                ));
                            } else {
                                *LAST_ERROR.lock().unwrap_or_else(|error| error.into_inner()) =
                                    None;
                                last_saved.set(Instant::now());
                                unsafe {
                                    let _ = ShowWindow(hwnd, SW_HIDE);
                                }
                                if last_balance.replace(Some(balance_cents)) != Some(balance_cents)
                                {
                                    crate::window::openrouter_updated();
                                }
                            }
                            return Ok(());
                        }
                    }
                    if message.needs_attention {
                        unsafe {
                            let _ = ShowWindow(hwnd, SW_SHOW);
                        }
                    }
                    Ok(())
                })?;

                webview.add_navigation_completed(move |webview, args| {
                    crate::diagnose::log(format!(
                        "OpenRouter: navigation completed success={} status={:?}",
                        args.get_is_success()?,
                        args.get_web_error_status()?
                    ));
                    if webview.get_document_title()?.contains("Cloudflare") {
                        report_error(crate::i18n::s().openrouter_blocked);
                    } else if !args.get_is_success()? {
                        report_error(crate::i18n::s().request_failed);
                    }
                    if let Ok(url) = webview.get_source() {
                        if url.contains("/sign-in") || url.contains("/sign-up") {
                            unsafe {
                                let _ = ShowWindow(hwnd, SW_SHOW);
                                let _ = UpdateWindow(hwnd);
                            }
                        }
                    }
                    Ok(())
                })?;

                let navigation = controller_value.get_webview()?;
                webview.add_script_to_execute_on_document_created(CREDIT_WATCHER, move |_| {
                    crate::diagnose::log("OpenRouter: balance watcher ready");
                    navigation.navigate(CREDITS_URL)
                })?;
                *controller_slot.borrow_mut() = Some(controller_value);
                Ok(())
            })
        });
    if let Err(error) = environment_result {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        BROWSER_WINDOW.store(0, Ordering::Release);
        return Err(error.to_string());
    }

    let mut message = MSG::default();
    while unsafe { GetMessageW(&mut message, HWND::default(), 0, 0) }.0 > 0 {
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    BROWSER_WINDOW.store(0, Ordering::Release);
    if let Some(controller) = controller.borrow_mut().take() {
        let _ = controller.close();
    }
    Ok(())
}

const CREDIT_WATCHER: &str = r#"
(() => {
  if (window !== window.top || location.origin !== 'https://openrouter.ai') return;
  const started = Date.now();
  const publish = () => {
    try {
      chrome.webview.postMessage(JSON.stringify({
        url: location.href,
        text: location.pathname === '/settings/credits' ? document.body?.innerText || '' : '',
        needs_attention: Date.now() - started > 15000
      }));
    } catch (_) {}
  };
  setInterval(publish, 2000);
  setInterval(() => {
    if (location.pathname === '/settings/credits'
        && !document.body?.innerText.includes('Sorry, you have been blocked')) location.reload();
  }, 60000);
})();
"#;

fn is_openrouter_url(url: &str) -> bool {
    url.starts_with("https://openrouter.ai/")
}

fn is_credits_url(url: &str) -> bool {
    url.split(['?', '#']).next() == Some(CREDITS_URL)
}

fn browser_failed(hwnd: HWND, error: webview2::Error) -> webview2::Result<()> {
    report_error(error);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    Ok(())
}

fn extract_balance_cents(text: &str) -> Option<i64> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    for (index, line) in lines.iter().enumerate() {
        let label = line.to_ascii_lowercase();
        if !label.contains("balance") {
            continue;
        }
        for candidate in lines[index..(index + 3).min(lines.len())].iter() {
            if let Some(cents) = parse_usd_cents(candidate) {
                return Some(cents);
            }
        }
    }
    None
}

fn parse_usd_cents(text: &str) -> Option<i64> {
    let (prefix, amount) = text.split_once('$')?;
    let amount = amount.trim_start();
    let negative = prefix.trim_end().ends_with(['-', '−']) || amount.starts_with(['-', '−']);
    let amount = amount.trim_start_matches(['-', '−']).trim_start();
    let amount: String = amount
        .chars()
        .take_while(|character| {
            character.is_ascii_digit() || *character == '.' || *character == ','
        })
        .filter(|character| *character != ',')
        .collect();
    let (whole, fraction) = amount.split_once('.').unwrap_or((&amount, ""));
    let whole: i64 = whole.parse().ok()?;
    let mut fraction = fraction.chars().take(2).collect::<String>();
    while fraction.len() < 2 {
        fraction.push('0');
    }
    let fraction: i64 = fraction.parse().ok()?;
    let cents = whole.checked_mul(100)?.checked_add(fraction)?;
    Some(if negative { -cents } else { cents })
}

unsafe extern "system" fn browser_wnd_proc(
    hwnd: HWND,
    message: u32,
    _wparam: WPARAM,
    _lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, message, _wparam, _lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::{extract_balance_cents, is_credits_url, parse_usd_cents};

    #[test]
    fn extracts_balance_from_the_credits_page_text() {
        assert_eq!(
            extract_balance_cents("Credits\nCurrent balance\n$12.34\nAdd credits"),
            Some(1_234)
        );
    }

    #[test]
    fn ignores_unrelated_currency_values() {
        assert_eq!(extract_balance_cents("Credits\nMinimum top-up $5.00"), None);
        assert_eq!(
            extract_balance_cents("Top up $5.00\nCurrent balance\n$0.00\nAdd credits"),
            Some(0)
        );
    }

    #[test]
    fn parses_negative_and_fractional_credit_balances() {
        assert_eq!(parse_usd_cents("-$1.23"), Some(-123));
        assert_eq!(parse_usd_cents("$-0.09"), Some(-9));
        assert_eq!(parse_usd_cents("$1,234.5678"), Some(123_456));
        assert_eq!(parse_usd_cents("$ 0.1"), Some(10));
        assert_eq!(parse_usd_cents("$"), None);
    }

    #[test]
    fn accepts_only_the_credits_page_for_balance_messages() {
        assert!(is_credits_url("https://openrouter.ai/settings/credits?x=1"));
        assert!(!is_credits_url(
            "https://openrouter.ai/settings/credits-other"
        ));
        assert!(!is_credits_url(
            "https://openrouter.ai.example/settings/credits"
        ));
    }
}
