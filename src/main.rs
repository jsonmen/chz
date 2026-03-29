use chryzantema_pm::{initialize_cli, initialize_system};
use chryzantema_sdk::{Event, Types, receive_event, send_event};
use ratatui::{prelude::*, crossterm};
use std::sync::Arc;
use tokio::net::UnixStream;
use tokio::sync::Mutex;
use textwrap::{wrap, Options};

/// Renders Markdown into a virtual Ratatui buffer and prints it to the terminal.
/// Uses TestBackend to draw frames without taking over the whole screen.
pub fn print_response_box(text: &str) {
    let margin = 4;
    let terminal_width = (crossterm::terminal::size().map(|(w, _)| w).unwrap_or(80) - margin) as usize;
    let inner_width = terminal_width.saturating_sub(margin.into());

    // 1. Wrap the text to fit the terminal
    let options = Options::new(inner_width)
        .break_words(true);
    let lines = wrap(text.trim(), &options);

    // 2. Draw Top Border
    let top_border = format!("╭{}╮", "─".repeat(inner_width + 2));
    println!("{}", top_border.green());

    // 3. Print Content Lines
    for line in lines {
        // Calculate padding to keep the right border aligned
        let padding = " ".repeat(inner_width.saturating_sub(line.len()));
        println!("{} {} {} {}", "│".green(), line, padding, "│".green());
    }

    // 4. Draw Bottom Border
    let bottom_border = format!("╰{}╯", "─".repeat(inner_width + 2));
    println!("{}", bottom_border.green());
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cm = initialize_cli();

    // Setup the main CLI command
    let mut cmd = clap::Command::new("chz")
        .version("0.1.0")
        .subcommand_required(true);

    // Register system subcommands
    cmd = cmd.subcommand(clap::Command::new("serve").about("Start the chryzantema core"));

    // Dynamically add subcommands from registered petals
    for handler in cm.handlers.values() {
        cmd = cmd.subcommand(handler.build_command());
    }

    let matches = cmd.get_matches();

    match matches.subcommand() {
        // Start the server core
        Some(("serve", _)) => {
            let socket_path = "/tmp/chryzantema.sock";

            // Share the petal manager using Arc/Mutex for thread safety
            let pm = Arc::new(Mutex::new(initialize_system()));

            println!("--- Chryzantema Core Starting ---");
            chryzantema_core::run_server(socket_path, pm).await?;
        }

        // Delegate command handling to the specific petal
        Some((sub_name, sub_matches)) => {
            let petal = cm
                .handlers
                .get(sub_name)
                .ok_or_else(|| anyhow::anyhow!("Petal '{}' not found", sub_name))?;

            // Convert CLI arguments into a system Event
            let event = petal
                .handle_matches(sub_matches)
                .ok_or_else(|| anyhow::anyhow!("Invalid arguments for petal '{}'", sub_name))?;

            handle_socket_communication(event).await?;
        }

        _ => unreachable!("Clap ensures a subcommand is present"),
    }

    Ok(())
}

/// Manages the connection to the Unix socket and processes the exchange
async fn handle_socket_communication(event: Event) -> anyhow::Result<()> {
    let mut stream = UnixStream::connect("/tmp/chryzantema.sock").await?;
    let (mut reader, mut writer) = stream.split();

    // Send request to the core
    send_event(&mut writer, &event).await?;

    // Wait for and process the response
    let response_event = receive_event(&mut reader).await?;

    match response_event.payload {
        Types::Message(response) => print_response_box(&response),
        Types::ErrorMessage(e) => eprintln!("Error from petal: {}", e),
    }
    Ok(())
}
