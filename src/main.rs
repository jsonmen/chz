mod petals;
use chryzantema_core::run_server;
use chryzantema_pm::{initialize_cli, initialize_system};
use chryzantema_proto::{Event, receive_event, send_event};
use chryzantema_types::Types;
use ratatui::{crossterm, prelude::*};
use std::sync::Arc;
use textwrap::{Options, wrap};
use tokio::net::UnixStream;

/// Renders Markdown into a virtual Ratatui buffer and prints it to the terminal.
/// Uses TestBackend to draw frames without taking over the whole screen.
pub fn print_response_box(text: &str) {
    let margin = 4;
    let terminal_width =
        (crossterm::terminal::size().map(|(w, _)| w).unwrap_or(80) - margin) as usize;
    let inner_width = terminal_width.saturating_sub(margin.into());

    // 1. Wrap the text to fit the terminal
    let options = Options::new(inner_width).break_words(true);
    let lines = wrap(text.trim(), &options);

    // 2. Draw Top Border
    let top_border = format!("╭{}╮", "─".repeat(inner_width + 2));
    println!("{}", top_border.green());

    // 3. Print Content Lines
    for line in lines {
        // Calculate padding to keep the right border aligned
        let padding = " ".repeat(inner_width.saturating_sub(line.len()) - 1);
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
    cmd = cm.add_subcommands(cmd);

    let matches = cmd.get_matches();

    match matches.subcommand() {
        Some(("serve", _)) => {
            let pm = initialize_system();
            run_server("/tmp/chryzantema.sock", Arc::new(pm)).await?;
        }
        Some((sub_name, sub_matches)) => {
            let event = cm.get_petal_event(sub_name, sub_matches)?;
            handle_socket_communication(event).await?;
        }
        None => unreachable!("Clap ensures a subcommand is present"),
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
        Types::Trigger => println!("Petal returned trigger"),
        Types::Message(response) => println!("{}", response),
        Types::ChatMessage { role: _, message } => println!("{}", message),
        Types::ErrorMessage(e) => eprintln!("Error from petal: {}", e),
        Types::Custom(response) => println!("{:?}", response),
    }
    Ok(())
}
