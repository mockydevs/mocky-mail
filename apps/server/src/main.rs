//! `mocky-mail-server`: Mocky Mail in the browser.
//!
//! ```text
//! mocky-mail-server [serve] [--config FILE]
//! mocky-mail-server invite EMAIL [--days N] [--config FILE]
//! mocky-mail-server reset-totp EMAIL [--config FILE]
//! mocky-mail-server generate-master-key
//! ```

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use mocky_mail_server::config::Config;
use mocky_mail_server::crypto::MasterKey;
use mocky_mail_server::{Server, http};

const HELP: &str = "Mocky Mail in the browser.

Usage:
  mocky-mail-server [serve] [--config FILE]      Run the server
  mocky-mail-server invite EMAIL [--days N]      Make an invitation link (7 days by default)
  mocky-mail-server reset-totp EMAIL             Turn off two-step sign-in for a user
  mocky-mail-server generate-master-key          Print a new MOCKY_SERVER_MASTER_KEY

Settings come from environment variables (see docs/server.md), optionally on
top of a TOML file given with --config.";

struct Args {
    command: String,
    rest: Vec<String>,
    config: Option<PathBuf>,
    days: u64,
}

fn parse(mut raw: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut command = None;
    let mut rest = Vec::new();
    let mut config = None;
    let mut days = 7;
    while let Some(arg) = raw.next() {
        match arg.as_str() {
            "--config" => config = Some(PathBuf::from(raw.next().ok_or("--config needs a file")?)),
            "--days" => {
                days = raw
                    .next()
                    .and_then(|d| d.parse().ok())
                    .filter(|d| *d > 0)
                    .ok_or("--days needs a number of days")?;
            }
            "-h" | "--help" | "help" => command = Some("help".to_owned()),
            _ if command.is_none() && !arg.starts_with('-') => command = Some(arg),
            _ if !arg.starts_with('-') => rest.push(arg),
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(Args {
        command: command.unwrap_or_else(|| "serve".to_owned()),
        rest,
        config,
        days,
    })
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("mocky-mail-server: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let args = parse(std::env::args().skip(1))?;
    match args.command.as_str() {
        "help" => {
            println!("{HELP}");
            Ok(())
        }
        "generate-master-key" => {
            println!(
                "{}",
                MasterKey::generate_base64().map_err(|e| e.to_string())?
            );
            Ok(())
        }
        "invite" => {
            let email = args.rest.first().ok_or("invite needs an email address")?;
            let server = Server::new(Config::load(args.config.as_deref())?)?;
            let link = server.invite(email, args.days)?;
            println!(
                "Invitation for {email}, valid for {} days:\n{link}",
                args.days
            );
            Ok(())
        }
        "reset-totp" => {
            let email = args
                .rest
                .first()
                .ok_or("reset-totp needs an email address")?;
            let server = Server::new(Config::load(args.config.as_deref())?)?;
            server.reset_totp(email)?;
            println!("Two-step sign-in is off for {email}; their sessions have ended.");
            Ok(())
        }
        "serve" => serve(&Config::load(args.config.as_deref())?),
        other => Err(format!("unknown command {other}. Try --help.")),
    }
}

fn serve(config: &Config) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let server = Server::new(config.clone())?;
        if !config.web_dir.join("index.html").is_file() {
            eprintln!(
                "warning: no web interface in {} (set MOCKY_SERVER_WEB_DIR to the build of `npm run build:web`)",
                config.web_dir.display()
            );
        }
        let listener = tokio::net::TcpListener::bind(config.bind)
            .await
            .map_err(|e| format!("can't listen on {}: {e}", config.bind))?;
        eprintln!(
            "Mocky Mail server listening on {} for {} (registration {})",
            config.bind,
            config.public_url,
            config.registration.as_str()
        );
        let housekeeping = {
            let server = std::sync::Arc::clone(&server);
            tokio::spawn(async move {
                let mut every = tokio::time::interval(Duration::from_mins(1));
                loop {
                    every.tick().await;
                    // Disk work: off the async threads.
                    let server = std::sync::Arc::clone(&server);
                    let _ = tokio::task::spawn_blocking(move || server.maintain()).await;
                }
            })
        };
        let app = http::router(&server).into_make_service_with_connect_info::<SocketAddr>();
        let result = axum::serve(listener, app)
            .with_graceful_shutdown(stopping())
            .await
            .map_err(|e| e.to_string());
        housekeeping.abort();
        server.users.stop_all();
        result
    })
}

/// Ctrl+C, or SIGTERM (a container stopping).
async fn stopping() {
    let interrupt = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = interrupt => {}
        () = terminate => {}
    }
    eprintln!("stopping");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Args, String> {
        parse(list.iter().map(|s| (*s).to_owned()))
    }

    #[test]
    fn commands_and_options() {
        assert_eq!(args(&[]).unwrap().command, "serve");
        let invite = args(&[
            "invite",
            "a@example.com",
            "--days",
            "3",
            "--config",
            "c.toml",
        ])
        .unwrap();
        assert_eq!(invite.command, "invite");
        assert_eq!(invite.rest, vec!["a@example.com"]);
        assert_eq!(invite.days, 3);
        assert_eq!(invite.config, Some(PathBuf::from("c.toml")));
        assert!(args(&["--days", "0"]).is_err());
        assert!(args(&["--what"]).is_err());
        assert_eq!(args(&["--help"]).unwrap().command, "help");
    }
}
