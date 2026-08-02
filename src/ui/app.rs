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
use serde::Deserialize;

#[derive(Clone, Debug)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

#[derive(Deserialize)]
pub struct ChatListItem {
    pub chat_id: String,
    pub title: String,
}

/// Helper to parse model lists (Vec<String>)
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

/// Helper to parse chat lists into formatted "id: title" strings
fn parse_chat_list(response: Types) -> Vec<String> {
    match response {
        Types::Message(msg) => msg.lines().map(|s| s.to_string()).collect(),
        Types::Custom(val) => {
            // Try parsing Vec<ChatListItem> and format as "id: title"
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
    /// Checks for running sessions. If present, prompts the user to either pick one or start fresh.
    pub async fn initialize(&mut self) -> Result<()> {
        // 1. Fetch active running sessions from backend
        let sessions_payload = self
            .client
            .send_request("llama-cpp", "get_sessions", Types::Trigger)
            .await?;

        let active_sessions = parse_model_list(sessions_payload);

        // 2. If active sessions exist, insert "New Session" as the first choice
        if !active_sessions.is_empty() {
            let mut options = vec!["+ Start New Session".to_string()];
            options.extend(active_sessions);

            self.state = AppState::SelectingSession(SelectorState::new(
                " Select Active Session ".into(),
                options,
            ));
            return Ok(());
        }

        // 3. Fall back to model selection if no sessions exist
        self.start_model_selection().await
    }

    /// Helper to trigger model selection or move to chat selection if model is provided
    async fn start_model_selection(&mut self) -> Result<()> {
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
            self.state = AppState::SelectingChat(SelectorState::new(
                " Select Chat to Resume ".into(),
                chats,
            ));
            return Ok(());
        }

        if let Some(chat) = &self.selected_chat {
            self.client.load_chat(chat).await?;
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
                            // Run traditional flow (model -> chat select)
                            self.start_model_selection().await?;
                        } else {
                            // Load existing session state directly
                            self.client
                                .send_request(
                                    "llama-cpp",
                                    "load_session",
                                    Types::Message(choice.clone()),
                                )
                                .await?;

                            self.selected_model = Some(choice);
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
                        self.selected_model = Some(model.clone());
                        self.client.prepare_model(&model).await?;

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
                        } else {
                            if let Some(chat) = &self.selected_chat {
                                self.client.load_chat(chat).await?;
                            }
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

                        self.selected_chat = Some(chat_id.clone());
                        self.client.load_chat(&chat_id).await?;
                    }
                    self.state = AppState::Chatting;
                    self.client
                        .send_request("llama-cpp", "toggle_chat_mode", Types::Trigger)
                        .await?;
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
