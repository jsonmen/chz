use crate::config::ChzConfig;
use chryzantema_error::ClientError;
use chryzantema_hdk::{Client, InferenceExt};
use chryzantema_proto::{ChatMessage, ModelContext};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Ask,
    Build,
    Yolo,
}

#[derive(Debug, Clone)]
pub enum ApprovalDecision {
    AutoApprove,
    AutoReject,
    PromptUser(String),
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
            Mode::Ask => "ask_mode_toolkit only; auto-reject approval requests",
            Mode::Build => "Model context allow_tools; prompt user on approval requests",
            Mode::Yolo => "Allow + ask tools enabled; auto-approve approval requests",
        }
    }

    /// Transforms a base `ModelContext` according to the tab's `Mode` and `ChzConfig`.
    pub fn apply_to_context(&self, mut ctx: ModelContext, config: &ChzConfig) -> ModelContext {
        match self {
            Mode::Ask => {
                ctx.tool_settings.allow_tools = config.ask_mode_toolkit.clone();
                ctx.tool_settings.ask_tools = None;
            }
            Mode::Build => {
                // Keep allow_tools / ask_tools as defined in the model context.
            }
            Mode::Yolo => {
                if let (Some(ask_tools), Some(allow_tools)) = (
                    ctx.tool_settings.ask_tools.as_mut(),
                    ctx.tool_settings.allow_tools.as_mut(),
                ) {
                    for tool in ask_tools.drain(..) {
                        if !allow_tools.contains(&tool) {
                            allow_tools.push(tool);
                        }
                    }
                }
            }
        }
        ctx
    }

    pub fn approval_decision(&self, action_desc: &str) -> ApprovalDecision {
        match self {
            Mode::Ask => ApprovalDecision::AutoReject,
            Mode::Yolo => ApprovalDecision::AutoApprove,
            Mode::Build => ApprovalDecision::PromptUser(format!(
                "Tab mode [{}] requests approval for:\n{action_desc}",
                self.label()
            )),
        }
    }
}

pub struct ChzTab {
    pub messages: Vec<ChatMessage>,
    pub model_session_id: String,
    pub context_session_id: String,
    pub backend: String,
    pub chat_mode: bool,
    pub mode: Mode,
    pub supported_reasoning_efforts: Vec<String>,
    pub reasoning_effort: usize,
    pub scroll_offset: u16,
    pub dirty: bool,
}

impl ChzTab {
    pub async fn create_tab(
        client: &Client,
        model_session_id: String,
        chat_mode: bool,
        mode: Mode,
        context: Option<ModelContext>,
        supported_reasoning_efforts: Option<Vec<String>>,
    ) -> Result<Self, ClientError> {
        client.model_switch(model_session_id.clone()).await?;
        let context_id = client.context_create_and_switch(context).await?;
        client.chat_mode_set(chat_mode).await?;

        let supported_reasoning_efforts = match supported_reasoning_efforts {
            Some(efforts) if !efforts.is_empty() => efforts,
            _ => vec!["none".to_string()],
        };

        Ok(Self {
            messages: Vec::new(),
            model_session_id,
            context_session_id: context_id,
            backend: client.config.default_inference.clone(),
            scroll_offset: 0,
            chat_mode,
            mode,
            supported_reasoning_efforts,
            reasoning_effort: 0,
            dirty: false,
        })
    }

    pub fn current_reasoning_effort(&self) -> String {
        self.supported_reasoning_efforts
            .get(self.reasoning_effort)
            .cloned()
            .unwrap_or_else(|| "none".to_string())
    }

    pub fn cycle_reasoning_effort(&mut self) {
        if !self.supported_reasoning_efforts.is_empty() {
            self.reasoning_effort =
                (self.reasoning_effort + 1) % self.supported_reasoning_efforts.len();
        }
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
            "[{}] {} ({}) Backend: {} Chat Mode: {} Effort: {}",
            self.mode.label(),
            self.model_session_id,
            self.context_session_id,
            self.backend,
            self.chat_mode,
            self.current_reasoning_effort(),
        )
    }
}
