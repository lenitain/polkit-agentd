use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{ArgAction, Parser};

use polkit_agentd::agent::{AgentHandle, AgentInterface};
use polkit_agentd::config::Config;
use polkit_agentd::{dbus, ipc, log, session};

#[derive(Debug, Parser)]
#[command(version, about = "A pluggable polkit authentication agent daemon")]
struct Args {
    /// Path to config.toml
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,

    /// Replace the configured UI program. Combine with --ui-arg.
    #[arg(long, value_name = "PROGRAM")]
    ui_command: Option<String>,

    /// Argument for the UI program. Repeat for multiple arguments.
    #[arg(long = "ui-arg", value_name = "ARG", action = ArgAction::Append)]
    ui_args: Vec<String>,

    /// Override the helper socket path (mainly for tests).
    #[arg(long, value_name = "PATH")]
    helper_socket: Option<PathBuf>,

    /// Override the logind session id (mainly for tests).
    #[arg(long, value_name = "ID")]
    session_id: Option<String>,

    /// Export the agent object without registering it with polkitd (tests).
    #[arg(long)]
    no_register: bool,

    /// Override log level: error, warn, info, debug, trace.
    #[arg(long, value_name = "LEVEL")]
    log_level: Option<String>,

    /// Override the agent object path.
    #[arg(long, value_name = "PATH")]
    object_path: Option<String>,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args = Args::parse();

    if let Err(err) = run(args).await {
        eprintln!("polkit-agentd: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

async fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let mut config = Config::load(args.config.as_deref())?;

    if let Some(level) = args.log_level {
        config.log.level = level;
    }
    if let Some(command) = args.ui_command {
        let mut ui = vec![command];
        ui.extend(args.ui_args);
        config.ui.command = ui;
    }
    if let Some(socket) = args.helper_socket {
        config.helper.socket = Some(socket);
    }
    if let Some(object_path) = args.object_path {
        config.agent.object_path = object_path;
    }

    log::init(&config.log.level);

    if session::is_root() {
        return Err("polkit-agentd must run as the session user, not root".into());
    }

    let connection = dbus::system_connection().await?;
    let session_id = session::current_session_id(&connection, args.session_id.as_deref()).await?;
    let locale = session::locale();

    let ui_server = ipc::UiServer::bind(session::socket_path()).await?;
    let handle = AgentHandle::new(config.clone(), ui_server);
    let interface = AgentInterface::new(handle.clone());
    dbus::export_agent(&connection, &config.agent.object_path, interface).await?;

    log::info(format!(
        "object {} exported; session id {session_id}, locale {locale}",
        config.agent.object_path
    ));

    let registration = if args.no_register {
        log::info("--no-register: skipping polkitd registration");
        None
    } else {
        let connection = connection.clone();
        let config = config.clone();
        let session_id = session_id.clone();
        Some(tokio::spawn(async move {
            let retry = Duration::from_secs(config.agent.retry_interval_secs.max(1));
            let mut registered = false;
            let mut owner: Option<String> = None;
            loop {
                let current_owner = dbus::polkitd_owner(&connection).await.ok().flatten();
                if registered && current_owner == owner {
                    tokio::time::sleep(retry).await;
                    continue;
                }

                match dbus::register_agent(
                    &connection,
                    &session_id,
                    &locale,
                    &config.agent.object_path,
                )
                .await
                {
                    Ok(()) => {
                        registered = true;
                        owner = current_owner;
                        log::info("registered as the session authentication agent");
                    }
                    Err(err) if dbus::is_already_registered(&err) => {
                        registered = false;
                        log::warn(format!(
                            "another authentication agent already owns this session; retrying in {}s",
                            retry.as_secs()
                        ));
                    }
                    Err(err) => {
                        registered = false;
                        log::warn(format!(
                            "cannot register with polkitd: {err}; retrying in {}s",
                            retry.as_secs()
                        ));
                    }
                }
                tokio::time::sleep(retry).await;
            }
        }))
    };

    wait_for_shutdown().await;

    log::info("shutting down");
    handle.shutdown().await;
    if let Some(registration) = registration {
        registration.abort();
    }
    let _ = dbus::unregister_agent(&connection, &session_id, &config.agent.object_path).await;
    let _ = dbus::remove_agent(&connection, &config.agent.object_path).await;
    Ok(())
}

async fn wait_for_shutdown() {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("cannot install SIGTERM handler");
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
        .expect("cannot install SIGINT handler");
    tokio::select! {
        _ = terminate.recv() => {}
        _ = interrupt.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}
