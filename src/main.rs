pub mod config;
mod ui;

use anyhow::Result;
use chryzantema_config::{ClientConfig, get_config, get_default_config_path};
use chryzantema_hdk::{Client, ModelManagerExt, ReceivedEvent};
use clap::{Parser, Subcommand};
use config::ChzConfig;
use std::io::{self, Write};
use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};
use ui::{app::App, run_tui};

pub const APP_NAME: &str = "chz";
pub const LOG_FILE: &str = "chz.log";
pub const CONFIG_FILE: &str = "chz.toml";
pub const CONFIG_PREFIX: &str = "CHZ";

#[derive(Parser)]
#[command(name = "chz", author, version, about = "Chryzantema CLI Client")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Send query or open stateless chat interface
    Ask {
        /// Optional prompt. If omitted, launches TUI
        query: Option<String>,
        #[arg(short, long)]
        model: Option<String>,
        #[arg(short, long)]
        reasoning_effort: String,
    },
    /// Launch stateful TUI chat with context window retention
    Chat {
        #[arg(short, long)]
        model: Option<String>,
        #[arg(short, long)]
        chat: Option<String>,
    },
}

fn prompt_cli_approval(message: &str) -> Result<bool> {
    eprint!("\nApproval required:\n{message}\nApprove? [y/N]: ");
    io::stderr().flush()?;

    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    let trimmed = input.trim().to_ascii_lowercase();
    Ok(trimmed == "y" || trimmed == "yes")
}

#[tokio::main]
async fn main() -> Result<()> {
    let proj_dirs = directories::ProjectDirs::from("com", "jsonmen", APP_NAME)
        .ok_or(anyhow::anyhow!("Unable to get project dirs"))?;
    let mut logging_dir = std::env::temp_dir();
    logging_dir.push(APP_NAME);
    let file_appender = tracing_appender::rolling::daily(logging_dir, LOG_FILE);
    let (non_blocking, _guard) = tracing_appender::non_blocking(file_appender);

    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with(fmt::layer().with_writer(non_blocking).with_ansi(false))
        .init();

    let server_config_path = get_default_config_path()?;
    let server_config = get_config(server_config_path, "CHRYZANTEMA")?;

    let client_config_path = proj_dirs.config_dir().join(CONFIG_FILE);
    let client_config = ClientConfig::from_file(client_config_path, CONFIG_PREFIX)?;
    let chz_config = ChzConfig::from_client_config(client_config.clone());
    let mut client = Client::new(APP_NAME, client_config)?;
    client.connect(server_config.server.socket_path).await?;
    client
        .ensure_installed(vec![
            "model_manager".to_string(),
            "chat_manager".to_string(),
        ])
        .await?;

    let cli = Cli::parse();

    match cli.command {
        Commands::Ask {
            query,
            model,
            reasoning_effort,
        } => {
            if let Some(question) = query {
                if let Some(ref m) = model {
                    client.get_and_load_model(m).await?;
                }

                let payload = chryzantema_proto::Prompt {
                    role: "user".to_string(),
                    message: question,
                    reasoning_effort,
                    stream: false,
                };

                let mut event = client
                    .send_and_receive_event(
                        &chz_config.client.default_inference,
                        "ask",
                        chryzantema_types::Types::Value(serde_json::to_value(payload)?),
                    )
                    .await?;

                let response: String = loop {
                    match event {
                        ReceivedEvent::Regular(types_val) => {
                            break App::decode_reply(types_val)?;
                        }
                        ReceivedEvent::Stream(stream_id) => {
                            let types_val = client.convert_stream_to_regular(stream_id).await?;
                            break App::decode_reply(types_val)?;
                        }
                        ReceivedEvent::Approval { id, message } => {
                            if prompt_cli_approval(&message)? {
                                client.approve(id).await?;
                            } else {
                                client.reject(id).await?;
                            }
                            event = client.receive_event(id).await?;
                        }
                    }
                };

                println!("{response}");
            } else {
                let app = App::new(client, chz_config, false, model, None);
                run_tui(app).await?;
            }
        }
        Commands::Chat { model, chat } => {
            let app = App::new(client, chz_config, true, model, chat);
            run_tui(app).await?;
        }
    }

    Ok(())
}
