//! The user interface, driven by a running session.
//!
//! Placeholder until the ratatui interface (task 21): it waits for the
//! session to end without drawing anything, so nothing touches the terminal.

use battleship_core::UiEvent;
use battleship_net::session::{SessionEvent, SessionHandle};

/// Runs the UI until the game is over. Returns the reason the game ended.
pub fn run(session: SessionHandle) -> Option<String> {
    let mut reason = None;
    // The channel closes when the session thread ends.
    for event in &session.events {
        if let SessionEvent::Game(UiEvent::Closed { reason: r }) = event {
            reason = Some(r);
        }
    }
    let _ = session.join();
    reason
}
