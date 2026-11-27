use std::io::{self, BufRead, Write};
use std::os::fd::AsFd;
use std::path::PathBuf;
use std::process::ExitCode;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use clap::Parser;
use nix::sys::termios::{LocalFlags, SetArg, tcgetattr, tcsetattr};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

use polkit_agentd::ipc::{DaemonMessage, DoneResult, UiMessage};

#[derive(Debug, Parser)]
#[command(version, about = "Reference terminal frontend for polkit-agentd")]
struct Args {
    /// UI socket. Defaults to POLKIT_AGENTD_SOCKET.
    #[arg(long, value_name = "PATH")]
    socket: Option<PathBuf>,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("polkit-agentd-ui-cli: {err}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let path = args
        .socket
        .or_else(|| std::env::var_os("POLKIT_AGENTD_SOCKET").map(PathBuf::from))
        .ok_or("POLKIT_AGENTD_SOCKET is not set and --socket was not given")?;

    let stream = UnixStream::connect(&path).await?;
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    send(
        &mut write_half,
        &UiMessage::Hello {
            version: 1,
            pid: Some(std::process::id()),
            mode: Some("per_request".to_owned()),
        },
    )
    .await?;

    let mut identity_selected = false;
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).await?;
        if read == 0 {
            return Ok(());
        }
        let message: DaemonMessage = serde_json::from_str(line.trim_end())?;
        match message {
            DaemonMessage::AuthRequest {
                id,
                action,
                details,
                caller,
                subject,
                identities,
                attempt,
                max_attempts,
                pending,
            } => {
                println!("Authentication required");
                println!("  action: {}", action.id);
                println!("  message: {}", action.message);
                println!("  attempt: {attempt}/{max_attempts}, pending: {pending}");
                for (key, value) in &details {
                    println!("  {key} = {value}");
                }
                if let Some(caller) = caller {
                    println!("  caller: pid {}, {:?}", caller.pid, caller.cmdline);
                }
                if let Some(subject) = subject {
                    println!("  subject: pid {}, {:?}", subject.pid, subject.cmdline);
                }

                let chosen = if identities.len() == 1 {
                    identities[0].clone()
                } else {
                    println!("Choose an identity:");
                    for (index, identity) in identities.iter().enumerate() {
                        println!(
                            "  [{}] uid {} ({})",
                            index + 1,
                            identity.uid,
                            identity.username.as_deref().unwrap_or("?")
                        );
                    }
                    let input = read_line("identity: ")?;
                    let index = input
                        .trim()
                        .parse::<usize>()
                        .ok()
                        .filter(|index| *index >= 1 && *index <= identities.len())
                        .unwrap_or(1);
                    identities[index - 1].clone()
                };
                identity_selected = true;
                send(
                    &mut write_half,
                    &UiMessage::SelectIdentity {
                        id,
                        uid: chosen.uid,
                    },
                )
                .await?;
            }
            DaemonMessage::Prompt {
                id,
                text,
                echo,
                attempt,
                max_attempts,
            } => {
                if !identity_selected {
                    return Err("daemon sent a prompt before identity selection".into());
                }
                println!("[{attempt}/{max_attempts}]");
                let value = if echo {
                    read_line(&text)?
                } else {
                    read_secret(&text)?
                };
                send(
                    &mut write_half,
                    &UiMessage::Respond {
                        id,
                        value: BASE64.encode(value.as_bytes()),
                    },
                )
                .await?;
            }
            DaemonMessage::Info { text, .. } => println!("{text}"),
            DaemonMessage::Error { text, .. } => eprintln!("{text}"),
            DaemonMessage::CancelRequest { reason, .. } => {
                println!("Authentication cancelled: {}", reason.unwrap_or_default());
                return Ok(());
            }
            DaemonMessage::Done {
                result, message, ..
            } => {
                match result {
                    DoneResult::Success => println!("Authenticated"),
                    DoneResult::Failure => println!("Authentication failed"),
                    DoneResult::Cancelled => println!("Authentication cancelled"),
                    DoneResult::Error => println!("Authentication error"),
                }
                if let Some(message) = message {
                    println!("{message}");
                }
                return Ok(());
            }
        }
    }
}

async fn send(
    writer: &mut tokio::net::unix::OwnedWriteHalf,
    message: &UiMessage,
) -> io::Result<()> {
    let mut line = serde_json::to_string(message).expect("serializing a UI message cannot fail");
    line.push('\n');
    writer.write_all(line.as_bytes()).await?;
    writer.flush().await
}

fn read_line(prompt: &str) -> io::Result<String> {
    print!("{prompt}");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim_end_matches(['\n', '\r']).to_owned())
}

fn read_secret(prompt: &str) -> io::Result<String> {
    let stdin = io::stdin();
    let original = match tcgetattr(stdin.as_fd()) {
        Ok(term) => term,
        Err(_) => return read_line(prompt),
    };
    let mut hidden = original.clone();
    hidden.local_flags.remove(LocalFlags::ECHO);
    if tcsetattr(stdin.as_fd(), SetArg::TCSANOW, &hidden).is_err() {
        return read_line(prompt);
    }

    print!("{prompt}");
    io::stdout().flush()?;
    let mut line = String::new();
    let result = io::stdin().lock().read_line(&mut line);

    let _ = tcsetattr(stdin.as_fd(), SetArg::TCSANOW, &original);
    println!();
    result?;
    Ok(line.trim_end_matches(['\n', '\r']).to_owned())
}
