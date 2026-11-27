//! UI state, independent of the terminal: what the screen shows and how
//! keys and session events change it. [`super::draw`] renders it.

use std::time::Instant;

use battleship_core::{BOARD_SIZE, CloseReason, Coord, GameView, Phase, TargetCell, UiEvent};
use battleship_net::session::{SessionEvent, UiCommand};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::placement::{self, Placement};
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
    /// The square selected on the target board (row, column), moved with
    /// the arrow keys.
    pub cursor: (usize, usize),
    /// Fleet placement, before the game starts.
    pub placement: Placement,
    /// The placement instructions have been shown.
    placement_intro: bool,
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
            SessionEvent::View(view) => {
                self.view = Some(*view);
                if self.placing() && !self.placement_intro {
                    self.placement_intro = true;
                    self.push(
                        Tone::Info,
                        "Posicione a sua frota: as setas movem o navio, R gira, \
                         Enter posiciona e Backspace desfaz.",
                    );
                    self.push(
                        Tone::Info,
                        "Você também pode digitar a posição, por exemplo: B2 H.",
                    );
                }
            }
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
            self.push(Tone::Info, "Pressione qualquer tecla para sair.");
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
            // The result is on screen: any key leaves.
            self.exit = true;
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
            // R rotates the ship being placed, unless the player is typing.
            KeyCode::Char('r' | 'R') if self.placing() && self.input.is_empty() => {
                self.placement.rotate();
                None
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                if self.input.chars().count() < MAX_INPUT {
                    self.input.push(c);
                }
                None
            }
            KeyCode::Backspace if self.input.is_empty() && self.placing() => {
                self.undo_ship();
                None
            }
            KeyCode::Backspace => {
                self.input.pop();
                None
            }
            KeyCode::Up => self.move_cursor(-1, 0),
            KeyCode::Down => self.move_cursor(1, 0),
            KeyCode::Left => self.move_cursor(0, -1),
            KeyCode::Right => self.move_cursor(0, 1),
            KeyCode::Enter => {
                let text = std::mem::take(&mut self.input);
                if self.placing() {
                    self.submit_placement(text.trim())
                } else {
                    self.submit(text.trim())
                }
            }
            _ => None,
        }
    }

    /// The square under the target board's cursor.
    pub fn cursor(&self) -> Coord {
        Coord::new(self.cursor.0, self.cursor.1).expect("the cursor stays on the board")
    }

    /// Moves the cursor (the ship being placed, or the target square),
    /// stopping at the edges.
    fn move_cursor(&mut self, rows: isize, cols: isize) -> Option<UiCommand> {
        if self.placing() {
            self.placement.move_cursor(rows, cols);
            return None;
        }
        let step = |at: usize, by: isize| at.saturating_add_signed(by).min(BOARD_SIZE - 1);
        self.cursor = (step(self.cursor.0, rows), step(self.cursor.1, cols));
        None
    }

    /// The placement screen is active: the game has not started, and my
    /// fleet is not placed yet.
    pub fn placing(&self) -> bool {
        !self.placement.is_sent()
            && self.view.as_ref().is_some_and(|v| {
                matches!(v.phase, Phase::Conectando | Phase::Posicionando) && !v.fleet_placed
            })
    }

    /// Enter during placement: place the next ship (typed position, or the
    /// cursor), or confirm a complete fleet.
    fn submit_placement(&mut self, text: &str) -> Option<UiCommand> {
        if self.placement.is_complete() {
            if !text.is_empty() {
                self.push(
                    Tone::Warn,
                    "A frota está completa: pressione Enter sem digitar nada para confirmar, \
                     ou Backspace para desfazer.",
                );
                return None;
            }
            return match self.placement.confirm() {
                Ok(fleet) => {
                    self.push(Tone::Good, "Frota confirmada.");
                    Some(UiCommand::PlaceFleet(fleet))
                }
                Err(e) => {
                    self.push(
                        Tone::Bad,
                        format!("Frota inválida: {}.", text::fleet_error(&e)),
                    );
                    None
                }
            };
        }
        let (start, orientation) = if text.is_empty() {
            (self.placement.cursor(), self.placement.orientation())
        } else {
            match placement::parse_position(text) {
                Ok((coord, orientation)) => {
                    (coord, orientation.unwrap_or(self.placement.orientation()))
                }
                Err(e) => {
                    self.push(
                        Tone::Warn,
                        format!(
                            "Posição inválida '{text}': {}. Exemplo: B2 H.",
                            text::coord_error(&e)
                        ),
                    );
                    return None;
                }
            }
        };
        let kind = self.placement.next_kind()?;
        let where_ = format!("{start} ({})", text::orientation_name(orientation));
        match self.placement.place(start, orientation)? {
            Ok(_) => {
                self.push(
                    Tone::Info,
                    format!("{} posicionado em {where_}.", text::capitalized_name(kind)),
                );
                if self.placement.is_complete() {
                    self.push(
                        Tone::Good,
                        "Frota completa! Pressione Enter para confirmar \
                         ou Backspace para desfazer o último navio.",
                    );
                }
            }
            Err(e) => self.push(
                Tone::Warn,
                format!(
                    "Não é possível posicionar o {} em {where_}: {}.",
                    kind.name(),
                    text::placement_error(&e)
                ),
            ),
        }
        None
    }

    fn undo_ship(&mut self) {
        match self.placement.undo() {
            Some(ship) => self.push(
                Tone::Info,
                format!("{} removido.", text::capitalized_name(ship.kind())),
            ),
            None => self.push(Tone::Warn, "Nenhum navio para desfazer."),
        }
    }

    /// Enter on the input line: a typed square (`B7`, `b7`, `B 7`), or with
    /// nothing typed, the square under the cursor.
    fn submit(&mut self, text: &str) -> Option<UiCommand> {
        let typed: String = text
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_uppercase();
        let coord = if typed.is_empty() {
            self.cursor()
        } else {
            match typed.parse::<Coord>() {
                Ok(coord) => {
                    self.cursor = (coord.row(), coord.col());
                    coord
                }
                Err(e) => {
                    self.push(
                        Tone::Warn,
                        format!(
                            "Casa inválida '{text}': {}. Exemplo: B7.",
                            text::coord_error(&e)
                        ),
                    );
                    return None;
                }
            }
        };
        self.shoot(coord)
    }

    /// Checks locally that the shot makes sense before sending it.
    fn shoot(&mut self, coord: Coord) -> Option<UiCommand> {
        let Some(view) = &self.view else {
            self.push(Tone::Warn, "O jogo ainda não começou.");
            return None;
        };
        let refusal = match view.phase {
            Phase::MinhaVez => None,
            Phase::Conectando | Phase::Posicionando => Some("O jogo ainda não começou.".into()),
            Phase::AguardandoResultado => Some(match view.pending_shot {
                Some(pending) => format!("Aguarde o resultado do tiro em {pending}."),
                None => "Aguarde o resultado do seu tiro.".into(),
            }),
            Phase::VezDoOutro => Some("Não é a sua vez: aguarde o tiro do adversário.".into()),
            Phase::Pausado => Some("O jogo está pausado; aguarde a reconexão.".into()),
            Phase::Fim | Phase::Encerrado => Some("O jogo acabou.".into()),
        };
        if let Some(message) = refusal {
            self.push(Tone::Warn, message);
            return None;
        }
        let cell = view.target.cell(coord);
        if cell != TargetCell::Unknown {
            self.push(
                Tone::Warn,
                format!(
                    "Você já atirou em {coord} ({}). Escolha outra casa.",
                    text::target_cell(cell)
                ),
            );
            return None;
        }
        Some(UiCommand::Shoot(coord))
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
        // Enter on an empty line means the cursor's square; no game yet.
        assert_eq!(app.on_key(key(KeyCode::Enter)), None);
        assert_eq!(app.log.last().unwrap().text, "O jogo ainda não começou.");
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
    fn after_the_game_ends_any_key_exits() {
        for code in [
            KeyCode::Char('x'),
            KeyCode::Enter,
            KeyCode::Esc,
            KeyCode::Up,
        ] {
            let mut app = App::new();
            let reason = CloseReason::Finished(battleship_core::GameOutcome::Won);
            app.on_session_event(SessionEvent::Game(UiEvent::Closed { reason }));
            assert_eq!(app.ended, Some(reason));
            app.on_session_ended();
            assert!(!app.exit, "the player reads the result first");
            assert_eq!(
                app.log.last().unwrap().text,
                "Pressione qualquer tecla para sair."
            );
            assert_eq!(app.on_key(key(code)), None, "no command after the end");
            assert!(app.exit, "{code:?}");
            assert_eq!(app.input, "");
        }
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

    // ── Shooting ───────────────────────────────────────────────────────────

    use battleship_core::protocol::parse;
    use battleship_core::{Fleet, Input, Orientation, Ship, ShipKind};

    fn fleet() -> Fleet {
        use Orientation::{Horizontal as H, Vertical as V};
        use ShipKind::*;
        let ship = |k, s: &str, o| Ship::new(k, s.parse().unwrap(), o).unwrap();
        Fleet::new([
            ship(PA, "A1", H),
            ship(EN, "B1", H),
            ship(CR, "J8", H),
            ship(CR, "C4", V),
            ship(DE, "I1", V),
            ship(DE, "E6", V),
        ])
        .unwrap()
    }

    /// An app showing a host game after these extra inputs (it starts in
    /// MinhaVez).
    fn app_after(extra: &[Input]) -> App {
        let mut game = Game::new(Role::Host, "ana");
        let mut inputs = vec![
            Input::Connected,
            Input::Received(parse("OLA 1 beto").unwrap()),
            Input::PlaceFleet(fleet()),
            Input::Received(parse("PRONTO").unwrap()),
        ];
        inputs.extend(extra.iter().cloned());
        for input in inputs {
            game.handle(input);
        }
        let mut app = App::new();
        app.view = Some(game.view());
        app
    }

    fn c(s: &str) -> Coord {
        s.parse().unwrap()
    }

    fn enter(app: &mut App, text: &str) -> Option<UiCommand> {
        type_text(app, text);
        app.on_key(key(KeyCode::Enter))
    }

    fn last_message(app: &App) -> &str {
        &app.log.last().expect("a message").text
    }

    #[test]
    fn typed_square_is_shot_in_any_case_and_spacing() {
        for typed in ["B7", "b7", " b 7 ", "j10"] {
            let mut app = app_after(&[]);
            let before = app.log.len();
            let want = c(&typed.replace(' ', "").to_uppercase());
            assert_eq!(
                enter(&mut app, typed),
                Some(UiCommand::Shoot(want)),
                "{typed:?}"
            );
            assert_eq!(app.log.len(), before, "no local message on success");
            assert_eq!(app.cursor(), want, "the cursor follows the typed square");
        }
    }

    #[test]
    fn invalid_squares_are_rejected_locally() {
        let cases = [
            (
                "K1",
                "Casa inválida 'K1': a linha 'K' não é uma letra de A a J. Exemplo: B7.",
            ),
            (
                "B11",
                "Casa inválida 'B11': a coluna 11 não está entre 1 e 10. Exemplo: B7.",
            ),
            (
                "B",
                "Casa inválida 'B': falta o número da coluna. Exemplo: B7.",
            ),
            (
                "7B",
                "Casa inválida '7B': a linha '7' não é uma letra de A a J. Exemplo: B7.",
            ),
            (
                "BX",
                "Casa inválida 'BX': a coluna 'X' não é um número. Exemplo: B7.",
            ),
        ];
        for (typed, message) in cases {
            let mut app = app_after(&[]);
            assert_eq!(enter(&mut app, typed), None, "{typed}");
            assert_eq!(last_message(&app), message);
            assert_eq!(app.log.last().unwrap().tone, Tone::Warn);
        }
    }

    #[test]
    fn arrows_move_the_cursor_and_enter_shoots_there() {
        let mut app = app_after(&[]);
        assert_eq!(app.cursor(), c("A1"));
        for code in [KeyCode::Down, KeyCode::Down, KeyCode::Right] {
            assert_eq!(app.on_key(key(code)), None);
        }
        assert_eq!(app.cursor(), c("C2"));
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            Some(UiCommand::Shoot(c("C2")))
        );
    }

    #[test]
    fn the_cursor_stops_at_the_edges() {
        let mut app = App::new();
        app.on_key(key(KeyCode::Up));
        app.on_key(key(KeyCode::Left));
        assert_eq!(app.cursor(), c("A1"));
        for _ in 0..15 {
            app.on_key(key(KeyCode::Down));
            app.on_key(key(KeyCode::Right));
        }
        assert_eq!(app.cursor(), c("J10"));
    }

    #[test]
    fn shooting_out_of_turn_is_rejected_locally() {
        // Waiting for my result.
        let mut app = app_after(&[Input::Shoot(c("B7"))]);
        assert_eq!(enter(&mut app, "C3"), None);
        assert_eq!(last_message(&app), "Aguarde o resultado do tiro em B7.");
        // The opponent's turn.
        let mut app = app_after(&[
            Input::Shoot(c("B7")),
            Input::Received(parse("RESULTADO 1 AGUA").unwrap()),
        ]);
        assert_eq!(enter(&mut app, "C3"), None);
        assert_eq!(
            last_message(&app),
            "Não é a sua vez: aguarde o tiro do adversário."
        );
        // Paused.
        let mut app = app_after(&[Input::ConnectionLost]);
        assert_eq!(enter(&mut app, "C3"), None);
        assert_eq!(
            last_message(&app),
            "O jogo está pausado; aguarde a reconexão."
        );
        // Fleet placed, waiting for the opponent's: before the game.
        let mut game = Game::new(Role::Host, "ana");
        game.handle(Input::Connected);
        game.handle(Input::Received(parse("OLA 1 beto").unwrap()));
        game.handle(Input::PlaceFleet(fleet()));
        let mut app = App::new();
        app.view = Some(game.view());
        assert!(!app.placing());
        assert_eq!(enter(&mut app, "C3"), None);
        assert_eq!(last_message(&app), "O jogo ainda não começou.");
    }

    #[test]
    fn a_square_already_shot_is_rejected_locally() {
        let mut app = app_after(&[
            Input::Shoot(c("B7")),
            Input::Received(parse("RESULTADO 1 AFUNDOU DE").unwrap()),
            Input::Received(parse("TIRO 1 G7").unwrap()),
        ]);
        assert_eq!(enter(&mut app, "b7"), None);
        assert_eq!(
            last_message(&app),
            "Você já atirou em B7 (afundou o destróier). Escolha outra casa."
        );
        // Another square is fine.
        assert_eq!(enter(&mut app, "B8"), Some(UiCommand::Shoot(c("B8"))));
    }

    #[test]
    fn the_result_shows_as_soon_as_it_arrives() {
        let mut app = app_after(&[Input::Shoot(c("B7"))]);
        let result = battleship_core::ShotResult::Acertou;
        app.on_session_event(SessionEvent::Game(UiEvent::ShotAnswered {
            coord: c("B7"),
            result,
        }));
        let line = app.log.last().unwrap();
        assert_eq!(line.text, "Seu tiro em B7: acertou!");
        assert_eq!(line.tone, Tone::Good);
    }

    // ── Placement ──────────────────────────────────────────────────────────

    /// An app on the placement screen: handshake done, fleet not placed.
    fn placing_app() -> App {
        let mut game = Game::new(Role::Guest, "beto");
        game.handle(Input::Connected);
        game.handle(Input::Received(parse("OLA 1 ana").unwrap()));
        let mut app = App::new();
        app.on_session_event(SessionEvent::View(Box::new(game.view())));
        assert!(app.placing());
        app
    }

    #[test]
    fn placement_starts_with_instructions() {
        let app = placing_app();
        let texts: Vec<&str> = app.log.iter().map(|l| l.text.as_str()).collect();
        assert!(texts[0].contains("R gira"), "{texts:?}");
        assert!(texts[1].contains("B2 H"), "{texts:?}");
        // Shown once, not on every view.
        let mut app = app;
        let view = app.view.clone().unwrap();
        app.on_session_event(SessionEvent::View(Box::new(view)));
        assert_eq!(app.log.len(), 2);
    }

    #[test]
    fn whole_fleet_by_typing_then_confirm() {
        let mut app = placing_app();
        for pos in ["a1 h", "B1H", "c1 h", "D1 H", "e1 h", "F1 H"] {
            assert_eq!(enter(&mut app, pos), None, "{pos}");
        }
        assert!(app.placement.is_complete());
        assert!(last_message(&app).starts_with("Frota completa!"));
        let command = app.on_key(key(KeyCode::Enter));
        let Some(UiCommand::PlaceFleet(fleet)) = command else {
            panic!("{command:?}")
        };
        let kinds: Vec<_> = fleet.ships().iter().map(|s| s.kind()).collect();
        assert_eq!(kinds, battleship_core::fleet::FLEET_COMPOSITION);
        assert_eq!(fleet.ships()[1].to_string(), "EN:B1:H");
        assert!(!app.placing(), "sent: the placement screen is over");
        assert_eq!(last_message(&app), "Frota confirmada.");
    }

    #[test]
    fn placing_with_the_cursor_and_rotation() {
        let mut app = placing_app();
        // PA at A1, horizontal (the defaults).
        assert_eq!(app.on_key(key(KeyCode::Enter)), None);
        assert_eq!(
            last_message(&app),
            "Porta-aviões posicionado em A1 (horizontal)."
        );
        // EN: down two, rotate, place at C1 vertical.
        app.on_key(key(KeyCode::Down));
        app.on_key(key(KeyCode::Down));
        app.on_key(key(KeyCode::Char('r')));
        assert_eq!(app.placement.orientation(), Orientation::Vertical);
        assert_eq!(app.input, "", "R rotated instead of typing");
        app.on_key(key(KeyCode::Enter));
        assert_eq!(
            last_message(&app),
            "Encouraçado posicionado em C1 (vertical)."
        );
        assert_eq!(app.placement.placed()[1].to_string(), "EN:C1:V");
    }

    #[test]
    fn r_is_typed_when_the_input_is_not_empty() {
        let mut app = placing_app();
        type_text(&mut app, "B2");
        app.on_key(key(KeyCode::Char('R')));
        assert_eq!(app.input, "B2R");
        assert_eq!(app.placement.orientation(), Orientation::Horizontal);
    }

    #[test]
    fn invalid_positions_are_refused_with_the_reason() {
        let mut app = placing_app();
        enter(&mut app, "A8 H");
        assert_eq!(
            last_message(&app),
            "Não é possível posicionar o porta-aviões em A8 (horizontal): \
             PA:A8:H não cabe no tabuleiro."
        );
        enter(&mut app, "A1 H");
        enter(&mut app, "A2 V");
        assert_eq!(
            last_message(&app),
            "Não é possível posicionar o encouraçado em A2 (vertical): \
             EN:A2:V se sobrepõe a PA:A1:H em A2."
        );
        assert_eq!(app.placement.placed().len(), 1);
        enter(&mut app, "Z9 H");
        assert_eq!(
            last_message(&app),
            "Posição inválida 'Z9 H': a linha 'Z' não é uma letra de A a J. Exemplo: B2 H."
        );
    }

    #[test]
    fn backspace_deletes_typing_first_then_undoes() {
        let mut app = placing_app();
        app.on_key(key(KeyCode::Backspace));
        assert_eq!(last_message(&app), "Nenhum navio para desfazer.");
        enter(&mut app, "A1 H");
        type_text(&mut app, "B");
        app.on_key(key(KeyCode::Backspace));
        assert_eq!(app.input, "");
        assert_eq!(
            app.placement.placed().len(),
            1,
            "only the typed letter went"
        );
        app.on_key(key(KeyCode::Backspace));
        assert_eq!(app.placement.placed().len(), 0);
        assert_eq!(last_message(&app), "Porta-aviões removido.");
    }

    #[test]
    fn a_complete_fleet_can_be_undone_before_confirming() {
        let mut app = placing_app();
        for pos in ["A1 H", "B1 H", "C1 H", "D1 H", "E1 H", "F1 H"] {
            enter(&mut app, pos);
        }
        app.on_key(key(KeyCode::Backspace));
        assert!(!app.placement.is_complete());
        enter(&mut app, "J1 H");
        assert!(app.placement.is_complete());
        // Typing something instead of confirming is refused.
        assert_eq!(enter(&mut app, "B2 H"), None);
        assert!(last_message(&app).starts_with("A frota está completa"));
        let Some(UiCommand::PlaceFleet(fleet)) = app.on_key(key(KeyCode::Enter)) else {
            panic!("not confirmed")
        };
        assert_eq!(fleet.ships()[5].to_string(), "DE:J1:H");
    }

    #[test]
    fn arrows_move_the_placement_not_the_target_cursor() {
        let mut app = placing_app();
        app.on_key(key(KeyCode::Right));
        assert_eq!(app.placement.cursor(), c("A2"));
        assert_eq!(app.cursor(), c("A1"));
    }
}
