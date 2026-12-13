use anyhow::{Context, Result, anyhow};
use chryzantema_proto::{Event, receive_event, send_event};
use chryzantema_types::Types;
use std::path::{Path, PathBuf};
use tokio::net::UnixStream as AsyncUnixStream;

pub struct IpcClient {
    socket_path: PathBuf,
}

impl IpcClient {
    pub fn new<P: AsRef<Path>>(socket_path: P) -> Self {
        Self {
            socket_path: socket_path.as_ref().to_path_buf(),
        }
    }

    pub async fn send_request(
        &self,
        petal_name: &str,
        event_name: &str,
        payload: Types,
    ) -> Result<Types> {
        let stream = AsyncUnixStream::connect(&self.socket_path)
            .await
            .with_context(|| {
                format!(
                    "Failed to connect to daemon socket at {:?}",
                    self.socket_path
                )
            })?;

        let (mut reader, mut writer) = stream.into_split();

        let event = Event {
            id: 0,
            petal_name: petal_name.to_string(),
            event_name: event_name.to_string(),
            is_special: false,
            payload,
        };

        send_event(&mut writer, &event).await?;
        let response = receive_event(&mut reader).await?;

        match response.payload {
            Types::Error(err) => Err(anyhow!("Error from '{petal_name}': {err}")),
            other => Ok(other),
        }
    }

    /// Fetches target model details from model-manager and triggers llama-cpp load
    pub async fn prepare_model(&self, model_name: &str) -> Result<()> {
        // 1. Fetch model configuration from model-manager
        let model_payload = self
            .send_request(
                "model_manager",
                "get_model",
                Types::Value(serde_json::Value::String(model_name.to_string())),
            )
            .await?;

        // 2. Load model into llama-cpp engine
        self.send_request("llama-cpp", "load", model_payload)
            .await?;
        Ok(())
    }
}
