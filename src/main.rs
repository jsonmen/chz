mod ipc;
mod ui;

use anyhow::Result;
use chryzantema_types::Types;
use clap::{Parser, Subcommand};
use ipc::IpcClient;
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
    let socket_path = chryzantema_config::get_socket_path()?;
    let cli = Cli::parse();
    let client = IpcClient::new(&socket_path);

    match cli.command {
        Commands::Ask { query, model } => {
            if let Some(question) = query {
                // Direct CLI query to stdout
                if let Some(m) = model {
                    client.prepare_model(&m).await?;
                }
                let payload = Types::ChatMessage {
                    role: "user".to_string(),
                    message: question,
                };
                let response = client.send_request("llama-cpp", "ask", payload).await?;

                match response {
                    Types::Message(msg) => println!("{msg}"),
                    Types::ChatMessage { message, .. } => println!("{message}"),
                    Types::ErrorMessage(e) => eprintln!("❌ Error: {e}"),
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
