use chryzantema_pm::{initialize_cli, initialize_system};
use chryzantema_sdk::{Event, Types, receive_event, send_event};
use ratatui::backend::TestBackend;
use ratatui::{prelude::*, widgets::*};
use std::sync::Arc;
use tokio::net::UnixStream;
use tokio::sync::Mutex;

/// Renders Markdown into a virtual Ratatui buffer and prints it to the terminal.
/// Uses TestBackend to draw frames without taking over the whole screen.
pub fn print_framed_markdown(md_text: &str) {
    let width = 80;
    let md_lines = tui_markdown::from_str(md_text);

    // Calculate dynamic height based on text length
    let height = (md_text.len() / width as usize) + 5;

    let backend = TestBackend::new(width, height as u16);
    let mut terminal = Terminal::new(backend).unwrap();

    terminal
        .draw(|f| {
            let area = f.area();
            let block = Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(Color::Green))
                .title(" Response ");

            let paragraph = Paragraph::new(md_lines)
                .block(block)
                .wrap(Wrap { trim: true });

            f.render_widget(paragraph, area);
        })
        .unwrap();

    // Extract rendered characters from the buffer and print to stdout
    let buffer = terminal.backend().buffer();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            let cell = &buffer[(x, y)];
            print!("{}", cell.symbol());
        }
        println!();
    }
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
        Types::Message(response) => print_framed_markdown(&response),
        Types::ErrorMessage(e) => eprintln!("Error from petal: {}", e),
    }
    Ok(())
}
