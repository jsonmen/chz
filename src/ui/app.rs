use crate::config::ChzConfig;
use crate::ui::selector::SelectorState;
use crate::ui::session::ModelSession;
use crate::ui::tab::{ApprovalDecision, ChzTab, Mode};
use anyhow::Result;
use chryzantema_hdk::{ChatManagerExt, Client, InferenceExt, ModelManagerExt, ReceivedEvent};
use chryzantema_proto::{
    ChatEntry, ChatMessage, ChatMetadata, ModelContext, ModelParameters, Prompt, ToolSettings,
};
use chryzantema_types::Types;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use dashmap::DashMap;
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Borders, Clear, Paragraph, Tabs, Wrap},
};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use time::OffsetDateTime;
use tui_textarea::{Input, TextArea};

pub type App = Chz;

/// Callback used by the harness to decide how to handle an approval request.
pub type ApprovalCallback = Arc<dyn Fn(&ChzTab, &str) -> ApprovalDecision + Send + Sync>;

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}

fn generate_short_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{:06x}", nanos as u32)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectorKind {
    Session,
    Model,
    ContextChoice,
    Chat,
    TabMode,
    NoTabsWithLoadedModel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarningAction {
    CloseTab(usize),
    QuitApp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputPurpose {
    SaveChatTitle,
    NewContextPrompt,
    CustomModelContextPrompt,
}

#[derive(Debug, Clone)]
pub enum PopupState {
    Approval {
        title: String,
        message: String,
        pending_prompt: Option<String>,
        approval_id: Option<u64>,
    },
    Input {
        title: String,
        purpose: InputPurpose,
        buffer: String,
    },
    Warning {
        title: String,
        message: String,
        on_confirm: WarningAction,
    },
}

pub enum AppMode {
    CommandMode,
    ChattingMode,
    Selector(SelectorKind, SelectorState),
}

pub struct Chz {
    pub client: Client,
    pub config: ChzConfig,
    pub sessions: DashMap<String, ModelSession>,
    pub mode: AppMode,
    pub popup: Option<PopupState>,
    pub textarea: TextArea<'static>,
    pub is_chat_mode: bool,
    pub active_model: Option<String>,
    pub pending_model_name: Option<String>,
    pub pending_model_for_new_tab: Option<String>,
    pub is_loading: bool,
    pub status_line: String,
    pub approval_callback: ApprovalCallback,
}

impl Chz {
    pub fn new(
        client: Client,
        config: ChzConfig,
        is_chat_mode: bool,
        model: Option<String>,
        _chat: Option<String>,
    ) -> Self {
        let textarea = Self::new_textarea();
        let status_line = config.status_line.clone();

        let default_callback: ApprovalCallback =
            Arc::new(|tab, action_desc| tab.mode.approval_decision(action_desc));

        Self {
            client,
            config,
            sessions: DashMap::new(),
            mode: AppMode::CommandMode,
            popup: None,
            textarea,
            is_chat_mode,
            active_model: model,
            pending_model_name: None,
            pending_model_for_new_tab: None,
            is_loading: false,
            status_line,
            approval_callback: default_callback,
        }
    }

    fn active_session_has_tabs(&self) -> bool {
        self.active_model
            .as_deref()
            .and_then(|name| self.sessions.get(name))
            .map(|s| !s.tabs.is_empty())
            .unwrap_or(false)
    }

    fn active_session_current_tab_idx(&self) -> Option<usize> {
        self.active_model
            .as_deref()
            .and_then(|name| self.sessions.get(name))
            .and_then(|s| {
                if s.tabs.is_empty() {
                    None
                } else {
                    Some(s.current_tab)
                }
            })
    }

    async fn ensure_session_entry(&self, session_name: &str) -> Result<()> {
        if !self.sessions.contains_key(session_name) {
            // -- is default session delimiter
            let model_name = match session_name.split("--").next() {
                Some(name) => Ok(name),
                None => Err(anyhow::anyhow!("session name is an empty string")),
            }?;
            let meta = self.client.get_model(model_name).await?;
            let supported_reasoning_efforts = match meta.params.clone() {
                ModelParameters::HuggingFace { .. } => Err(anyhow::anyhow!(
                    "HuggingFace model should first be converted to LlamaCpp before it can be loaded."
                )),
                ModelParameters::LlamaCpp { .. } => Ok(None),
                ModelParameters::OpenAiApi { params, .. } => {
                    Ok(Some(params.supported_reasoning_efforts))
                }
            }?;

            self.sessions.insert(
                session_name.to_string(),
                ModelSession::new(meta.get_default_context(), supported_reasoning_efforts),
            );
        }
        Ok(())
    }

    fn growable_input_height(&self, available_width: u16) -> u16 {
        let inner_width = available_width.saturating_sub(2).max(1) as usize;
        let mut visual_lines: usize = 0;

        for line in self.textarea.lines() {
            let len = line.chars().count().max(1);
            visual_lines += (len + inner_width - 1) / inner_width;
        }

        let desired = (visual_lines.max(1) as u16).saturating_add(2);
        desired.clamp(self.config.min_input_height, self.config.max_input_height)
    }

    fn take_textarea_text(&mut self) -> String {
        let text = self.textarea.lines().join("\n");
        self.textarea = Self::new_textarea();
        text
    }

    fn new_textarea() -> TextArea<'static> {
        let mut textarea = TextArea::default();
        textarea.set_cursor_line_style(Style::default());
        textarea
    }

    fn temp_history_path(&self, session_id: &str) -> PathBuf {
        let clean_id = session_id.replace(['/', '\\', ':', ' '], "_");
        std::env::temp_dir().join(format!("chryzantema_session_{clean_id}.json"))
    }

    async fn save_current_tab_chat(&mut self, chat_name: String) -> Result<()> {
        let Some(model_name) = self.active_model.clone() else {
            return Err(anyhow::anyhow!(
                "Active model should be loaded before saving chat"
            ));
        };
        if !self.active_session_has_tabs() {
            return Ok(());
        }

        let now = OffsetDateTime::now_utc();
        let title = if chat_name.trim().is_empty() {
            format!("Chat {}", generate_short_id())
        } else {
            chat_name.trim().to_string()
        };

        let model_context = self
            .sessions
            .get(&model_name)
            .map(|s| s.model_context.clone())
            .ok_or(anyhow::anyhow!("Can't save chat without active model"))?;

        let messages = self.client.chat_history_get().await?;
        let entry = ChatEntry {
            chat_id: generate_short_id(),
            meta: ChatMetadata {
                title,
                creation_date: now,
                last_message_date: now,
                messages,
                model_context,
            },
        };
        self.client.create_chat(entry).await?;
        if let Some(mut session) = self.sessions.get_mut(&model_name)
            && let Some(t) = session.current_tab_mut()
        {
            t.dirty = false;
        }
        self.status_line = "Chat saved.".to_string();
        Ok(())
    }

    /// Loads a model returning a plain `String` session name and inserts a `ModelSession`
    /// into `self.sessions`.
    async fn load_model_session(
        &mut self,
        model_name: &str,
        custom_system_prompt: Option<String>,
    ) -> Result<String> {
        let mut meta = self.client.get_model(model_name).await?;
        if let Some(prompt) = custom_system_prompt {
            meta.system_prompt = prompt;
        }

        let payload = Types::Value(serde_json::to_value(&meta)?);
        let supported_reasoning_efforts = match meta.params.clone() {
            ModelParameters::HuggingFace { .. } => Err(anyhow::anyhow!(
                "HuggingFace model should first be converted to LlamaCpp before it can be loaded."
            )),
            ModelParameters::LlamaCpp { .. } => Ok(None),
            ModelParameters::OpenAiApi { params, .. } => {
                Ok(Some(params.supported_reasoning_efforts))
            }
        }?;

        let model_context = meta.get_default_context();

        let resp = match self
            .client
            .send_and_receive_event(&self.client.config.default_inference, "model_load", payload)
            .await?
        {
            ReceivedEvent::Regular(v) => v,
            other => return Err(anyhow::anyhow!("Unexpected model_load event: {other:?}")),
        };

        let session_name: String = match resp {
            Types::Value(v) => serde_json::from_value(v)?,
            other => return Err(anyhow::anyhow!("Unexpected model_load response: {other:?}")),
        };

        self.sessions.insert(
            session_name.clone(),
            ModelSession::new(model_context, supported_reasoning_efforts),
        );
        self.active_model = Some(session_name.clone());
        Ok(session_name)
    }

    pub async fn initialize(&mut self) -> Result<()> {
        let active_sessions = self.client.model_list().await.unwrap_or_default();

        if let Some(ref model_name) = self.active_model.clone() {
            self.pending_model_name = Some(model_name.clone());
            self.open_context_choice_selector(model_name);
            return Ok(());
        }

        if !active_sessions.is_empty() {
            let mut options = vec!["+ Load New Model".to_string()];
            options.extend(active_sessions);
            self.mode = AppMode::Selector(
                SelectorKind::Session,
                SelectorState::new(" Select Active Session ".into(), options),
            );
            return Ok(());
        }

        self.open_model_selector().await
    }

    async fn open_model_selector(&mut self) -> Result<()> {
        let models = self.client.list_models().await?;
        self.mode = AppMode::Selector(
            SelectorKind::Model,
            SelectorState::new(" Select Model ".into(), models),
        );
        Ok(())
    }

    fn open_context_choice_selector(&mut self, model_name: &str) {
        self.pending_model_name = Some(model_name.to_string());
        let items = vec![
            "Use Default Model Context (config / Null)".to_string(),
            "Enter Custom System Prompt...".to_string(),
        ];
        self.mode = AppMode::Selector(
            SelectorKind::ContextChoice,
            SelectorState::new(format!(" Context for Model '{model_name}' "), items),
        );
    }

    fn open_tab_mode_selector(&mut self, session_name: Option<String>) {
        self.pending_model_for_new_tab = session_name;
        let items = vec![
            format!("Ask — {}", Mode::Ask.description()),
            format!("Build — {}", Mode::Build.description()),
            format!("Yolo — {}", Mode::Yolo.description()),
        ];
        self.mode = AppMode::Selector(
            SelectorKind::TabMode,
            SelectorState::new(" Select Tab Mode (Ask / Build / Yolo) ".into(), items),
        );
    }

    fn open_no_tabs_selector(&mut self) {
        let items = vec![
            "+ Create New Tab (New Context)".to_string(),
            "Delete Model Session (Unload)".to_string(),
            "+ Load Another Model".to_string(),
        ];
        self.mode = AppMode::Selector(
            SelectorKind::NoTabsWithLoadedModel,
            SelectorState::new(" No Tabs Open — Model Session Loaded ".into(), items),
        );
    }

    async fn create_new_tab_with_mode(
        &mut self,
        mode: Mode,
        context: Option<ModelContext>,
    ) -> Result<()> {
        let session_id = match self
            .pending_model_for_new_tab
            .clone()
            .or_else(|| self.active_model.clone())
        {
            Some(id) => id,
            None => {
                self.open_model_selector().await?;
                return Ok(());
            }
        };

        self.ensure_session_entry(&session_id).await?;

        let base_context = context.unwrap_or_else(|| {
            self.sessions
                .get(&session_id)
                .map(|s| s.model_context.clone())
                .unwrap_or_default()
        });
        let effective_context = mode.apply_to_context(base_context, &self.config);
        let supported_efforts = self
            .sessions
            .get(&session_id)
            .map(|s| s.supported_reasoning_efforts.clone());

        let tab = ChzTab::create_tab(
            &self.client,
            session_id.clone(),
            self.is_chat_mode,
            mode,
            Some(effective_context),
            supported_efforts,
        )
        .await?;

        self.active_model = Some(session_id.clone());
        if let Some(mut session) = self.sessions.get_mut(&session_id) {
            session.push_tab(tab);
        }

        self.mode = AppMode::ChattingMode;
        self.status_line = format!(
            "Created [{}] tab; type prompt and press Enter.",
            mode.label()
        );
        Ok(())
    }

    async fn switch_to_tab(&mut self, index: usize) -> Result<()> {
        let Some(model_name) = self.active_model.clone() else {
            return Ok(());
        };
        let target_tab = if let Some(mut session) = self.sessions.get_mut(&model_name) {
            if index < session.tabs.len() {
                session.current_tab = index;
                Some((
                    session.tabs[index].model_session_id.clone(),
                    session.tabs[index].context_session_id.clone(),
                ))
            } else {
                None
            }
        } else {
            None
        };

        if let Some((model_session_id, context_session_id)) = target_tab {
            self.client.model_switch(model_session_id).await?;
            self.client.context_switch(context_session_id).await?;
        }
        Ok(())
    }

    async fn request_close_tab(&mut self, index: usize) -> Result<()> {
        let Some(model_name) = self.active_model.clone() else {
            return Ok(());
        };
        let should_warn = self
            .sessions
            .get(&model_name)
            .and_then(|s| s.tabs.get(index).map(|t| t.dirty && !t.messages.is_empty()))
            .unwrap_or(false);

        if should_warn {
            self.popup = Some(PopupState::Warning {
                title: " Unsaved Chat Warning ".to_string(),
                message: "This tab has messages that may not be saved to chat history.\nClose tab anyway?".to_string(),
                on_confirm: WarningAction::CloseTab(index),
            });
            return Ok(());
        }
        self.force_close_tab(index).await
    }

    async fn force_close_tab(&mut self, index: usize) -> Result<()> {
        let Some(model_name) = self.active_model.clone() else {
            return Ok(());
        };

        let removed = self
            .sessions
            .get_mut(&model_name)
            .and_then(|mut s| s.remove_tab(index));

        if let Some(removed_tab) = removed {
            let path = self.temp_history_path(&removed_tab.context_session_id);
            if let Ok(json) = serde_json::to_string_pretty(&removed_tab.messages) {
                let _ = fs::write(path, json);
            }
            let _ = removed_tab.delete_tab(&self.client).await;
        }

        if let Some(next_idx) = self.active_session_current_tab_idx() {
            self.switch_to_tab(next_idx).await?;
        } else if self.active_model.is_some() {
            self.open_no_tabs_selector();
        } else {
            self.open_model_selector().await?;
        }
        Ok(())
    }

    fn crossterm_key_to_input(key: KeyEvent) -> Input {
        use tui_textarea::{Input as TuiInput, Key as TuiKey};

        let tui_key = match key.code {
            KeyCode::Backspace => TuiKey::Backspace,
            KeyCode::Enter => TuiKey::Enter,
            KeyCode::Left => TuiKey::Left,
            KeyCode::Right => TuiKey::Right,
            KeyCode::Up => TuiKey::Up,
            KeyCode::Down => TuiKey::Down,
            KeyCode::Home => TuiKey::Home,
            KeyCode::End => TuiKey::End,
            KeyCode::PageUp => TuiKey::PageUp,
            KeyCode::PageDown => TuiKey::PageDown,
            KeyCode::Tab => TuiKey::Tab,
            KeyCode::Delete => TuiKey::Delete,
            KeyCode::Esc => TuiKey::Esc,
            KeyCode::F(n) => TuiKey::F(n),
            KeyCode::Char(c) => TuiKey::Char(c),
            _ => TuiKey::Null,
        };

        TuiInput {
            key: tui_key,
            ctrl: key.modifiers.contains(KeyModifiers::CONTROL),
            alt: key.modifiers.contains(KeyModifiers::ALT),
            shift: key.modifiers.contains(KeyModifiers::SHIFT),
        }
    }

    pub fn decode_reply(types_val: Types) -> Result<String> {
        match types_val {
            Types::Value(v) => {
                if let Some(s) = v.as_str() {
                    Ok(s.to_string())
                } else {
                    Ok(serde_json::from_value::<String>(v)?)
                }
            }
            other => Err(anyhow::anyhow!("Unexpected reply payload: {other:?}")),
        }
    }

    fn record_assistant_reply(&mut self, model_name: &str, tab_idx: usize, reply: String) {
        let history_snapshot = self.sessions.get_mut(model_name).and_then(|mut s| {
            let t = s.tabs.get_mut(tab_idx)?;
            t.push_assistant_reply(reply);
            Some((t.context_session_id.clone(), t.messages.clone()))
        });

        if let Some((ctx_id, msgs)) = history_snapshot {
            let path = self.temp_history_path(&ctx_id);
            if let Ok(json) = serde_json::to_string_pretty(&msgs) {
                let _ = fs::write(path, json);
            }
        }
    }

    fn approval_decision_for(
        &self,
        model_name: &str,
        tab_idx: usize,
        message: &str,
    ) -> ApprovalDecision {
        self.sessions
            .get(model_name)
            .and_then(|s| {
                s.tabs
                    .get(tab_idx)
                    .map(|tab| (self.approval_callback)(tab, message))
            })
            .unwrap_or(ApprovalDecision::AutoReject)
    }

    async fn process_event_loop(
        &mut self,
        model_name: &str,
        tab_idx: usize,
        mut event: ReceivedEvent,
        pending_prompt: Option<String>,
    ) -> Result<()> {
        loop {
            match event {
                ReceivedEvent::Regular(types_val) => {
                    let reply = Self::decode_reply(types_val)?;
                    self.record_assistant_reply(model_name, tab_idx, reply);
                    break;
                }
                ReceivedEvent::Stream(stream_id) => {
                    let types_val = self.client.convert_stream_to_regular(stream_id).await?;
                    let reply = Self::decode_reply(types_val)?;
                    self.record_assistant_reply(model_name, tab_idx, reply);
                    break;
                }
                ReceivedEvent::Approval { id, message } => {
                    match self.approval_decision_for(model_name, tab_idx, &message) {
                        ApprovalDecision::AutoApprove => {
                            self.client.approve(id).await?;
                            event = self.client.receive_event(id).await?;
                        }
                        ApprovalDecision::AutoReject => {
                            self.client.reject(id).await?;
                            self.status_line =
                                "ASK mode: approval request auto-rejected.".to_string();
                            event = self.client.receive_event(id).await?;
                        }
                        ApprovalDecision::PromptUser(popup_msg) => {
                            self.popup = Some(PopupState::Approval {
                                title: " Approval Required ".to_string(),
                                message: popup_msg,
                                pending_prompt,
                                approval_id: Some(id),
                            });
                            break;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    async fn submit_prompt(&mut self, prompt_text: String) -> Result<()> {
        let trimmed = prompt_text.trim().to_string();
        if trimmed.is_empty() || self.is_loading {
            return Ok(());
        }

        let Some(model_name) = self.active_model.clone() else {
            return Ok(());
        };
        let Some(tab_idx) = self.active_session_current_tab_idx() else {
            return Ok(());
        };

        let switch_ids = self.sessions.get_mut(&model_name).and_then(|mut s| {
            let tab = s.tabs.get_mut(tab_idx)?;
            tab.messages.push(ChatMessage {
                role: "user".to_string(),
                message: prompt_text.clone(),
            });
            tab.dirty = true;
            let ids = (
                tab.model_session_id.clone(),
                tab.context_session_id.clone(),
                tab.current_reasoning_effort(),
            );
            Some(ids)
        });
        let reasoning_effort;
        if let Some((model_session_id, context_session_id, effort)) = switch_ids {
            reasoning_effort = effort;
            self.client.model_switch(model_session_id).await?;
            self.client.context_switch(context_session_id).await?;
        } else {
            return Ok(());
        }

        let prompt = Prompt {
            role: "user".to_string(),
            message: trimmed.clone(),
            reasoning_effort,
            stream: false,
        };
        let payload = Types::Value(serde_json::to_value(&prompt)?);
        let petal = self.client.config.default_inference.clone();

        self.is_loading = true;
        let first_event = self
            .client
            .send_and_receive_event(&petal, "ask", payload)
            .await;
        self.is_loading = false;

        self.process_event_loop(&model_name, tab_idx, first_event?, Some(trimmed))
            .await
    }

    async fn continue_after_approval(&mut self, approval_id: u64) -> Result<()> {
        let Some(model_name) = self.active_model.clone() else {
            return Ok(());
        };
        let Some(tab_idx) = self.active_session_current_tab_idx() else {
            return Ok(());
        };
        let event = self.client.receive_event(approval_id).await?;
        self.process_event_loop(&model_name, tab_idx, event, None)
            .await
    }

    pub async fn handle_key_event(&mut self, key: KeyEvent) -> Result<bool> {
        if self.popup.is_some() {
            return self.handle_popup_key(key).await;
        }

        match &mut self.mode {
            AppMode::Selector(kind, selector) => {
                let kind = *kind;
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => selector.previous(),
                    KeyCode::Down | KeyCode::Char('j') => selector.next(),
                    KeyCode::Enter => {
                        if let Some(choice) = selector.selected() {
                            self.handle_selector_choice(kind, choice).await?;
                        }
                    }
                    KeyCode::Esc => {
                        if self.active_session_has_tabs() {
                            self.mode = AppMode::CommandMode;
                        } else if self.active_model.is_some() {
                            self.open_no_tabs_selector();
                        } else {
                            return Ok(true);
                        }
                    }
                    _ => {}
                }
                return Ok(false);
            }

            AppMode::CommandMode => match (key.modifiers, key.code) {
                (_, KeyCode::Char('q')) => {
                    let any_dirty = self.sessions.iter().any(|s| s.has_dirty_tabs());
                    if any_dirty {
                        self.popup = Some(PopupState::Warning {
                            title: " Unsaved Tabs ".to_string(),
                            message: "One or more tabs have unsaved messages.\nQuit anyway?"
                                .to_string(),
                            on_confirm: WarningAction::QuitApp,
                        });
                        return Ok(false);
                    }
                    return Ok(true);
                }
                (_, KeyCode::Char('i')) | (_, KeyCode::Enter) => {
                    if self.active_session_has_tabs() {
                        self.mode = AppMode::ChattingMode;
                        self.status_line =
                            "CHAT | Enter: send | Alt+Enter: newline | Esc: CommandMode"
                                .to_string();
                    }
                }
                (_, KeyCode::Char('n')) => {
                    if self.active_model.is_some() {
                        self.open_tab_mode_selector(self.active_model.clone());
                    } else {
                        self.open_model_selector().await?;
                    }
                }
                (_, KeyCode::Char('c')) => {
                    if self.active_model.is_some() {
                        self.popup = Some(PopupState::Input {
                            title: " New Context System Prompt ".to_string(),
                            purpose: InputPurpose::NewContextPrompt,
                            buffer: String::new(),
                        });
                    }
                }
                (_, KeyCode::Char('s')) => {
                    let chats = self.client.list_chats().await.unwrap_or_default();
                    let items: Vec<String> = chats
                        .into_iter()
                        .map(|c| format!("{}: {}", c.chat_id, c.title))
                        .collect();
                    self.mode = AppMode::Selector(
                        SelectorKind::Chat,
                        SelectorState::new(" Select Saved Chat ".into(), items),
                    );
                }
                (_, KeyCode::Char('w')) => {
                    if let Some(idx) = self.active_session_current_tab_idx() {
                        self.request_close_tab(idx).await?;
                    }
                }
                (_, KeyCode::Char('r')) => {
                    if let Some(model_name) = self.active_model.clone()
                        && let Some(mut s) = self.sessions.get_mut(&model_name)
                        && let Some(tab) = s.current_tab_mut()
                    {
                        tab.cycle_reasoning_effort();
                    }
                }
                (_, KeyCode::Tab) | (_, KeyCode::Right) => {
                    if let Some(model_name) = self.active_model.clone() {
                        let next = self.sessions.get(&model_name).and_then(|s| {
                            if s.tabs.is_empty() {
                                None
                            } else {
                                Some((s.current_tab + 1) % s.tabs.len())
                            }
                        });
                        if let Some(next_idx) = next {
                            self.switch_to_tab(next_idx).await?;
                        }
                    }
                }
                (_, KeyCode::BackTab) | (_, KeyCode::Left) => {
                    if let Some(model_name) = self.active_model.clone() {
                        let prev = self.sessions.get(&model_name).and_then(|s| {
                            if s.tabs.is_empty() {
                                None
                            } else if s.current_tab == 0 {
                                Some(s.tabs.len() - 1)
                            } else {
                                Some(s.current_tab - 1)
                            }
                        });
                        if let Some(prev_idx) = prev {
                            self.switch_to_tab(prev_idx).await?;
                        }
                    }
                }
                (_, KeyCode::Up) => {
                    if let Some(model_name) = self.active_model.as_deref()
                        && let Some(mut session) = self.sessions.get_mut(model_name)
                        && let Some(tab) = session.current_tab_mut()
                    {
                        tab.scroll_offset = tab.scroll_offset.saturating_sub(3);
                    }
                }
                (_, KeyCode::Down) => {
                    if let Some(model_name) = self.active_model.as_deref()
                        && let Some(mut session) = self.sessions.get_mut(model_name)
                        && let Some(tab) = session.current_tab_mut()
                    {
                        tab.scroll_offset = tab.scroll_offset.saturating_add(3);
                    }
                }
                _ => {}
            },

            AppMode::ChattingMode => match (key.modifiers, key.code) {
                (KeyModifiers::CONTROL, KeyCode::Char('s')) => {
                    self.popup = Some(PopupState::Input {
                        title: " Save Chat As ".to_string(),
                        purpose: InputPurpose::SaveChatTitle,
                        buffer: String::new(),
                    });
                }
                (KeyModifiers::ALT, KeyCode::Enter) | (KeyModifiers::SHIFT, KeyCode::Enter) => {
                    self.textarea.insert_newline();
                }
                (KeyModifiers::NONE, KeyCode::Enter) => {
                    let text = self.take_textarea_text();
                    self.submit_prompt(text).await?;
                }
                (KeyModifiers::NONE, KeyCode::Esc) => {
                    self.mode = AppMode::CommandMode;
                    self.status_line = self.config.status_line.clone();
                }
                (_, KeyCode::PageUp) => {
                    if let Some(model_name) = self.active_model.as_deref()
                        && let Some(mut session) = self.sessions.get_mut(model_name)
                        && let Some(tab) = session.current_tab_mut()
                    {
                        tab.scroll_offset = tab.scroll_offset.saturating_sub(8);
                    }
                }
                (_, KeyCode::PageDown) => {
                    if let Some(model_name) = self.active_model.as_deref()
                        && let Some(mut session) = self.sessions.get_mut(model_name)
                        && let Some(tab) = session.current_tab_mut()
                    {
                        tab.scroll_offset = tab.scroll_offset.saturating_add(8);
                    }
                }
                _ => {
                    self.textarea.input(Self::crossterm_key_to_input(key));
                }
            },
        }

        Ok(false)
    }

    async fn handle_selector_choice(&mut self, kind: SelectorKind, choice: String) -> Result<()> {
        match kind {
            SelectorKind::Session => {
                if choice == "+ Load New Model" {
                    self.open_model_selector().await?;
                } else {
                    self.client.model_switch(&choice).await?;
                    self.ensure_session_entry(&choice).await?;
                    self.active_model = Some(choice.clone());
                    self.open_tab_mode_selector(Some(choice));
                }
            }
            SelectorKind::Model => {
                self.open_context_choice_selector(&choice);
            }
            SelectorKind::ContextChoice => {
                let Some(model_name) = self.pending_model_name.clone() else {
                    self.open_model_selector().await?;
                    return Ok(());
                };
                if choice.starts_with("Enter Custom System Prompt") {
                    self.popup = Some(PopupState::Input {
                        title: format!(" Custom Context Prompt for '{model_name}' "),
                        purpose: InputPurpose::CustomModelContextPrompt,
                        buffer: String::new(),
                    });
                } else {
                    let session_name = self.load_model_session(&model_name, None).await?;
                    self.open_tab_mode_selector(Some(session_name));
                }
            }
            SelectorKind::Chat => {
                let chat_id = choice
                    .split_once(':')
                    .map(|(id, _)| id.trim())
                    .unwrap_or(&choice)
                    .to_string();
                let meta = self.client.get_and_load_chat(&chat_id).await?;
                if let Some(model_name) = self.active_model.as_deref()
                    && let Some(mut session) = self.sessions.get_mut(model_name)
                    && let Some(tab) = session.current_tab_mut()
                {
                    tab.messages = meta.messages;
                    tab.dirty = false;
                }
                self.mode = AppMode::ChattingMode;
            }
            SelectorKind::TabMode => {
                let mode = if choice.starts_with("Build") {
                    Mode::Build
                } else if choice.starts_with("Yolo") {
                    Mode::Yolo
                } else {
                    Mode::Ask
                };
                self.create_new_tab_with_mode(mode, None).await?;
            }
            SelectorKind::NoTabsWithLoadedModel => {
                if choice.starts_with("+ Create New Tab") {
                    self.open_tab_mode_selector(self.active_model.clone());
                } else if choice.starts_with("Delete Model Session") {
                    if let Some(session_name) = self.active_model.take() {
                        self.sessions.remove(&session_name);
                        let _ = self.client.model_unload(session_name).await;
                    }
                    self.open_model_selector().await?;
                } else if choice.starts_with("+ Load Another Model") {
                    self.open_model_selector().await?;
                }
            }
        }
        Ok(())
    }

    async fn handle_popup_key(&mut self, key: KeyEvent) -> Result<bool> {
        let Some(popup) = self.popup.take() else {
            return Ok(false);
        };

        match popup {
            PopupState::Approval {
                pending_prompt,
                approval_id,
                ..
            } => match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                    if let Some(id) = approval_id {
                        self.client.approve(id).await?;
                        self.continue_after_approval(id).await?;
                    } else if let Some(prompt) = pending_prompt {
                        self.submit_prompt(prompt).await?;
                    }
                    self.mode = AppMode::ChattingMode;
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    if let Some(id) = approval_id {
                        self.client.reject(id).await?;
                    }
                    self.status_line = "Action rejected by user.".to_string();
                    self.mode = AppMode::ChattingMode;
                }
                _ => {
                    self.popup = Some(PopupState::Approval {
                        title: " Approval Required ".to_string(),
                        message: "Press [y] to approve or [n]/Esc to reject.".to_string(),
                        pending_prompt,
                        approval_id,
                    });
                }
            },

            PopupState::Input {
                title,
                purpose,
                mut buffer,
            } => match key.code {
                KeyCode::Enter => match purpose {
                    InputPurpose::SaveChatTitle => {
                        self.save_current_tab_chat(buffer).await?;
                    }
                    InputPurpose::NewContextPrompt => {
                        if buffer.trim().is_empty() {
                            self.create_new_tab_with_mode(Mode::Ask, None).await?;
                        } else {
                            let mc = ModelContext {
                                system_prompt: buffer,
                                tool_settings: ToolSettings::default(),
                            };
                            self.create_new_tab_with_mode(Mode::Ask, Some(mc)).await?;
                        };
                    }
                    InputPurpose::CustomModelContextPrompt => {
                        let custom = if buffer.trim().is_empty() {
                            None
                        } else {
                            Some(buffer)
                        };
                        if let Some(model_name) = self.pending_model_name.clone() {
                            let session_name = self.load_model_session(&model_name, custom).await?;
                            self.open_tab_mode_selector(Some(session_name));
                        }
                    }
                },
                KeyCode::Esc => {}
                KeyCode::Backspace => {
                    buffer.pop();
                    self.popup = Some(PopupState::Input {
                        title,
                        purpose,
                        buffer,
                    });
                }
                KeyCode::Char(c) => {
                    buffer.push(c);
                    self.popup = Some(PopupState::Input {
                        title,
                        purpose,
                        buffer,
                    });
                }
                _ => {
                    self.popup = Some(PopupState::Input {
                        title,
                        purpose,
                        buffer,
                    });
                }
            },

            PopupState::Warning { on_confirm, .. } => match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => match on_confirm {
                    WarningAction::CloseTab(idx) => {
                        self.force_close_tab(idx).await?;
                    }
                    WarningAction::QuitApp => return Ok(true),
                },
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    self.status_line = "Action cancelled.".to_string();
                }
                _ => {}
            },
        }

        Ok(false)
    }

    pub fn render(&mut self, f: &mut Frame) {
        let area = f.area();

        match &mut self.mode {
            AppMode::Selector(_, selector) => {
                selector.render(f, area);
            }
            AppMode::CommandMode | AppMode::ChattingMode => {
                let input_height = self.growable_input_height(area.width);
                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(1),
                        Constraint::Min(4),
                        Constraint::Length(input_height),
                    ])
                    .split(area);

                let (tab_titles, selected_tab, history_text, scroll) = self
                    .active_model
                    .as_deref()
                    .and_then(|name| self.sessions.get(name))
                    .map(|session| {
                        let titles: Vec<Line> = if session.tabs.is_empty() {
                            vec![Line::from(" (no tabs) ")]
                        } else {
                            session
                                .tabs
                                .iter()
                                .map(|t| {
                                    let dirty_mark = if t.dirty { "*" } else { "" };
                                    Line::from(format!(" {}{} ", t.title(), dirty_mark))
                                })
                                .collect()
                        };
                        let selected = if session.tabs.is_empty() {
                            0
                        } else {
                            session.current_tab
                        };
                        let (text, scroll) = if let Some(tab) = session.current_tab_ref() {
                            let mut out = String::new();
                            for msg in &tab.messages {
                                out.push_str(&format!("[{}]: {}\n\n", msg.role, msg.message));
                            }
                            (out, tab.scroll_offset)
                        } else {
                            (
                                "No active tab. Press 'n' in CommandMode to create a tab."
                                    .to_string(),
                                0,
                            )
                        };
                        (titles, selected, text, scroll)
                    })
                    .unwrap_or_else(|| {
                        (
                            vec![Line::from(" (no tabs) ")],
                            0,
                            "No active tab. Press 'n' in CommandMode to create a tab.".to_string(),
                            0,
                        )
                    });

                let app_mode_str = match self.mode {
                    AppMode::CommandMode => "CommandMode",
                    AppMode::ChattingMode => "ChattingMode",
                    AppMode::Selector(..) => "Selector",
                };
                let block_title = format!(" Read | {app_mode_str} | {} ", self.status_line);

                let textarea_border_color = match self.mode {
                    AppMode::ChattingMode => Color::Yellow,
                    _ => Color::DarkGray,
                };
                let textarea_block = Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(textarea_border_color))
                    .title(" Input ");
                self.textarea.set_block(textarea_block);

                let tabs_widget = Tabs::new(tab_titles).select(selected_tab).highlight_style(
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                );
                f.render_widget(tabs_widget, chunks[0]);

                let read_block = Paragraph::new(history_text)
                    .block(Block::default().borders(Borders::ALL).title(block_title))
                    .wrap(Wrap { trim: false })
                    .scroll((scroll, 0));
                f.render_widget(read_block, chunks[1]);

                f.render_widget(&self.textarea, chunks[2]);
            }
        }

        if let Some(ref popup) = self.popup {
            render_popup(f, area, popup);
        }
    }
}

