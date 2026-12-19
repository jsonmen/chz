use crate::config::ChzConfig;
use crate::ui::selector::SelectorState;
use crate::ui::tab::{ChzTab, Mode};
use anyhow::Result;
use chryzantema_hdk::{ChatManagerExt, Client, InferenceExt, ModelManagerExt, ReceivedEvent};
use chryzantema_proto::{ChatEntry, ChatMessage, ChatMetadata, ModelContext, Prompt, ToolSettings};
use chryzantema_types::Types;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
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

/// Callback used by the harness to request an approval popup (e.g., in `Mode::Build`).
/// Returns `Some(prompt_message)` to display a popup, or `None` if auto-decided.
pub type ApprovalCallback = Arc<dyn Fn(&ChzTab, &str) -> Option<String> + Send + Sync>;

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
    pub tabs: Vec<ChzTab>,
    pub current_tab: usize,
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

        let default_callback: ApprovalCallback = Arc::new(|tab, action_desc| {
            if tab.mode.auto_approve() {
                None
            } else {
                Some(format!(
                    "Tab mode [{}] requests approval for:\n{action_desc}",
                    tab.mode.label()
                ))
            }
        });

        Self {
            client,
            config,
            tabs: Vec::new(),
            current_tab: 0,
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

    fn current_tab_mut(&mut self) -> Option<&mut ChzTab> {
        self.tabs.get_mut(self.current_tab)
    }

    fn current_tab_ref(&self) -> Option<&ChzTab> {
        self.tabs.get(self.current_tab)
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
        let Some(tab) = self.current_tab_ref() else {
            return Ok(());
        };
        let now = OffsetDateTime::now_utc();
        let title = if chat_name.trim().is_empty() {
            format!("Chat {}", generate_short_id())
        } else {
            chat_name.trim().to_string()
        };

        let entry = ChatEntry {
            chat_id: generate_short_id(),
            meta: ChatMetadata {
                title,
                creation_date: now,
                last_message_date: now,
                messages: tab.messages.clone(),
                tool_allowlist: None,
                tool_blocklist: None,
            },
        };

        self.client.create_chat(entry).await?;
        if let Some(t) = self.current_tab_mut() {
            t.dirty = false;
        }
        self.status_line = "Chat saved.".to_string();
        Ok(())
    }

    /// Loads a model returning a plain `String` session name; sends `serde_json::Value::Null`
    /// when `custom_system_prompt` is `None` so the backend uses the model's default context.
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

        let tab = ChzTab::create_tab(
            &self.client,
            session_id.clone(),
            self.is_chat_mode,
            mode,
            context,
        )
        .await?;
        self.active_model = Some(session_id);
        self.tabs.push(tab);
        self.current_tab = self.tabs.len() - 1;
        self.mode = AppMode::ChattingMode;
        self.status_line = format!(
            "Created [{}] tab; type prompt and press Enter.",
            mode.label()
        );
        Ok(())
    }

    async fn switch_to_tab(&mut self, index: usize) -> Result<()> {
        if index < self.tabs.len() {
            self.current_tab = index;
            if let Some(tab) = self.current_tab_ref() {
                tab.load_tab(&self.client).await?;
            }
        }
        Ok(())
    }

    async fn request_close_tab(&mut self, index: usize) -> Result<()> {
        if index >= self.tabs.len() {
            return Ok(());
        }
        if self.tabs[index].dirty && !self.tabs[index].messages.is_empty() {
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
        if index >= self.tabs.len() {
            return Ok(());
        }
        let removed = self.tabs.remove(index);
        let path = self.temp_history_path(&removed.context_session_id);
        if let Ok(json) = serde_json::to_string_pretty(&removed.messages) {
            let _ = fs::write(path, json);
        }
        let _ = removed.delete_tab(&self.client).await;

        if self.tabs.is_empty() {
            self.current_tab = 0;
            if self.active_model.is_some() {
                self.open_no_tabs_selector();
            } else {
                self.open_model_selector().await?;
            }
        } else {
            if self.current_tab >= self.tabs.len() {
                self.current_tab = self.tabs.len() - 1;
            }
            self.switch_to_tab(self.current_tab).await?;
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

    fn record_assistant_reply(&mut self, tab_idx: usize, reply: String) {
        let history_snapshot = if let Some(t) = self.tabs.get_mut(tab_idx) {
            t.push_assistant_reply(reply);
            Some((t.context_session_id.clone(), t.messages.clone()))
        } else {
            None
        };

        if let Some((ctx_id, msgs)) = history_snapshot {
            let path = self.temp_history_path(&ctx_id);
            if let Ok(json) = serde_json::to_string_pretty(&msgs) {
                let _ = fs::write(path, json);
            }
        }
    }

    async fn submit_prompt(&mut self, prompt_text: String) -> Result<()> {
        let trimmed = prompt_text.trim().to_string();
        if trimmed.is_empty() || self.is_loading {
            return Ok(());
        }

        let tab_idx = self.current_tab;
        if self.tabs.get(tab_idx).is_none() {
            return Ok(());
        }

        if let Some(tab) = self.tabs.get_mut(tab_idx) {
            tab.load_tab(&self.client).await?;
            tab.messages.push(ChatMessage {
                role: "user".to_string(),
                message: prompt_text.clone(),
            });
            tab.dirty = true;
        }

        let prompt = Prompt {
            role: "user".to_string(),
            message: trimmed.clone(),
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

        let mut event = first_event?;

        loop {
            match event {
                ReceivedEvent::Regular(types_val) => {
                    let reply = Self::decode_reply(types_val)?;
                    self.record_assistant_reply(tab_idx, reply);
                    break;
                }
                ReceivedEvent::Stream(stream_id) => {
                    let types_val = self.client.convert_stream_to_regular(stream_id).await?;
                    let reply = Self::decode_reply(types_val)?;
                    self.record_assistant_reply(tab_idx, reply);
                    break;
                }
                ReceivedEvent::Approval { id, message } => {
                    let callback_result = self
                        .tabs
                        .get(tab_idx)
                        .and_then(|tab| (self.approval_callback)(tab, &message));

                    match callback_result {
                        Some(popup_msg) => {
                            self.popup = Some(PopupState::Approval {
                                title: " Approval Required ".to_string(),
                                message: popup_msg,
                                pending_prompt: Some(trimmed),
                                approval_id: Some(id),
                            });
                            break;
                        }
                        None => {
                            self.client.approve(id).await?;
                            event = self.client.receive_event(id).await?;
                        }
                    }
                }
            }
        }

        Ok(())
    }

    async fn continue_after_approval(&mut self, approval_id: u64) -> Result<()> {
        let tab_idx = self.current_tab;
        let mut event = self.client.receive_event(approval_id).await?;

        loop {
            match event {
                ReceivedEvent::Regular(types_val) => {
                    let reply = Self::decode_reply(types_val)?;
                    self.record_assistant_reply(tab_idx, reply);
                    break;
                }
                ReceivedEvent::Stream(stream_id) => {
                    let types_val = self.client.convert_stream_to_regular(stream_id).await?;
                    let reply = Self::decode_reply(types_val)?;
                    self.record_assistant_reply(tab_idx, reply);
                    break;
                }
                ReceivedEvent::Approval { id, message } => {
                    let callback_result = self
                        .tabs
                        .get(tab_idx)
                        .and_then(|tab| (self.approval_callback)(tab, &message));

                    match callback_result {
                        Some(popup_msg) => {
                            self.popup = Some(PopupState::Approval {
                                title: " Approval Required ".to_string(),
                                message: popup_msg,
                                pending_prompt: None,
                                approval_id: Some(id),
                            });
                            break;
                        }
                        None => {
                            self.client.approve(id).await?;
                            event = self.client.receive_event(id).await?;
                        }
                    }
                }
            }
        }

        Ok(())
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
                        if !self.tabs.is_empty() {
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
                    if self.tabs.iter().any(|t| t.dirty && !t.messages.is_empty()) {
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
                    if !self.tabs.is_empty() {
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
                    if !self.tabs.is_empty() {
                        let idx = self.current_tab;
                        self.request_close_tab(idx).await?;
                    }
                }
                (_, KeyCode::Tab) | (_, KeyCode::Right) => {
                    if !self.tabs.is_empty() {
                        let next = (self.current_tab + 1) % self.tabs.len();
                        self.switch_to_tab(next).await?;
                    }
                }
                (_, KeyCode::BackTab) | (_, KeyCode::Left) => {
                    if !self.tabs.is_empty() {
                        let prev = if self.current_tab == 0 {
                            self.tabs.len() - 1
                        } else {
                            self.current_tab - 1
                        };
                        self.switch_to_tab(prev).await?;
                    }
                }
                (_, KeyCode::Up) => {
                    if let Some(tab) = self.current_tab_mut() {
                        tab.scroll_offset = tab.scroll_offset.saturating_sub(3);
                    }
                }
                (_, KeyCode::Down) => {
                    if let Some(tab) = self.current_tab_mut() {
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
                    if let Some(tab) = self.current_tab_mut() {
                        tab.scroll_offset = tab.scroll_offset.saturating_sub(8);
                    }
                }
                (_, KeyCode::PageDown) => {
                    if let Some(tab) = self.current_tab_mut() {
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
                if let Some(tab) = self.current_tab_mut() {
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

                let tab_titles: Vec<Line> = if self.tabs.is_empty() {
                    vec![Line::from(" (no tabs) ")]
                } else {
                    self.tabs
                        .iter()
                        .map(|t| {
                            let dirty_mark = if t.dirty { "*" } else { "" };
                            Line::from(format!(" {}{} ", t.title(), dirty_mark))
                        })
                        .collect()
                };
                let selected_tab = if self.tabs.is_empty() {
                    0
                } else {
                    self.current_tab
                };

                let app_mode_str = match self.mode {
                    AppMode::CommandMode => "CommandMode",
                    AppMode::ChattingMode => "ChattingMode",
                    AppMode::Selector(..) => "Selector",
                };

                let (history_text, block_title, scroll) =
                    if let Some(tab) = self.tabs.get(self.current_tab) {
                        let mut out = String::new();
                        for msg in &tab.messages {
                            out.push_str(&format!("[{}]: {}\n\n", msg.role, msg.message));
                        }
                        (
                            out,
                            format!(" Read | {app_mode_str} | {} ", self.status_line),
                            tab.scroll_offset,
                        )
                    } else {
                        (
                            "No active tab. Press 'n' in CommandMode to create a tab.".to_string(),
                            format!(" Read | {app_mode_str} | {} ", self.status_line),
                            0,
                        )
                    };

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
