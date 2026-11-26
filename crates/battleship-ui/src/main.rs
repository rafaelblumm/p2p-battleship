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
        .map_err(|e| format!("não foi possível abrir o arquivo de log: {e}"))?;
    log::info!("config: {config:?}");

    let (conn, reconnect) = match config.mode {
        Mode::Listen { port } => {
            let host = Host::bind(port)
                .map_err(|e| format!("não foi possível escutar na porta {port}: {e}"))?;
            eprintln!(
                "Aguardando o adversário na porta {port}... (log: {})",
                log_path.display()
            );
            let conn = host
                .accept()
                .map_err(|e| format!("falha ao aceitar a conexão: {e}"))?;
            (conn, Reconnect::Listen(host))
        }
        Mode::Connect { addr } => {
            eprintln!("Conectando a {addr}... (log: {})", log_path.display());
            let conn = connection::connect(addr)
                .map_err(|e| format!("não foi possível conectar a {addr}: {e}"))?;
            (conn, Reconnect::Dial(addr))
        }
    };
    log::info!("connected to {}", conn.peer_addr());

    let game = Game::new(role, config.nickname.clone());
    let handle = session::spawn(game, conn, reconnect, SessionConfig::default())
        .map_err(|e| format!("não foi possível iniciar a sessão: {e}"))?;
    let reason = ui::run(handle).map_err(|e| format!("erro no terminal: {e}"))?;
    let reason = reason.unwrap_or_else(|| "sessão encerrada".into());
    log::info!("ui closed: {reason}");
    // The terminal is restored by now, so this is safe to print.
    eprintln!("{reason}");
    Ok(())
}
