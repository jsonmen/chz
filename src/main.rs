mod ui;

use anyhow::Result;
use chryzantema_config::{ClientConfig, get_config, get_default_config_path};
use chryzantema_hdk::{Client, InferenceExt, ModelManagerExt};
use chryzantema_proto::Prompt;
use clap::{Parser, Subcommand};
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
    },
    /// Launch stateful TUI chat with context window retention
    Chat {
        #[arg(short, long)]
        model: Option<String>,
        #[arg(short, long)]
        chat: Option<String>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let proj_dirs = directories::ProjectDirs::from("com", "jsonmen", APP_NAME)
        .ok_or(anyhow::anyhow!("Unable to get project dirs"))?;
    // Setup Logs
    let mut logging_dir = std::env::temp_dir();
    logging_dir.push(APP_NAME);
    let file_appender = tracing_appender::rolling::daily(logging_dir, LOG_FILE);
    let (non_blocking, _guard) = tracing_appender::non_blocking(file_appender);

    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with(
            fmt::layer().with_writer(non_blocking).with_ansi(false), // Disable ANSI color codes in file output
        )
        .init();

    // Setup Server & Client Config + HDK Client
    let server_config_path = get_default_config_path()?;
    let server_config = get_config(server_config_path, "CHRYZANTEMA")?;

    let client_config_path = proj_dirs.config_dir().join(CONFIG_FILE);
    let client_config = ClientConfig::from_file(client_config_path, CONFIG_PREFIX)?;
    let mut client = Client::new(APP_NAME, client_config)?;
    client.connect(server_config.server.socket_path).await?;

    let cli = Cli::parse();

    match cli.command {
        Commands::Ask { query, model } => {
            if let Some(question) = query {
                // Direct CLI query to stdout
                if let Some(m) = model {
                    client.get_and_load_model(&m).await?;
                }
                let prompt = Prompt {
                    role: "user".to_string(),
                    message: question,
                    stream: false,
                };
                let response = client.ask(prompt).await?;

                println!("{:?}", response)
            } else {
                // Interactive Stateless TUI
                let app = App::new(client, false, model, None);
                run_tui(app).await?;
            }
        }
        Commands::Chat { model, chat } => {
            // Interactive Stateful TUI
            let app = App::new(client, true, model, chat);
            run_tui(app).await?;
        }
    }

    Ok(())
}
