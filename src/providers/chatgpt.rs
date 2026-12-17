use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde::Deserialize;
use std::os::windows::process::CommandExt;

use crate::config::Config;
use crate::format::{format_percent, format_reset_detail, unix_to_system_time};
use crate::http;
use crate::models::{DetailLine, PollError, ProviderId, Reading, State, Value, WindowInfo};

const USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";

#[derive(Deserialize)]
struct AuthFile {
    tokens: Option<Tokens>,
    #[serde(rename = "OPENAI_API_KEY")]
    openai_api_key: Option<String>,
}

#[derive(Deserialize)]
struct Tokens {
    access_token: Option<String>,
    account_id: Option<String>,
}

#[derive(Deserialize)]
struct WhamResponse {
    plan_type: Option<String>,
    rate_limit: Option<RateLimit>,
}

#[derive(Deserialize)]
struct RateLimit {
    limit_reached: Option<bool>,
    primary_window: Option<RateWindow>,
    secondary_window: Option<RateWindow>,
}

#[derive(Deserialize)]
struct RateWindow {
    used_percent: Option<f64>,
    limit_window_seconds: Option<i64>,
    reset_at: Option<i64>,
}

pub fn poll(config: &Config) -> Reading {
    let ui = crate::i18n::s();
    let Some(path) = auth_path(config) else {
        return error(ui.credentials_missing, State::Missing);
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(_) => return error(format!("ChatGPT: {}", ui.credentials_missing), State::Missing),
    };
    let auth: AuthFile = match serde_json::from_str(&text) {
        Ok(auth) => auth,
        Err(_) => return error(ui.parse_failed, State::Error),
    };

    let Some(tokens) = auth.tokens else {
        if auth
            .openai_api_key
            .as_deref()
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false)
        {
            return error(ui.not_supported, State::Missing);
        }
        return error(format!("{} — codex login", ui.login_required), State::Auth);
    };
    let Some(access_token) = tokens
        .access_token
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return error(format!("{} — codex login", ui.login_required), State::Auth);
    };

    let account_id = tokens
        .account_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);

    let mut headers = vec![
        ("Authorization", format!("Bearer {access_token}")),
        ("Accept", "application/json".to_string()),
        ("User-Agent", "node".to_string()),
    ];
    if let Some(account_id) = account_id.as_deref() {
        headers.push(("ChatGPT-Account-Id", account_id.to_string()));
    }
    let header_refs: Vec<(&str, &str)> = headers
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();

    let response: WhamResponse = match http::get_json(USAGE_URL, &header_refs) {
        Ok(response) => response,
        Err(PollError::Auth) => match node_usage(access_token, account_id.as_deref()) {
            Ok(response) => response,
            Err(()) => {
                return error(ui.request_failed, State::Error);
            }
        },
        Err(_) => return error(ui.request_failed, State::Error),
    };

    reading_from_response(response, &config.providers.chatgpt.window)
}

fn reading_from_response(response: WhamResponse, mode: &str) -> Reading {
    let ui = crate::i18n::s();
    let plan = response
        .plan_type
        .as_deref()
        .unwrap_or("unknown")
        .to_string();
    let plan_label = if plan.eq_ignore_ascii_case("free") {
        crate::i18n::s().free
    } else {
        plan.as_str()
    };
    let rate = match response.rate_limit {
        Some(rate) => rate,
        None => return error(ui.no_limits, State::Error),
    };
    let limit_reached = rate.limit_reached.unwrap_or(false);

    let mut windows = Vec::new();
    for window in [rate.primary_window, rate.secondary_window].into_iter().flatten() {
        let used = window.used_percent.unwrap_or(0.0).clamp(0.0, 100.0);
        let remaining = (100.0 - used).clamp(0.0, 100.0);
        let reset_at = unix_to_system_time(window.reset_at);
        windows.push(WindowInfo {
            label: window_label(window.limit_window_seconds),
            remaining,
            reset_at,
            limit_reached: remaining <= 0.0,
        });
    }

    if windows.is_empty() {
        return error(ui.no_limits, State::Error);
    }

    let selected = select_window(&windows, mode)
        .cloned()
        .unwrap_or_else(|| windows[0].clone());

    let mut detail = Vec::new();
    let ui = crate::i18n::s();
    for window in &windows {
        let reset = format_reset_detail(window.reset_at);
        let label = if window.label == ui.limit {
            ui.limit.to_string()
        } else {
            format!("{} {}", ui.limit_label, window.label)
        };
        detail.push(DetailLine {
            label,
            value: format_percent(window.remaining),
            reset,
        });
    }

    let state = if limit_reached || selected.limit_reached || selected.remaining <= 0.0 {
        State::Critical
    } else if selected.remaining <= 25.0 {
        State::Warning
    } else {
        State::Ok
    };

    Reading {
        provider: ProviderId::ChatGpt,
        value: Value::Percent(selected.remaining),
        reset_at: selected.reset_at,
        state,
        title: format!("ChatGPT (Codex) · {plan_label}"),
        windows,
        detail,
    }
}

