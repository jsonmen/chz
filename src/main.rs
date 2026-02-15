use chryzantema_pm::{initialize_cli, initialize_system};
use chryzantema_sdk::{Types, receive_event, send_event};
use ratatui::backend::TestBackend;
use ratatui::{prelude::*, widgets::*};
use tokio::net::UnixStream;

pub fn print_framed_markdown(md_text: &str) {
    let width = 80;
    let md_lines = tui_markdown::from_str(md_text);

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

    let mut cmd = clap::Command::new("chz")
        .version("0.1.0")
        .subcommand_required(true);

    for handler in cm.handlers.values() {
        cmd = cmd.subcommand(handler.build_command());
    }

    let matches = cmd.get_matches();

    let (subcommand_name, sub_matches) = matches.subcommand().unwrap();
    let petal = cm
        .handlers
        .get(subcommand_name)
        .ok_or_else(|| anyhow::anyhow!("Petal not found"))?;

    let event_to_send = petal
        .handle_matches(sub_matches)
        .ok_or_else(|| anyhow::anyhow!("Failed to parse arguments"))?;

    if let Ok(mut stream) = UnixStream::connect("/tmp/chryzantema.sock").await {
        let (mut reader, mut writer) = stream.split();

        send_event(&mut writer, &event_to_send).await?;

        let response_event = receive_event(&mut reader).await?;
        match response_event.payload {
            Types::Message(response) => print_framed_markdown(&response),
            Types::ErrorMessage(e) => eprintln!("Error: {}", e),
        }
    }

    Ok(())
}
