use clap::{Parser, Subcommand};
use tokio::net::{UnixStream};
use chryzantema_sdk::{Types, Event, send_event, receive_event};

#[derive(Parser, Debug)]
#[command(name="chz", version="0.1.0")]
struct Chz {
    #[command(subcommand)]
    command: Commands,    
}
#[derive(Subcommand, Debug)]
enum Commands {
     Ollama {
        prompt: String,
     }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    if let Ok(mut stream) = UnixStream::connect("/tmp/chryzantema.sock").await { 
        let (mut reader, mut writer) = stream.split();
        let cli = Chz::parse();
        match cli.command {
            Commands::Ollama { prompt } => {
                let event = Event {
                    petal_name: String::from("ollama"),
                    event_name: String::from("get_response"),
                    payload: Types::Message(prompt),
                };
                send_event(&mut writer, &event).await?; 
                let event = receive_event(&mut reader).await?;
                match event.payload {
                    Types::Message(response) => {
                        println!("{}", response)
                    },
                    Types::ErrorMessage(e) => {eprintln!("{}", e)}
                }
            }
        }
    }
    Ok(())
}