fn select_window<'a>(windows: &'a [WindowInfo], mode: &str) -> Option<&'a WindowInfo> {
    if let Some(window) = windows
        .iter()
        .filter(|window| window.remaining <= 0.0)
        .max_by_key(|window| window.reset_at)
    {
        return Some(window);
    }
    match mode {
        "primary" => windows.first(),
        "secondary" => windows.get(1).or_else(|| windows.first()),
        "nearest_reset" => windows.iter().min_by_key(|window| window.reset_at),
        _ => windows.iter().min_by(|left, right| {
            left.remaining
                .total_cmp(&right.remaining)
                .then_with(|| left.reset_at.cmp(&right.reset_at))
        }),
    }
}

fn window_label(seconds: Option<i64>) -> String {
    let Some(seconds) = seconds.filter(|seconds| *seconds > 0) else {
        return crate::i18n::s().limit.to_string();
    };
    if seconds <= 6 * 3600 {
        format!("5{}", crate::i18n::s().unit_hour)
    } else if seconds <= 2 * 86400 {
        format!("1{}", crate::i18n::s().unit_day)
    } else if seconds <= 8 * 86400 {
        format!("7{}", crate::i18n::s().unit_day)
    } else if seconds <= 31 * 86400 {
        format!("30{}", crate::i18n::s().unit_day)
    } else {
        format!("{}{}", seconds / 86400, crate::i18n::s().unit_day)
    }
}

fn auth_path(config: &Config) -> Option<PathBuf> {
    let configured = config.providers.chatgpt.auth_path.trim();
    if !configured.is_empty() {
        return Some(expand_home(configured));
    }
    if let Ok(codex_home) = std::env::var("CODEX_HOME") {
        let codex_home = codex_home.trim();
        if !codex_home.is_empty() {
            return Some(PathBuf::from(codex_home).join("auth.json"));
        }
    }
    dirs::home_dir().map(|home| home.join(".codex").join("auth.json"))
}

fn expand_home(value: &str) -> PathBuf {
    if let Some(rest) = value.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(value)
}

fn error(message: impl Into<String>, state: State) -> Reading {
    let mut reading = Reading::error(ProviderId::ChatGpt, state, message);
    reading.title = "ChatGPT (Codex)".to_string();
    reading
}

const NODE_SCRIPT: &str = r#"
const https = require('https');
const token = process.env.ALM_TOK;
const account = process.env.ALM_ACC || '';
const req = https.get({
  hostname: 'chatgpt.com',
  path: '/backend-api/wham/usage',
  headers: {
    'Authorization': 'Bearer ' + token,
    'ChatGPT-Account-Id': account,
    'User-Agent': 'node',
    'Accept': 'application/json'
  }
}, (res) => {
  let data = '';
  res.on('data', (chunk) => data += chunk);
  res.on('end', () => {
    if (res.statusCode !== 200) { process.exit(2); }
    process.stdout.write(data);
  });
});
req.setTimeout(10000, () => { req.destroy(); process.exit(3); });
req.on('error', () => process.exit(4));
"#;

fn node_usage(access_token: &str, account_id: Option<&str>) -> Result<WhamResponse, ()> {
    let node = node_path();
    let mut command = Command::new(node);
    command
        .arg("-e")
        .arg(NODE_SCRIPT)
        .env("ALM_TOK", access_token)
        .env("ALM_ACC", account_id.unwrap_or(""))
        .creation_flags(0x0800_0000)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    let output = command.output().map_err(|_| ())?;
    if !output.status.success() {
        return Err(());
    }
    serde_json::from_slice(&output.stdout).map_err(|_| ())
}

