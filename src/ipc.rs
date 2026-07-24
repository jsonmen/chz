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
            petal_name: petal_name.to_string(),
            event_name: event_name.to_string(),
            payload,
        };

        send_event(&mut writer, &event).await?;
        let response = receive_event(&mut reader).await?;

        match response.payload {
            Types::ErrorMessage(err) => Err(anyhow!("Error from '{petal_name}': {err}")),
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
                Types::Message(model_name.to_string()),
            )
            .await?;

        // 2. Load model into llama-cpp engine
        self.send_request("llama-cpp", "load", model_payload)
            .await?;
        Ok(())
    }

    /// Loads chat history into llama-cpp and warms up the KV cache
    pub async fn load_chat(&self, chat_name: &str) -> Result<()> {
        let chat_meta = self
            .send_request(
                "chat_manager",
                "get_chat",
                Types::Message(chat_name.to_string()),
            )
            .await?;

        self.send_request("llama-cpp", "load_chat", chat_meta)
            .await?;
        Ok(())
    }
}
