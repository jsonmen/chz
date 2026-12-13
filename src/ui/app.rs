use crate::ipc::IpcClient;
use crate::ui::selector::SelectorState;
use anyhow::Result;
use chrono::Utc;
use chryzantema_types::Types;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Style},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Serialize, Deserialize)]
struct CreateChatPayload {
    chat_id: String,
    meta: ChatMeta,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub message: String,
}

#[derive(Serialize, Deserialize)]
pub struct ChatMeta {
    pub title: String,
    pub creation_date: String,
    pub last_message_date: String,
    pub messages: Vec<ChatMessage>,
}
#[derive(Deserialize)]
pub struct ChatListItem {
    pub chat_id: String,
    pub title: String,
}

fn parse_model_list(response: Types) -> Vec<String> {
    match response {
        Types::Value(serde_json::Value::String(msg)) => {
            msg.lines().map(|s| s.to_string()).collect()
        }
        Types::Value(val) => serde_json::from_value::<Vec<String>>(val).unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn parse_chat_list(response: Types) -> Vec<String> {
    match response {
        Types::Value(serde_json::Value::String(msg)) => {
            msg.lines().map(|s| s.to_string()).collect()
        }
        Types::Value(val) => {
            if let Ok(items) = serde_json::from_value::<Vec<ChatListItem>>(val) {
                items
                    .into_iter()
                    .map(|item| format!("{}: {}", item.chat_id, item.title))
                    .collect()
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}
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

pub enum AppState {
    SelectingSession(SelectorState),
    SelectingModel(SelectorState),
    SelectingChat(SelectorState),
    Chatting,
}

pub struct App {
    pub client: IpcClient,
    pub is_chat_mode: bool,
    pub state: AppState,
    pub messages: Vec<ChatMessage>,
    pub input_buffer: String,
    pub is_loading: bool,
    pub selected_model: Option<String>,
    pub selected_chat: Option<String>,
    pub scroll_offset: u16,
    pub show_prompt: bool,
    pub prompt_input_buffer: String,
}

impl App {
    pub fn new(
        client: IpcClient,
        is_chat_mode: bool,
        model: Option<String>,
        chat: Option<String>,
    ) -> Self {
        Self {
            client,
            is_chat_mode,
            state: AppState::Chatting,
            messages: Vec::new(),
            input_buffer: String::new(),
            is_loading: false,
            selected_model: model,
            selected_chat: chat,
            scroll_offset: 0,
            show_prompt: false,
            prompt_input_buffer: String::new(),
        }
    }

    fn temp_history_path(&self, session_id: &str) -> PathBuf {
        let clean_id = session_id.replace(['/', '\\', ':', ' '], "_");
        std::env::temp_dir().join(format!("chryzantema_session_{clean_id}.json"))
    }

    fn save_history_to_temp(&self) {
        let id_ref = if self.is_chat_mode {
            self.selected_chat.as_ref().or(self.selected_model.as_ref())
        } else {
            self.selected_model.as_ref()
        };

        if let Some(id) = id_ref {
            let path = self.temp_history_path(id);
            if let Ok(json) = serde_json::to_string_pretty(&self.messages) {
                tracing::info!(path = ?path, json = ?json, "Chat saved");
                let _ = fs::write(path, json);
            }
        }
    }

    fn load_history_from_temp(&mut self, session_id: &str) -> bool {
        let path = self.temp_history_path(session_id);
        if path.exists()
            && let Ok(data) = fs::read_to_string(path)
            && let Ok(msgs) = serde_json::from_str::<Vec<ChatMessage>>(&data)
        {
            self.messages = msgs;
            return true;
        }
        false
    }
    async fn save_chat(&self, chat_name: String) -> Result<()> {
        let now = Utc::now().to_rfc3339();

        let payload = CreateChatPayload {
            chat_id: generate_short_id(),
            meta: ChatMeta {
                title: chat_name,
                creation_date: now.clone(),
                last_message_date: now,
                messages: self.messages.clone(),
            },
        };
        let value = serde_json::to_value(&payload)?;

        tracing::info!(value = ?value, "Save Chat");
        self.client
            .send_request("chat_manager", "create_chat", Types::Value(value))
            .await?;
        Ok(())
    }

    /// Synchronizes history from backend or temp storage, and restores backend context
    async fn sync_and_load_chat_history(&mut self, chat_id: &str) -> Result<()> {
        let chat_meta = self
            .client
            .send_request(
                "chat_manager",
                "get_chat",
                Types::Value(serde_json::Value::String(chat_id.to_string())),
            )
            .await?;
        if let Types::Value(val) = &chat_meta
            && let Ok(meta) = ChatMeta::deserialize(val)
        {
            self.messages = meta.messages;
        }

        tracing::info!(chat_meta = ?chat_meta, "Load chat");
        self.client
            .send_request("llama-cpp", "load_chat", chat_meta)
            .await?;

        Ok(())
    }

    pub async fn initialize(&mut self) -> Result<()> {
        let sessions_payload = self
            .client
            .send_request("llama-cpp", "get_sessions", Types::Trigger)
            .await?;

        let active_sessions = parse_model_list(sessions_payload);

        if !active_sessions.is_empty() {
            let mut options = vec!["+ Start New Session".to_string()];
            options.extend(active_sessions);

            self.state = AppState::SelectingSession(SelectorState::new(
                " Select Active Session ".into(),
                options,
            ));
            return Ok(());
        }

        self.start_model_selection().await
    }

    async fn start_model_selection(&mut self) -> Result<()> {
        self.messages.clear();
        self.selected_chat = None;

        if self.selected_model.is_none() {
            let models_type = self
                .client
                .send_request("model_manager", "list_models", Types::Trigger)
                .await?;
            let models = parse_model_list(models_type);
            self.state =
                AppState::SelectingModel(SelectorState::new(" Select Model ".into(), models));
            return Ok(());
        }

        self.client
            .prepare_model(self.selected_model.as_ref().unwrap())
            .await?;

        if self.is_chat_mode && self.selected_chat.is_none() {
            let chats_type = self
                .client
                .send_request("chat_manager", "list_chats", Types::Trigger)
                .await?;
            let chats = parse_chat_list(chats_type);
            let mut options = vec!["+ Start New Chat".to_string()];
            options.extend(chats);
            self.state = AppState::SelectingChat(SelectorState::new(
                " Select Chat to Resume ".into(),
                options,
            ));
            return Ok(());
        }

        self.state = AppState::Chatting;
        Ok(())
    }

    pub async fn handle_key_event(&mut self, key: KeyEvent) -> Result<bool> {
        match &mut self.state {
            AppState::SelectingSession(selector) => match key.code {
                KeyCode::Up => selector.previous(),
                KeyCode::Down => selector.next(),
                KeyCode::Enter => {
                    if let Some(choice) = selector.selected() {
                        if choice == "+ Start New Session" {
                            self.selected_model = None;
                            self.selected_chat = None;
                            self.messages.clear();
                            self.start_model_selection().await?;
                        } else {
                            self.messages.clear();
                            self.selected_chat = None;
                            self.selected_model = Some(choice.clone());

                            // Load existing backend session state file
                            self.client
                                .send_request(
                                    "llama-cpp",
                                    "load_session",
                                    Types::Value(serde_json::Value::String(choice.clone())),
                                )
                                .await?;

                            let chat_mode_event = if self.is_chat_mode {
                                "enable_chat_mode"
                            } else {
                                "disable_chat_mode"
                            };
                            self.client
                                .send_request("llama-cpp", chat_mode_event, Types::Trigger)
                                .await?;

                            // Load UI history
                            if !self.load_history_from_temp(&choice) {
                                self.messages.clear();
                            }
                            tracing::info!(messages = ?self.messages, "History loaded");

                            self.state = AppState::Chatting;
                        }
                    }
                }
                KeyCode::Esc => return Ok(true),
                _ => {}
            },

            AppState::SelectingModel(selector) => match key.code {
                KeyCode::Up => selector.previous(),
                KeyCode::Down => selector.next(),
                KeyCode::Enter => {
                    if let Some(model) = selector.selected() {
                        self.messages.clear();
                        self.selected_chat = None;
                        self.selected_model = Some(model.clone());

                        self.client.prepare_model(&model).await?;

                        let chat_mode_event = if self.is_chat_mode {
                            "enable_chat_mode"
                        } else {
                            "disable_chat_mode"
                        };
                        self.client
                            .send_request("llama-cpp", chat_mode_event, Types::Trigger)
                            .await?;

                        if self.is_chat_mode {
                            let chats_type = self
                                .client
                                .send_request("chat_manager", "list_chats", Types::Trigger)
                                .await?;
                            let chats = parse_chat_list(chats_type);
                            let mut options = vec!["+ Start New Chat".to_string()];
                            options.extend(chats);
                            self.state = AppState::SelectingChat(SelectorState::new(
                                " Select Chat to Resume ".into(),
                                options,
                            ));
                        } else {
                            self.state = AppState::Chatting;
                        }
                    }
                }
                KeyCode::Esc => return Ok(true),
                _ => {}
            },

            AppState::SelectingChat(selector) => match key.code {
                KeyCode::Up => selector.previous(),
                KeyCode::Down => selector.next(),
                KeyCode::Enter => {
                    if let Some(selected_display_string) = selector.selected() {
                        let chat_mode_event = if self.is_chat_mode {
                            "enable_chat_mode"
                        } else {
                            "disable_chat_mode"
                        };
                        self.client
                            .send_request("llama-cpp", chat_mode_event, Types::Trigger)
                            .await?;
                        if selected_display_string != "+ Start New Chat" {
                            let chat_id = selected_display_string
                                .split_once(':')
                                .map(|(id, _)| id.trim())
                                .unwrap_or(&selected_display_string)
                                .to_string();

                            self.messages.clear();
                            self.selected_chat = Some(chat_id.clone());
                            self.sync_and_load_chat_history(&chat_id).await?;
                        }
                    }
                    self.state = AppState::Chatting;
                }
                KeyCode::Esc => return Ok(true),
                _ => {}
            },

            AppState::Chatting => match (key.modifiers, key.code) {
                (KeyModifiers::CONTROL, KeyCode::Char('s')) => {
                    self.show_prompt = true;
                }
                (_, KeyCode::Char(c)) => {
                    if self.show_prompt {
                        self.prompt_input_buffer.push(c)
                    } else {
                        self.input_buffer.push(c)
                    }
                }
                (_, KeyCode::Backspace) => {
                    if self.show_prompt {
                        self.prompt_input_buffer.pop();
                    } else {
                        self.input_buffer.pop();
                    }
                }
                (_, KeyCode::Enter) => {
                    if self.show_prompt {
                        let chat_name = self.prompt_input_buffer.drain(..).collect::<String>();
                        self.save_chat(chat_name).await?;
                        self.show_prompt = false;
                    } else if !self.input_buffer.trim().is_empty() && !self.is_loading {
                        let user_prompt = self.input_buffer.drain(..).collect::<String>();
                        self.messages.push(ChatMessage {
                            role: "user".to_string(),
                            message: user_prompt.clone(),
                        });

                        let payload =
                            Types::Value(serde_json::to_value(chryzantema_proto::Prompt {
                                role: "user".to_string(),
                                message: user_prompt,
                                stream: false,
                            })?);

                        let res = self
                            .client
                            .send_request("llama-cpp", "ask", payload)
                            .await?;

                        match res {
                            Types::Value(serde_json::Value::String(msg)) => {
                                self.messages.push(ChatMessage {
                                    role: "assistant".to_string(),
                                    message: msg,
                                });
                            }
                            _ => anyhow::bail!("Incorrect datatype received from ask event"),
                        }
                    }
                }
                (_, KeyCode::Up) => {
                    self.scroll_offset = self.scroll_offset.saturating_sub(5);
                }
                (_, KeyCode::Down) => {
                    self.scroll_offset = self.scroll_offset.saturating_add(5);
                }
                (_, KeyCode::Esc) => {
                    self.save_history_to_temp();
                    return Ok(true);
                }
                _ => {}
            },
        }
        Ok(false)
    }

    pub fn render(&mut self, f: &mut Frame) {
        let size = f.area();

        match &mut self.state {
            AppState::SelectingSession(s) => s.render(f, size),
            AppState::SelectingModel(s) => s.render(f, size),
            AppState::SelectingChat(s) => s.render(f, size),
            AppState::Chatting => {
                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Min(3), Constraint::Length(3)].as_ref())
                    .split(size);

                let mut formatted_history = String::new();
                for msg in &self.messages {
                    formatted_history.push_str(&format!("[{}]: {}\n\n", msg.role, msg.message));
                }

                let mode_label = if self.is_chat_mode {
                    "CHAT (Context Active)"
                } else {
                    "ASK (Stateless)"
                };
                let history_p = Paragraph::new(formatted_history)
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .title(format!(" Messages - {mode_label} ")),
                    )
                    .wrap(Wrap { trim: true })
                    .scroll((self.scroll_offset, 0));

                f.render_widget(history_p, chunks[0]);

                let input_p = Paragraph::new(self.input_buffer.as_str())
                    .style(Style::default().fg(Color::Yellow))
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .title(" Input (Enter to send, Esc to exit) "),
                    );

                f.render_widget(input_p, chunks[1]);

                if self.show_prompt {
                    let area = centered_rect(50, 10, f.area());

                    f.render_widget(Clear, area);
                    let input_widget = Paragraph::new(self.prompt_input_buffer.as_str())
                        .style(Style::default().fg(Color::Yellow))
                        .block(Block::default().borders(Borders::ALL).title("Chat name"));

                    f.render_widget(input_widget, area);
                }
            }
        }
    }
}