fn node_path() -> PathBuf {
    let candidates = [
        r"C:\Program Files\nodejs\node.exe",
        r"C:\Program Files (x86)\nodejs\node.exe",
    ];
    for candidate in candidates {
        let path = PathBuf::from(candidate);
        if path.is_file() {
            return path;
        }
    }
    PathBuf::from("node")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    fn response(primary_used: f64, secondary_used: f64, limit_reached: bool) -> WhamResponse {
        serde_json::from_value(serde_json::json!({
            "plan_type": "plus",
            "rate_limit": {
                "limit_reached": limit_reached,
                "primary_window": {
                    "used_percent": primary_used,
                    "limit_window_seconds": 18000,
                    "reset_at": 2000001000
                },
                "secondary_window": {
                    "used_percent": secondary_used,
                    "limit_window_seconds": 604800,
                    "reset_at": 2000600000
                }
            }
        }))
        .unwrap()
    }

    #[test]
    fn exhausted_weekly_window_overrides_the_global_reached_flag() {
        let reading = reading_from_response(response(25.0, 100.0, true), "most_constrained");
        assert_eq!(reading.value, Value::Percent(0.0));
        assert_eq!(
            reading.reset_at,
            Some(UNIX_EPOCH + Duration::from_secs(2000600000))
        );
        assert_eq!(reading.state, State::Critical);
        assert!(!reading.windows[0].limit_reached);
        assert!(reading.windows[1].limit_reached);
        assert_eq!(reading.detail.len(), 2);
    }

    #[test]
    fn exhausted_window_overrides_each_display_mode() {
        for mode in ["most_constrained", "nearest_reset", "primary", "secondary"] {
            let reading = reading_from_response(response(25.0, 100.0, false), mode);
            assert_eq!(reading.value, Value::Percent(0.0), "mode={mode}");
            assert_eq!(reading.reset_at, reading.windows[1].reset_at, "mode={mode}");
            let reading = reading_from_response(response(100.0, 25.0, false), mode);
            assert_eq!(reading.value, Value::Percent(0.0), "mode={mode}");
            assert_eq!(reading.reset_at, reading.windows[0].reset_at, "mode={mode}");
        }
    }

    #[test]
    fn both_exhausted_windows_show_the_last_reset() {
        let reading = reading_from_response(response(100.0, 100.0, true), "most_constrained");
        assert_eq!(reading.value, Value::Percent(0.0));
        assert_eq!(reading.reset_at, reading.windows[1].reset_at);
    }

    #[test]
    fn elapsed_short_window_does_not_hide_an_exhausted_weekly_window() {
        let mut response = response(25.0, 100.0, false);
        response
            .rate_limit
            .as_mut()
            .unwrap()
            .primary_window
            .as_mut()
            .unwrap()
            .reset_at = Some(1);
        let reading = reading_from_response(response, "most_constrained");
        assert_eq!(reading.value, Value::Percent(0.0));
        assert_eq!(reading.reset_at, reading.windows[1].reset_at);
    }

    #[test]
    fn healthy_windows_keep_the_configured_display_mode() {
        for (mode, expected) in [
            ("most_constrained", 10.0),
            ("nearest_reset", 75.0),
            ("primary", 75.0),
            ("secondary", 10.0),
        ] {
            let reading = reading_from_response(response(25.0, 90.0, false), mode);
            assert_eq!(reading.value, Value::Percent(expected), "mode={mode}");
            assert_eq!(
                reading.state,
                if expected <= 25.0 {
                    State::Warning
                } else {
                    State::Ok
                }
            );
        }
    }

    #[test]
    fn global_reached_flag_sets_critical_state_without_marking_each_window() {
        let reading = reading_from_response(response(25.0, 90.0, true), "most_constrained");
        assert_eq!(reading.value, Value::Percent(10.0));
        assert_eq!(reading.state, State::Critical);
        assert!(reading.windows.iter().all(|window| !window.limit_reached));
    }
}
