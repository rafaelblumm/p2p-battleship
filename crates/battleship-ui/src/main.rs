//! P2P Battleship: command line, connection setup, then the session and UI.

mod cli;
mod ui;

use std::process::ExitCode;

use battleship_core::Game;
use battleship_net::connection::{self, Host};
use battleship_net::logging;
use battleship_net::session::{self, Reconnect, SessionConfig};

use cli::{Config, Mode};

fn main() -> ExitCode {
    let config = Config::from_args();
    match run(&config) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            log::error!("{message}");
            eprintln!("battleship-ui: {message}");
            ExitCode::FAILURE
        }
    }
}

/// Everything before the UI takes the terminal may report on stderr; after
/// that, only the log file is written.
fn run(config: &Config) -> Result<(), String> {
    let role = config.role();
    let log_path = logging::init(role, config.log.as_deref())
        .map_err(|e| format!("cannot open the log file: {e}"))?;
    log::info!("config: {config:?}");

    let (conn, reconnect) = match config.mode {
        Mode::Listen { port } => {
            let host =
                Host::bind(port).map_err(|e| format!("cannot listen on port {port}: {e}"))?;
            eprintln!(
                "Waiting for the opponent on port {port}... (log: {})",
                log_path.display()
            );
            let conn = host
                .accept()
                .map_err(|e| format!("accepting the connection failed: {e}"))?;
            (conn, Reconnect::Listen(host))
        }
        Mode::Connect { addr } => {
            eprintln!("Connecting to {addr}... (log: {})", log_path.display());
            let conn =
                connection::connect(addr).map_err(|e| format!("cannot connect to {addr}: {e}"))?;
            (conn, Reconnect::Dial(addr))
        }
    };
    log::info!("connected to {}", conn.peer_addr());

    let game = Game::new(role, config.nickname.clone());
    let handle = session::spawn(game, conn, reconnect, SessionConfig::default())
        .map_err(|e| format!("cannot start the session: {e}"))?;
    let reason = ui::run(handle);
    log::info!(
        "game over: {}",
        reason.as_deref().unwrap_or("session ended")
    );
    Ok(())
}
