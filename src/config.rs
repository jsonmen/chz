use chryzantema_config::ClientConfig;
use serde::Deserialize;

pub const DEFAULT_MIN_INPUT_HEIGHT: u16 = 3;
pub const DEFAULT_MAX_INPUT_HEIGHT: u16 = 8;
pub const DEFAULT_STATUS_LINE: &str =
    "CMD | n: new tab | i: chat | s: chat selector | w: close | q: quit";
pub const DEFAULT_SYSTEM_PROMPT: &str = "You are a helpful assistant.";

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ChzConfig {
    pub client: ClientConfig,
    pub min_input_height: u16,
    pub max_input_height: u16,
    pub status_line: String,
    pub default_system_prompt: String,
}

impl Default for ChzConfig {
    fn default() -> Self {
        Self {
            client: ClientConfig::default(),
            min_input_height: DEFAULT_MIN_INPUT_HEIGHT,
            max_input_height: DEFAULT_MAX_INPUT_HEIGHT,
            status_line: DEFAULT_STATUS_LINE.to_string(),
            default_system_prompt: DEFAULT_SYSTEM_PROMPT.to_string(),
        }
    }
}

impl ChzConfig {
    pub fn from_client_config(client: ClientConfig) -> Self {
        Self {
            client,
            ..Self::default()
        }
    }
}
