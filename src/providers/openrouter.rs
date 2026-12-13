use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::format::format_money;
use crate::models::{DetailLine, ProviderId, Reading, State, Value};

const CURRENCY: &str = "USD";
const STALE_AFTER: Duration = Duration::from_secs(15 * 60);
pub const KEY_TARGET: &str = "AgentLimitMonitor/OpenRouter";

#[derive(Deserialize)]
struct CreditsResponse {
    data: CreditsData,
}

#[derive(Deserialize)]
struct CreditsData {
    total_credits: f64,
    total_usage: f64,
}

#[derive(Deserialize, Serialize)]
pub struct Snapshot {
    pub balance_cents: i64,
    pub updated_at: u64,
}

pub fn poll(config: &Config) -> Reading {
    if config.providers.openrouter.use_api_key {
        return poll_api();
    }
    if let Some(message) = crate::openrouter_webview::last_error() {
        return Reading::error(ProviderId::OpenRouter, State::Error, message);
    }
    let Some(snapshot) = load_snapshot() else {
        return error(format!("OpenRouter: {}", crate::i18n::s().login_required));
    };
    let stale = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|now| now.as_secs().saturating_sub(snapshot.updated_at) > STALE_AFTER.as_secs())
        .unwrap_or(true);
    let state = if stale {
        State::Stale
    } else {
        state_for(snapshot.balance_cents)
    };
    money_reading(snapshot.balance_cents, state)
}

fn poll_api() -> Reading {
    let Some(key) = crate::credentials::read_generic(KEY_TARGET) else {
        return error(crate::i18n::s().api_key_required);
    };
    let authorization = format!("Bearer {}", key.trim());
    let Ok(agent) = crate::http::agent() else {
        return Reading::error(
            ProviderId::OpenRouter,
            State::Error,
            crate::i18n::s().request_failed,
        );
    };
    match agent
        .get("https://openrouter.ai/api/v1/credits")
        .set("Authorization", &authorization)
        .set("Accept", "application/json")
        .call()
    {
        Ok(response) => {
            let Ok(response) = response.into_json::<CreditsResponse>() else {
                return Reading::error(
                    ProviderId::OpenRouter,
                    State::Error,
                    crate::i18n::s().parse_failed,
                );
            };
            let Some(cents) = balance_cents(&response.data) else {
                return Reading::error(
                    ProviderId::OpenRouter,
                    State::Error,
                    crate::i18n::s().parse_failed,
                );
            };
            money_reading(cents, state_for(cents))
        }
        Err(ureq::Error::Status(status, response)) => {
            let body = response.into_string().unwrap_or_default();
            let (state, reason) = if status == 401 {
                (State::Auth, crate::i18n::s().api_key_rejected)
            } else if status == 403 && body.contains("Only management keys") {
                (State::Auth, crate::i18n::s().openrouter_key_help)
            } else if status == 403 && body.contains("Access denied by security policy") {
                (State::Error, "HTTP 403: Access denied by security policy.")
            } else {
                (State::Error, crate::i18n::s().request_failed)
            };
            Reading::error(ProviderId::OpenRouter, state, reason)
        }
        Err(_) => Reading::error(
            ProviderId::OpenRouter,
            State::Error,
            crate::i18n::s().request_failed,
        ),
    }
}

fn money_reading(cents: i64, state: State) -> Reading {
    Reading {
        provider: ProviderId::OpenRouter,
        value: Value::Money {
            cents,
            currency: CURRENCY.to_string(),
        },
        reset_at: None,
        state,
        title: "OpenRouter · USD".to_string(),
        windows: Vec::new(),
        detail: vec![DetailLine {
            label: crate::i18n::s().balance.to_string(),
            value: format_money(cents, CURRENCY),
            reset: None,
        }],
    }
}

fn balance_cents(data: &CreditsData) -> Option<i64> {
    let cents = ((data.total_credits - data.total_usage) * 100.0).round();
    (cents.is_finite() && cents > i64::MIN as f64 && cents < i64::MAX as f64)
        .then_some(cents as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a saved OpenRouter key and network access"]
    fn saved_key_reads_live_account_balance() {
        let reading = poll_api();
        assert!(
            matches!(reading.value, Value::Money { .. }),
            "OpenRouter status: {:?}; {}",
            reading.state,
            reading.title
        );
        assert!(!reading.state.is_error());
        println!("OpenRouter: authenticated account balance received");
    }

    #[test]
    fn account_balance_subtracts_usage_from_purchased_credits() {
        let response: CreditsResponse =
            serde_json::from_str(r#"{"data":{"total_credits":100.5,"total_usage":25.75}}"#)
                .unwrap();
        assert_eq!(balance_cents(&response.data), Some(7475));
        assert_eq!(
            balance_cents(&CreditsData {
                total_credits: 0.3,
                total_usage: 0.2
            }),
            Some(10)
        );
        assert_eq!(
            balance_cents(&CreditsData {
                total_credits: 0.0,
                total_usage: 0.09
            }),
            Some(-9)
        );
        assert_eq!(
            balance_cents(&CreditsData {
                total_credits: f64::NAN,
                total_usage: 0.0
            }),
            None
        );
    }
}

pub fn snapshot_path() -> PathBuf {
    crate::config::config_path().with_file_name("openrouter.json")
}

pub fn save_snapshot(balance_cents: i64) -> Result<(), String> {
    let snapshot = Snapshot {
        balance_cents,
        updated_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0),
    };
    let text = serde_json::to_string(&snapshot).map_err(|error| error.to_string())?;
    let path = snapshot_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    std::fs::write(path, text).map_err(|error| error.to_string())
}

fn load_snapshot() -> Option<Snapshot> {
    let text = std::fs::read_to_string(snapshot_path()).ok()?;
    serde_json::from_str(&text).ok()
}

fn state_for(cents: i64) -> State {
    if cents <= 0 {
        State::Critical
    } else if cents <= 100 {
        State::Warning
    } else {
        State::Ok
    }
}

fn error(message: impl Into<String>) -> Reading {
    let mut reading = Reading::error(ProviderId::OpenRouter, State::Missing, message);
    reading.title = "OpenRouter".to_string();
    reading
}