fn render_popup(f: &mut Frame, area: Rect, popup: &PopupState) {
    let popup_area = centered_rect(60, 25, area);
    f.render_widget(Clear, popup_area);

    match popup {
        PopupState::Approval { title, message, .. } => {
            let content = format!("{message}\n\n[y] Approve   [n / Esc] Reject");
            let widget = Paragraph::new(content)
                .style(Style::default().fg(Color::Yellow))
                .wrap(Wrap { trim: false })
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(Color::Yellow))
                        .title(title.as_str()),
                );
            f.render_widget(widget, popup_area);
        }
        PopupState::Input { title, buffer, .. } => {
            let content = format!("{buffer}_\n\n[Enter] Confirm   [Esc] Cancel");
            let widget = Paragraph::new(content)
                .style(Style::default().fg(Color::Cyan))
                .wrap(Wrap { trim: false })
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(Color::Cyan))
                        .title(title.as_str()),
                );
            f.render_widget(widget, popup_area);
        }
        PopupState::Warning { title, message, .. } => {
            let content = format!("{message}\n\n[y] Yes   [n / Esc] Cancel");
            let widget = Paragraph::new(content)
                .style(Style::default().fg(Color::Red))
                .wrap(Wrap { trim: false })
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(Color::Red))
                        .title(title.as_str()),
                );
            f.render_widget(widget, popup_area);
        }
    }
}
