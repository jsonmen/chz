mod ipc;
mod ui;

use anyhow::Result;
use chryzantema_types::Types;
use clap::{Parser, Subcommand};
use ipc::IpcClient;
use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};
use ui::{app::App, run_tui};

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
    let mut logging_dir = std::env::temp_dir();
    logging_dir.push("chz");
    let file_appender = tracing_appender::rolling::daily(logging_dir, "chz.log");
    let (non_blocking, _guard) = tracing_appender::non_blocking(file_appender);

    // 2. Set up a Subscriber with a log filter and the file writer layer
    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with(
            fmt::layer().with_writer(non_blocking).with_ansi(false), // Disable ANSI color codes in file output
        )
        .init();
    let config_path = chryzantema_config::get_default_config_path()?;
    let config = chryzantema_config::get_config(config_path, "CHRYZANTEMA")?;
    let cli = Cli::parse();
    let client = IpcClient::new(&config.server.socket_path);

    match cli.command {
        Commands::Ask { query, model } => {
            if let Some(question) = query {
                // Direct CLI query to stdout
                if let Some(m) = model {
                    client.prepare_model(&m).await?;
                }
                let payload = Types::Value(serde_json::to_value(chryzantema_proto::Prompt {
                    role: "user".to_string(),
                    message: question,
                    stream: false,
                })?);
                let response = client.send_request("llama-cpp", "ask", payload).await?;

                match response {
                    Types::Value(serde_json::Value::String(msg)) => println!("{msg}"),
                    Types::Error(e) => eprintln!("❌ Error: {e}"),
                    _ => println!("{:?}", response),
                }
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
