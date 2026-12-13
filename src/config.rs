use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub version: u32,
    pub language: String,
    pub providers: ProvidersConfig,
    pub poll_interval_secs: u64,
    pub display: DisplayConfig,
    pub position: PositionConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: 1,
            language: "system".to_string(),
            providers: ProvidersConfig::default(),
            poll_interval_secs: 120,
            display: DisplayConfig::default(),
            position: PositionConfig::default(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ProvidersConfig {
    pub chatgpt: ChatGptConfig,
    pub zai: ZaiConfig,
    pub deepseek: DeepSeekConfig,
    pub openrouter: OpenRouterConfig,
    pub claude: ClaudeConfig,
    pub antigravity: AntigravityConfig,
    pub copilot: CopilotConfig,
}

impl Default for ProvidersConfig {
    fn default() -> Self {
        Self {
            chatgpt: ChatGptConfig::default(),
            zai: ZaiConfig::default(),
            deepseek: DeepSeekConfig::default(),
            openrouter: OpenRouterConfig::default(),
            claude: ClaudeConfig::default(),
            antigravity: AntigravityConfig::default(),
            copilot: CopilotConfig::default(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatGptConfig {
    pub enabled: bool,
    pub auth_path: String,
    pub window: String,
}

impl Default for ChatGptConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            auth_path: String::new(),
            window: "most_constrained".to_string(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ZaiConfig {
    pub enabled: bool,
    pub account: String,
    pub show_expiry: bool,
    pub refresh_token: bool,
}

impl Default for ZaiConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            account: "auto".to_string(),
            show_expiry: true,
            refresh_token: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DeepSeekConfig {
    pub enabled: bool,
    pub api_key_env: String,
    pub currency: String,
    pub use_platform_token: bool,
}

impl Default for DeepSeekConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            api_key_env: "DEEPSEEK_API_KEY".to_string(),
            currency: "USD".to_string(),
            use_platform_token: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenRouterConfig {
    pub enabled: bool,
    pub use_api_key: bool,
}

impl Default for OpenRouterConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            use_api_key: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ClaudeConfig {
    pub enabled: bool,
    pub auth_path: String,
}

impl Default for ClaudeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            auth_path: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AntigravityConfig {
    pub enabled: bool,
}

impl Default for AntigravityConfig {
    fn default() -> Self {
        Self { enabled: false }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CopilotConfig {
    pub enabled: bool,
}

impl Default for CopilotConfig {
    fn default() -> Self {
        Self { enabled: false }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DisplayConfig {
    pub metric: String,
    pub labels: String,
    pub dock: String,
    pub compact: bool,
}

impl Default for DisplayConfig {
    fn default() -> Self {
        Self {
            metric: "remaining".to_string(),
            labels: "full".to_string(),
            dock: "taskbar".to_string(),
            compact: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PositionConfig {
    pub taskbar_index: usize,
    pub offset: i32,
}

impl Default for PositionConfig {
    fn default() -> Self {
        Self {
            taskbar_index: 0,
            offset: 0,
        }
    }
}

impl Config {
    pub fn sanitize(&mut self) {
        self.poll_interval_secs = self.poll_interval_secs.clamp(30, 3600);
        self.position.taskbar_index = self.position.taskbar_index.min(8);
        self.position.offset = self.position.offset.max(0);
        if self.display.labels != "short" {
            self.display.labels = "full".to_string();
        }
        if self.display.dock != "floating" {
            self.display.dock = "taskbar".to_string();
        }
        if self.providers.chatgpt.window != "nearest_reset"
            && self.providers.chatgpt.window != "primary"
            && self.providers.chatgpt.window != "secondary"
        {
            self.providers.chatgpt.window = "most_constrained".to_string();
        }
        if self.providers.deepseek.currency.trim().is_empty() {
            self.providers.deepseek.currency = "USD".to_string();
        }
    }

    pub fn deepseek_key(&self) -> Option<String> {
        let env_name = if self.providers.deepseek.api_key_env.trim().is_empty() {
            "DEEPSEEK_API_KEY"
        } else {
            self.providers.deepseek.api_key_env.trim()
        };
        if let Ok(value) = std::env::var(env_name) {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
        None
    }
}

pub fn config_path() -> PathBuf {
    if let Ok(value) = std::env::var("ALM_CONFIG") {
        let value = value.trim();
        if !value.is_empty() {
            return PathBuf::from(value);
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let portable = dir.join("config.json");
            if portable.is_file() {
                return portable;
            }
        }
    }

    let appdata = std::env::var("APPDATA")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));

    appdata.join("AgentLimitMonitor").join("config.json")
}

pub fn load() -> (Config, PathBuf) {
    let path = config_path();
    let mut config = match std::fs::read_to_string(&path) {
        Ok(text) => match parse_config(&text) {
            Ok(config) => config,
            Err(error) => {
                crate::diagnose::log_error(
                    &format!("unable to parse config {}; using defaults", path.display()),
                    error,
                );
                Config::default()
            }
        },
        Err(_) => Config::default(),
    };
    config.sanitize();
    (config, path)
}

fn parse_config(text: &str) -> Result<Config, serde_json::Error> {
    let value: serde_json::Value = serde_json::from_str(text)?;
    let missing_openrouter = value
        .get("providers")
        .and_then(|providers| providers.get("openrouter"))
        .is_none();
    let mut config: Config = serde_json::from_value(value)?;
    if missing_openrouter {
        restore_openrouter(
            &mut config,
            crate::credentials::read_generic(crate::providers::openrouter::KEY_TARGET).is_some(),
        );
    }
    Ok(config)
}

fn restore_openrouter(config: &mut Config, saved_key: bool) {
    if saved_key {
        config.providers.openrouter.enabled = true;
        config.providers.openrouter.use_api_key = true;
    }
}

pub fn save(config: &Config, path: &Path) -> Result<PathBuf, String> {
    let text = serde_json::to_string_pretty(config).map_err(|error| error.to_string())?;
    let first_error = match write_atomic(path, text.as_bytes()) {
        Ok(()) => return Ok(path.to_path_buf()),
        Err(error) => error,
    };

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let fallback = dir.join("config.json");
            if fallback != path && write_atomic(&fallback, text.as_bytes()).is_ok() {
                crate::diagnose::log(format!(
                    "config path {} was not writable; using {}",
                    path.display(),
                    fallback.display()
                ));
                return Ok(fallback);
            }
        }
    }

    Err(format!("{}: {first_error}", path.display()))
}

fn write_atomic(path: &Path, text: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let result = (|| {
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(text)?;
        file.sync_all()?;
        drop(file);
        replace_file(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

fn replace_file(temporary: &Path, path: &Path) -> std::io::Result<()> {
    let mut delays = [20, 40, 80, 160, 320].into_iter();
    loop {
        match std::fs::rename(temporary, path) {
            Ok(()) => return Ok(()),
            Err(error) => {
                // Windows scanners/readers can briefly prevent replacing an existing file.
                if !matches!(error.raw_os_error(), Some(5 | 32 | 33)) {
                    return Err(error);
                }
                let Some(delay) = delays.next() else {
                    return Err(error);
                };
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_replacement_survives_a_temporary_windows_file_lock() {
        use std::os::windows::fs::OpenOptionsExt;
        use std::time::Duration;

        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("alm-config-lock-test-{}.json", std::process::id()));
        std::fs::write(&path, b"old config").unwrap();
        let reader = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(3) // FILE_SHARE_READ | FILE_SHARE_WRITE, without FILE_SHARE_DELETE
            .open(&path)
            .unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            drop(reader);
        });
        let result = write_atomic(&path, b"new config");
        release.join().unwrap();
        let contents = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(result.is_ok(), "config replacement failed: {result:?}");
        assert_eq!(contents, b"new config");
    }

    #[test]
    fn failed_config_replacement_preserves_the_original_file() {
        use std::os::windows::fs::OpenOptionsExt;

        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("alm-config-blocked-test-{}.json", std::process::id()));
        std::fs::write(&path, b"original config").unwrap();
        let reader = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(&path)
            .unwrap();
        let result = write_atomic(&path, b"new config");
        drop(reader);
        let contents = std::fs::read(&path).unwrap();
        let temporary = path.with_extension(format!("json.{}.tmp", std::process::id()));
        let _ = std::fs::remove_file(&path);
        assert!(result.is_err());
        assert_eq!(contents, b"original config");
        assert!(!temporary.exists());
    }

    #[test]
    fn openrouter_connection_survives_config_replacement_and_restart() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("alm-config-test-{}.json", std::process::id()));
        save(&Config::default(), &path).unwrap();
        let mut config = Config::default();
        config.providers.openrouter.enabled = true;
        config.providers.openrouter.use_api_key = true;
        assert_eq!(save(&config, &path).unwrap(), path);
        let restored: Config = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let _ = std::fs::remove_file(path);
        assert!(restored.providers.openrouter.enabled);
        assert!(restored.providers.openrouter.use_api_key);
    }

    #[test]
    fn saved_key_recovers_a_missing_legacy_provider() {
        let mut config = Config::default();
        restore_openrouter(&mut config, true);
        assert!(config.providers.openrouter.enabled);
        assert!(config.providers.openrouter.use_api_key);
        let explicitly_disabled =
            r#"{"providers":{"openrouter":{"enabled":false,"use_api_key":true}}}"#;
        assert!(
            !parse_config(explicitly_disabled)
                .unwrap()
                .providers
                .openrouter
                .enabled
        );
    }
}
