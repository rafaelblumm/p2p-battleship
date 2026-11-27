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
    let result = match config.mode {
        Some(mode) => run(&config, mode),
        None => run_menu(&config),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            log::error!("{message}");
            eprintln!("battleship-ui: {message}");
            ExitCode::FAILURE
        }
    }
}

/// No mode on the command line: the welcome menu picks it and connects.
fn run_menu(config: &Config) -> Result<(), String> {
    let reason = ui::run_with_menu(config.nickname.as_deref(), config.log.as_deref())
        .map_err(|e| format!("erro no terminal: {e}"))?;
    if let Some(reason) = reason {
        log::info!("ui closed: {reason}");
        // The terminal is restored by now, so this is safe to print.
        eprintln!("{reason}");
    }
    Ok(())
}

/// Mode given on the command line. Everything before the UI takes the
/// terminal may report on stderr; after that, only the log file is written.
fn run(config: &Config, mode: Mode) -> Result<(), String> {
    let role = mode.role();
    let log_path = logging::init(role, config.log.as_deref())
        .map_err(|e| format!("não foi possível abrir o arquivo de log: {e}"))?;
    log::info!("config: {config:?}");

    let (conn, reconnect) = match mode {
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

    let nickname = config
        .nickname
        .clone()
        .expect("clap requires --apelido with --escutar and --conectar");
    let game = Game::new(role, nickname);
    let handle = session::spawn(game, conn, reconnect, SessionConfig::default())
        .map_err(|e| format!("não foi possível iniciar a sessão: {e}"))?;
    let reason = ui::run(handle).map_err(|e| format!("erro no terminal: {e}"))?;
    let reason = reason.unwrap_or_else(|| "sessão encerrada".into());
    log::info!("ui closed: {reason}");
    // The terminal is restored by now, so this is safe to print.
    eprintln!("{reason}");
    Ok(())
}
