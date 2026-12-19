use chryzantema_error::ClientError;
use chryzantema_hdk::{Client, InferenceExt};
use chryzantema_proto::{ChatMessage, ModelContext};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Ask,
    Build,
    Yolo,
}

impl Mode {
    pub fn label(&self) -> &'static str {
        match self {
            Mode::Ask => "ASK",
            Mode::Build => "BUILD",
            Mode::Yolo => "YOLO",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            Mode::Ask => "No write/execute tools; user-approved config only",
            Mode::Build => "Writes & execution allowed; approval callback required",
            Mode::Yolo => "All tools enabled; auto-approval with no limit",
        }
    }

    pub fn auto_approve(&self) -> bool {
        matches!(self, Mode::Yolo)
    }
}

pub struct ChzTab {
    pub messages: Vec<ChatMessage>,
    pub model_session_id: String,
    pub context_session_id: String,
    pub backend: String,
    pub chat_mode: bool,
    pub mode: Mode,
    pub scroll_offset: u16,
    pub dirty: bool,
}

impl ChzTab {
    pub async fn load_tab(&self, client: &Client) -> Result<(), ClientError> {
        client.model_switch(self.model_session_id.clone()).await?;
        client
            .context_switch(self.context_session_id.clone())
            .await?;
        Ok(())
    }

    pub async fn create_tab(
        client: &Client,
        model_session_id: String,
        chat_mode: bool,
        mode: Mode,
        context: Option<ModelContext>,
    ) -> Result<Self, ClientError> {
        client.model_switch(model_session_id.clone()).await?;
        let context_id = client.context_create_and_switch(context).await?;
        client.chat_mode_set(chat_mode).await?;

        Ok(Self {
            messages: Vec::new(),
            model_session_id,
            context_session_id: context_id,
            backend: client.config.default_inference.clone(),
            scroll_offset: 0,
            chat_mode,
            mode,
            dirty: false,
        })
    }

    pub async fn delete_tab(self, client: &Client) -> Result<(), ClientError> {
        client.model_switch(self.model_session_id).await?;
        let _ = client.context_delete(self.context_session_id).await?;
        Ok(())
    }

    pub fn push_assistant_reply(&mut self, reply: String) {
        self.messages.push(ChatMessage {
            role: "assistant".to_string(),
            message: reply,
        });
        self.dirty = true;
    }

    pub fn title(&self) -> String {
        format!(
            "[{}] {} ({}) Backend: {} Chat Mode: {}",
            self.mode.label(),
            self.model_session_id,
            self.context_session_id,
            self.backend,
            self.chat_mode,
        )
    }
}
