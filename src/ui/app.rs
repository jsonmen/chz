use crate::ipc::IpcClient;
use crate::ui::selector::SelectorState;
use anyhow::Result;
use chryzantema_types::Types;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout},
    style::{Color, Style},
    widgets::{Block, Borders, Paragraph, Wrap},
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

#[derive(Deserialize)]
pub struct ChatListItem {
    pub chat_id: String,
    pub title: String,
}

fn parse_model_list(response: Types) -> Vec<String> {
    match response {
        Types::Message(msg) => msg.lines().map(|s| s.to_string()).collect(),
        Types::Custom(val) => {
            if let Ok(vec) = serde_json::from_value::<Vec<String>>(val) {
                vec
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

fn parse_chat_list(response: Types) -> Vec<String> {
    match response {
        Types::Message(msg) => msg.lines().map(|s| s.to_string()).collect(),
        Types::Custom(val) => {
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
                let _ = fs::write(path, json);
            }
        }
    }

    fn load_history_from_temp(&mut self, session_id: &str) -> bool {
        let path = self.temp_history_path(session_id);
        if path.exists() {
            if let Ok(data) = fs::read_to_string(path) {
                if let Ok(msgs) = serde_json::from_str::<Vec<ChatMessage>>(&data) {
                    self.messages = msgs;
                    return true;
                }
            }
        }
        false
    }

    /// Synchronizes history from backend or temp storage, and restores backend context
    async fn sync_and_load_chat_history(&mut self, chat_id: &str) -> Result<()> {
        let history_resp = self
            .client
            .send_request(
                "chat_manager",
                "get_history",
                Types::Message(chat_id.to_string()),
            )
            .await;

        let mut loaded = false;
        if let Ok(Types::Custom(val)) = history_resp {
            if let Ok(msgs) = serde_json::from_value::<Vec<ChatMessage>>(val) {
                self.messages = msgs;
                loaded = true;
            }
        }

        if !loaded {
            self.load_history_from_temp(chat_id);
        }

        // Re-inject history into backend llama-cpp context if chat mode is active
        if self.is_chat_mode && !self.messages.is_empty() {
            self.restore_backend_context().await?;
        }

        Ok(())
    }

    /// Sends loaded chat messages to `llama-cpp` so its KV cache has the active context
    async fn restore_backend_context(&mut self) -> Result<()> {
        if let Ok(json_history) = serde_json::to_value(&self.messages) {
            let _ = self
                .client
                .send_request("llama-cpp", "set_history", Types::Custom(json_history))
                .await;
        }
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

        let chat_mode_event = if self.is_chat_mode {
            "enable_chat_mode"
        } else {
            "disable_chat_mode"
        };
        self.client
            .send_request("llama-cpp", chat_mode_event, Types::Trigger)
            .await?;

        if self.is_chat_mode && self.selected_chat.is_none() {
            let chats_type = self
                .client
                .send_request("chat_manager", "list_chats", Types::Trigger)
                .await?;
            let chats = parse_chat_list(chats_type);
            self.state = AppState::SelectingChat(SelectorState::new(
                " Select Chat to Resume ".into(),
                chats,
            ));
            return Ok(());
        }

        if let Some(_chat) = &self.selected_chat.clone() {
            // self.client.load_chat(chat).await?;
            // self.sync_and_load_chat_history(chat).await?;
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
                                    Types::Message(choice.clone()),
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
                            self.state = AppState::SelectingChat(SelectorState::new(
                                " Select Chat to Resume ".into(),
                                chats,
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
                        let chat_id = selected_display_string
                            .split_once(':')
                            .map(|(id, _)| id.trim())
                            .unwrap_or(&selected_display_string)
                            .to_string();

                        self.messages.clear();
                        self.selected_chat = Some(chat_id.clone());

                        let chat_mode_event = if self.is_chat_mode {
                            "enable_chat_mode"
                        } else {
                            "disable_chat_mode"
                        };
                        self.client
                            .send_request("llama-cpp", chat_mode_event, Types::Trigger)
                            .await?;

                        // self.client.load_chat(&chat_id).await?;
                        // self.sync_and_load_chat_history(&chat_id).await?;
                    }
                    self.state = AppState::Chatting;
                }
                KeyCode::Esc => return Ok(true),
                _ => {}
            },

            AppState::Chatting => match key.code {
                KeyCode::Char(c) => self.input_buffer.push(c),
                KeyCode::Backspace => {
                    self.input_buffer.pop();
                }
                KeyCode::Enter => {
                    if !self.input_buffer.trim().is_empty() && !self.is_loading {
                        let user_prompt = self.input_buffer.drain(..).collect::<String>();
                        self.messages.push(ChatMessage {
                            role: "user".to_string(),
                            content: user_prompt.clone(),
                        });

                        self.is_loading = true;
                        let payload = Types::ChatMessage {
                            role: "user".to_string(),
                            message: user_prompt,
                        };

                        let res = self.client.send_request("llama-cpp", "ask", payload).await;
                        self.is_loading = false;

                        match res {
                            Ok(Types::Message(msg)) => {
                                self.messages.push(ChatMessage {
                                    role: "assistant".to_string(),
                                    content: msg,
                                });
                            }
                            Ok(Types::ChatMessage { role, message }) => {
                                self.messages.push(ChatMessage {
                                    role,
                                    content: message,
                                });
                            }
                            Err(e) => {
                                self.messages.push(ChatMessage {
                                    role: "system".to_string(),
                                    content: format!("Error: {e}"),
                                });
                            }
                            _ => {}
                        }

                        self.save_history_to_temp();
                    }
                }
                KeyCode::Up => {
                    self.scroll_offset = self.scroll_offset.saturating_sub(5);
                }
                KeyCode::Down => {
                    self.scroll_offset = self.scroll_offset.saturating_add(5);
                }
                KeyCode::Esc => return Ok(true),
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
                    formatted_history.push_str(&format!("[{}]: {}\n\n", msg.role, msg.content));
                }
                if self.is_loading {
                    formatted_history.push_str("⏳ Thinking...\n");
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
            }
        }
    }
}
