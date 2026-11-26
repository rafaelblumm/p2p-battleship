//! UI state, independent of the terminal: what the screen shows and how
//! keys and session events change it. [`super::draw`] renders it.

use std::time::Instant;

use battleship_core::{CloseReason, GameView, UiEvent};
use battleship_net::session::{SessionEvent, UiCommand};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::text;

/// Longest text the input line accepts.
pub const MAX_INPUT: usize = 32;
/// Message log entries kept (older ones are dropped).
pub const MAX_LOG: usize = 500;

/// How a message log entry is coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Info,
    Good,
    Bad,
    Warn,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    /// Local time, `HH:MM:SS`.
    pub time: String,
    pub tone: Tone,
    pub text: String,
}

#[derive(Debug, Default)]
pub struct App {
    /// The latest game snapshot from the session.
    pub view: Option<GameView>,
    pub log: Vec<LogLine>,
    /// The text being typed on the input line.
    pub input: String,
    /// While reconnecting: when the session gives up.
    pub reconnect_deadline: Option<Instant>,
    /// Why the game ended, once it has.
    pub ended: Option<CloseReason>,
    /// The session thread has finished.
    pub session_done: bool,
    /// The player asked to leave; exit as soon as the session is done.
    pub quitting: bool,
    /// Leave the main loop.
    pub exit: bool,
}

impl App {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, tone: Tone, text: impl Into<String>) {
        self.log.push(LogLine {
            time: chrono::Local::now().format("%H:%M:%S").to_string(),
            tone,
            text: text.into(),
        });
        if self.log.len() > MAX_LOG {
            self.log.remove(0);
        }
    }

    pub fn on_session_event(&mut self, event: SessionEvent) {
        match event {
            SessionEvent::View(view) => self.view = Some(*view),
            SessionEvent::Reconnecting { deadline } => self.reconnect_deadline = Some(deadline),
            SessionEvent::Game(event) => {
                match &event {
                    UiEvent::Resumed => self.reconnect_deadline = None,
                    UiEvent::Closed { reason } => {
                        self.reconnect_deadline = None;
                        self.ended = Some(*reason);
                    }
                    _ => {}
                }
                for (tone, text) in text::describe(&event) {
                    self.push(tone, text);
                }
            }
        }
    }

    /// The session thread finished (its event channel closed).
    pub fn on_session_ended(&mut self) {
        self.session_done = true;
        if self.quitting {
            self.exit = true;
        } else {
            self.push(Tone::Info, "Pressione Enter ou Esc para sair.");
        }
    }

    /// Handles one key; returns a command for the session, if any.
    pub fn on_key(&mut self, key: KeyEvent) -> Option<UiCommand> {
        if key.kind != KeyEventKind::Press {
            return None;
        }
        let ctrl_c =
            key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL);
        if self.session_done {
            if ctrl_c || matches!(key.code, KeyCode::Esc | KeyCode::Enter) {
                self.exit = true;
            }
            return None;
        }
        if ctrl_c || key.code == KeyCode::Esc {
            if self.quitting {
                return None;
            }
            self.quitting = true;
            self.push(Tone::Info, "Saindo do jogo...");
            return Some(UiCommand::Quit);
        }
        match key.code {
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                if self.input.chars().count() < MAX_INPUT {
                    self.input.push(c);
                }
                None
            }
            KeyCode::Backspace => {
                self.input.pop();
                None
            }
            KeyCode::Enter => {
                let text = std::mem::take(&mut self.input);
                self.submit(text.trim())
            }
            _ => None,
        }
    }

    /// A line typed on the input line. Placement and shooting commands are
    /// added with their screens.
    fn submit(&mut self, text: &str) -> Option<UiCommand> {
        if !text.is_empty() {
            self.push(Tone::Warn, format!("Comando desconhecido: {text}"));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use battleship_core::{Game, Role};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            assert_eq!(app.on_key(key(KeyCode::Char(c))), None);
        }
    }

    #[test]
    fn typing_editing_and_submitting() {
        let mut app = App::new();
        type_text(&mut app, "B77");
        app.on_key(key(KeyCode::Backspace));
        assert_eq!(app.input, "B7");
        app.on_key(key(KeyCode::Enter));
        assert_eq!(app.input, "", "cleared on Enter");
        // Enter on an empty line logs nothing.
        let before = app.log.len();
        app.on_key(key(KeyCode::Enter));
        assert_eq!(app.log.len(), before);
    }

    #[test]
    fn input_is_capped() {
        let mut app = App::new();
        type_text(&mut app, &"x".repeat(MAX_INPUT + 10));
        assert_eq!(app.input.chars().count(), MAX_INPUT);
    }

    #[test]
    fn key_releases_are_ignored() {
        let mut app = App::new();
        let mut release = key(KeyCode::Char('a'));
        release.kind = KeyEventKind::Release;
        app.on_key(release);
        assert_eq!(app.input, "");
    }

    #[test]
    fn esc_or_ctrl_c_quits_once_and_exits_when_the_session_is_done() {
        let mut app = App::new();
        assert_eq!(app.on_key(key(KeyCode::Esc)), Some(UiCommand::Quit));
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(app.on_key(ctrl_c), None, "Quit is sent once");
        assert!(!app.exit, "waits for the session to say goodbye");
        app.on_session_ended();
        assert!(app.exit);
    }

    #[test]
    fn after_the_game_ends_enter_exits() {
        let mut app = App::new();
        let reason = CloseReason::Finished(battleship_core::GameOutcome::Won);
        app.on_session_event(SessionEvent::Game(UiEvent::Closed { reason }));
        assert_eq!(app.ended, Some(reason));
        app.on_session_ended();
        assert!(!app.exit, "the player reads the result first");
        assert!(app.log.last().unwrap().text.contains("Pressione Enter"));
        type_text(&mut app, "x");
        assert_eq!(app.input, "", "no more input");
        app.on_key(key(KeyCode::Enter));
        assert!(app.exit);
    }

    #[test]
    fn session_events_update_the_state() {
        let mut app = App::new();
        let view = Game::new(Role::Host, "ana").view();
        app.on_session_event(SessionEvent::View(Box::new(view.clone())));
        assert_eq!(app.view, Some(view));

        let deadline = Instant::now();
        app.on_session_event(SessionEvent::Reconnecting { deadline });
        assert_eq!(app.reconnect_deadline, Some(deadline));
        app.on_session_event(SessionEvent::Game(UiEvent::Resumed));
        assert_eq!(app.reconnect_deadline, None);
        assert_eq!(app.log.last().unwrap().tone, Tone::Good);
    }

    #[test]
    fn log_lines_have_a_timestamp_and_are_bounded() {
        let mut app = App::new();
        for i in 0..MAX_LOG + 5 {
            app.push(Tone::Info, format!("line {i}"));
        }
        assert_eq!(app.log.len(), MAX_LOG);
        assert_eq!(app.log[0].text, "line 5");
        let time = &app.log[0].time;
        assert!(
            chrono::NaiveTime::parse_from_str(time, "%H:%M:%S").is_ok(),
            "{time}"
        );
    }
}
