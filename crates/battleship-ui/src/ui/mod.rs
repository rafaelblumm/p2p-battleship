//! The terminal user interface (ratatui with the crossterm backend).
//!
//! Two entry points: [`run`] for a connection made on the command line, and
//! [`run_with_menu`], which starts with the welcome menu ([`menu`]) and
//! makes the connection itself.
//!
//! The main loop: drain the session's events into the [`App`] state, redraw,
//! then wait briefly ([`POLL`]) for a key. Keys become [`UiCommand`]s for the
//! session. The loop ends once the session has finished and the player has
//! seen the result (or straight away if the player asked to leave).
//!
//! While the UI runs, nothing may write to stdout or stderr: everything goes
//! to the log file.

mod app;
mod board;
mod draw;
mod menu;
mod placement;
mod terminal;
mod text;

use std::io;
use std::path::Path;
use std::sync::mpsc::TryRecvError;
use std::time::Duration;

use battleship_core::Game;
use battleship_net::session::{self, SessionConfig, SessionHandle, UiCommand};
use ratatui::crossterm::event::{self, Event};

use app::App;
use terminal::Tui;

/// How long to wait for a key before checking the session again. Short
/// enough that session events and the reconnect countdown show promptly.
const POLL: Duration = Duration::from_millis(50);

/// Runs the UI until the game is over. Returns why the game ended.
pub fn run(session: SessionHandle) -> io::Result<Option<String>> {
    run_session(Tui::enter()?, session)
}

/// Shows the welcome menu, connects as the player chooses, then runs the
/// game. `nickname` (from `--apelido`) prefills the menu's name field.
/// Returns why the game ended, or `None` if the player left the menu.
pub fn run_with_menu(nickname: Option<&str>, log: Option<&Path>) -> io::Result<Option<String>> {
    let mut tui = Tui::enter()?;
    let Some((start, nickname)) = menu::run(&mut tui, nickname, log)? else {
        log::info!("menu: the player left");
        return Ok(None);
    };
    log::info!(
        "menu: connected to {} as {}",
        start.conn.peer_addr(),
        start.role
    );
    let game = Game::new(start.role, nickname);
    let session = session::spawn(game, start.conn, start.reconnect, SessionConfig::default())?;
    run_session(tui, session)
}

fn run_session(mut tui: Tui, session: SessionHandle) -> io::Result<Option<String>> {
    let mut app = App::new();
    let result = main_loop(&mut tui, &mut app, &session);
    drop(tui); // restore the terminal before anything else
    if let Err(e) = &result {
        log::error!("ui: {e}");
        // Make sure the session does not keep the game going without a UI.
        let _ = session.commands.send(UiCommand::Quit);
    }
    let _ = session.join();
    result.map(|()| app.ended.map(text::close_reason))
}

fn main_loop(tui: &mut Tui, app: &mut App, session: &SessionHandle) -> io::Result<()> {
    loop {
        loop {
            match session.events.try_recv() {
                Ok(event) => app.on_session_event(event),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if !app.session_done {
                        app.on_session_ended();
                    }
                    break;
                }
            }
        }
        if app.exit {
            return Ok(());
        }
        tui.terminal.draw(|frame| draw::render(frame, app))?;
        if event::poll(POLL)?
            && let Event::Key(key) = event::read()?
            && let Some(command) = app.on_key(key)
            && session.commands.send(command).is_err()
        {
            log::warn!("ui: the session has already ended");
        }
    }
}
