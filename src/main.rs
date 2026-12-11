use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{ArgAction, Parser, ValueEnum};
use nix::sys::mman::{MlockAllFlags, mlockall};

use polkit_agentd::agent::{AgentHandle, AgentInterface};
use polkit_agentd::config::Config;
use polkit_agentd::error::Error;
use polkit_agentd::{dbus, ipc, log, session};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

impl From<LogLevel> for log::Level {
    fn from(level: LogLevel) -> Self {
        match level {
            LogLevel::Error => Self::Error,
            LogLevel::Warn => Self::Warn,
            LogLevel::Info => Self::Info,
            LogLevel::Debug => Self::Debug,
            LogLevel::Trace => Self::Trace,
        }
    }
}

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
    #[arg(
        long = "ui-arg",
        value_name = "ARG",
        action = ArgAction::Append,
        requires = "ui_command"
    )]
    ui_args: Vec<String>,

    /// Override the helper socket path.
    #[arg(
        long,
        value_name = "PATH",
        help_heading = "Testing and troubleshooting"
    )]
    helper_socket: Option<PathBuf>,

    /// Override the logind session id.
    #[arg(long, value_name = "ID", help_heading = "Testing and troubleshooting")]
    session_id: Option<String>,

    /// Export the agent object without registering it with polkitd.
    #[arg(long, help_heading = "Testing and troubleshooting")]
    no_register: bool,

    /// Override the configured log level.
    #[arg(long, value_name = "LEVEL", value_enum)]
    log_level: Option<LogLevel>,

    /// Override the agent object path.
    #[arg(
        long,
        value_name = "PATH",
        help_heading = "Testing and troubleshooting"
    )]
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

    let configured_level = config.log_level()?;
    let level = args.log_level.map(Into::into).unwrap_or(configured_level);
    log::init(level);

    if session::is_root() {
        return Err("polkit-agentd must run as the session user, not root".into());
    }

    if config.security.lock_memory {
        lock_memory()?;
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

fn lock_memory() -> polkit_agentd::error::Result<()> {
    let flags = MlockAllFlags::MCL_CURRENT | MlockAllFlags::MCL_FUTURE;
    mlockall(flags).map_err(|err| {
        Error::Security(format!(
            "cannot lock process memory: {err}; raise the hard RLIMIT_MEMLOCK before starting polkit-agentd"
        ))
    })?;
    log::info("locked process memory");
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_arg_requires_ui_command() {
        let error = Args::try_parse_from(["polkit-agentd", "--ui-arg", "x"]).unwrap_err();
        assert_eq!(
            error.kind(),
            clap::error::ErrorKind::MissingRequiredArgument
        );
    }

    #[test]
    fn rejects_unknown_log_level() {
        let error = Args::try_parse_from(["polkit-agentd", "--log-level", "verbose"]).unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::InvalidValue);
    }
}
