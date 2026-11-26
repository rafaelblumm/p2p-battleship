//! The game state machine.
//!
//! [`Game`] is pure and deterministic: no sockets, threads, clocks or UI.
//! The session feeds it [`Input`]s (network messages, UI commands, timer
//! expiries, connection changes) and carries out the [`Output`]s it returns,
//! in order. [`Game::view`] gives the UI a read-only snapshot.
//!
//! ```text
//! Conectando ──OLA ok──► Posicionando ──both PRONTO──► MinhaVez | VezDoOutro
//!                                                      (host starts in MinhaVez)
//! ```
//!
//! Handled in every state: a malformed line gets `ERRO invalida`; a message
//! the current state does not allow gets `ERRO turno`; an `ERRO` received is
//! logged and shown but changes nothing; `TCHAU` received or `Quit` ends the
//! game. Before the game starts there is nothing to resume, so a lost
//! connection ends it too.

use std::fmt;

use crate::board::{OwnBoard, OwnBoardView, TargetBoard, TargetBoardView};
use crate::coord::Coord;
use crate::fleet::Fleet;
use crate::protocol::{ErrorReason, Message, PROTOCOL_VERSION};
use crate::role::Role;

/// Everything that can happen to the game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// The TCP connection is up: start the handshake.
    Connected,
    /// A line from the peer that parsed into a message.
    Received(Message),
    /// A line from the peer that did not parse. The text is the detail for
    /// the log (raw line and parse error).
    Malformed(String),
    /// The player finished placing the fleet.
    PlaceFleet(Fleet),
    /// The player fires at a square.
    Shoot(Coord),
    /// The timer for the `TIRO` with this seq expired without a `RESULTADO`.
    ResultTimeout(u32),
    /// The connection dropped.
    ConnectionLost,
    /// A new connection to the same peer is up.
    Reconnected,
    /// The player wants to leave.
    Quit,
}

/// What the session must do, in the order given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    /// Write this message to the peer.
    Send(Message),
    /// Tell the UI.
    Ui(UiEvent),
    /// Start (or restart) the result timer for the `TIRO` with this seq.
    ArmTimer(u32),
    /// Stop the result timer for this seq.
    CancelTimer(u32),
    /// Write to the local log file.
    Log(LogLevel, String),
    /// Close the connection. Nothing more will be sent.
    Close,
}

/// Log levels for [`Output::Log`]; the session maps them onto `log`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
}

/// Things the UI should show as they happen. The current state as a whole
/// is in [`Game::view`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiEvent {
    /// The handshake finished; the peer goes by `nickname`.
    PeerJoined { nickname: String },
    /// The peer has placed its fleet.
    PeerReady,
    /// Both fleets are placed and the game is on.
    GameStarted { my_turn: bool },
    /// The peer sent `ERRO`.
    PeerError(ErrorReason),
    /// The game is over and the connection is closing.
    Closed { reason: String },
}

/// Where the game is. Shown to the UI through [`GameView::phase`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Phase {
    /// Connected or connecting; waiting for the `OLA` exchange.
    Conectando,
    /// Placing fleets; waiting for both `PRONTO`s.
    Posicionando,
    /// My turn to shoot.
    MinhaVez,
    /// I shot; waiting for the `RESULTADO`.
    AguardandoResultado,
    /// The peer's turn to shoot.
    VezDoOutro,
    /// The connection dropped mid-game; waiting to resume.
    Pausado,
    /// Someone won; exchanging and checking `FROTA`.
    Fim,
    /// Over. Every further input is ignored.
    Encerrado,
}

impl fmt::Display for Phase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// Read-only snapshot of the game for the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameView {
    pub role: Role,
    pub nickname: String,
    /// Known once the peer's `OLA` has arrived.
    pub peer_nickname: Option<String>,
    pub phase: Phase,
    /// My board, once the fleet is placed.
    pub own: Option<OwnBoardView>,
    pub target: TargetBoardView,
    /// I have placed my fleet (`PRONTO` is sent as soon as the handshake allows).
    pub fleet_placed: bool,
    /// The peer has sent `PRONTO`.
    pub peer_ready: bool,
}

/// One player's side of the game.
#[derive(Debug, Clone)]
pub struct Game {
    role: Role,
    nickname: String,
    phase: Phase,
    peer_nickname: Option<String>,
    own: Option<OwnBoard>,
    target: TargetBoard,
    pronto_sent: bool,
    peer_ready: bool,
}

impl Game {
    pub fn new(role: Role, nickname: impl Into<String>) -> Self {
        Self {
            role,
            nickname: nickname.into(),
            phase: Phase::Conectando,
            peer_nickname: None,
            own: None,
            target: TargetBoard::new(),
            pronto_sent: false,
            peer_ready: false,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn view(&self) -> GameView {
        GameView {
            role: self.role,
            nickname: self.nickname.clone(),
            peer_nickname: self.peer_nickname.clone(),
            phase: self.phase,
            own: self.own.as_ref().map(OwnBoard::view),
            target: self.target.view(),
            fleet_placed: self.own.is_some(),
            peer_ready: self.peer_ready,
        }
    }

    /// Applies one input and returns what to do about it.
    pub fn handle(&mut self, input: Input) -> Vec<Output> {
        let mut out = Vec::new();
        if self.phase == Phase::Encerrado {
            out.push(log(
                LogLevel::Debug,
                format!("game over, ignoring {input:?}"),
            ));
            return out;
        }
        match input {
            Input::Connected => self.on_connected(&mut out),
            Input::Received(message) => self.on_message(message, &mut out),
            Input::Malformed(detail) => {
                out.push(log(LogLevel::Warn, format!("malformed line: {detail}")));
                out.push(Output::Send(Message::Erro(ErrorReason::Invalida)));
            }
            Input::PlaceFleet(fleet) => self.on_place_fleet(fleet, &mut out),
            Input::Quit => {
                out.push(log(LogLevel::Info, "player quit".into()));
                self.close(true, "you left the game", &mut out);
            }
            Input::ConnectionLost if self.before_game() => {
                out.push(log(
                    LogLevel::Warn,
                    format!("connection lost in {}", self.phase),
                ));
                self.close(false, "connection lost before the game started", &mut out);
            }
            other => out.push(log(
                LogLevel::Debug,
                format!("{other:?} not handled in {}", self.phase),
            )),
        }
        out
    }

    fn before_game(&self) -> bool {
        matches!(self.phase, Phase::Conectando | Phase::Posicionando)
    }

    fn on_connected(&mut self, out: &mut Vec<Output>) {
        if self.phase != Phase::Conectando {
            out.push(log(
                LogLevel::Warn,
                format!("Connected in {}, ignored", self.phase),
            ));
            return;
        }
        out.push(Output::Send(Message::ola(self.nickname.clone())));
    }

    fn on_message(&mut self, message: Message, out: &mut Vec<Output>) {
        match (self.phase, message) {
            (_, Message::Tchau) => {
                out.push(log(LogLevel::Info, "peer said TCHAU".into()));
                self.close(false, "the opponent left the game", out);
            }
            (_, Message::Erro(reason)) => {
                out.push(log(
                    LogLevel::Warn,
                    format!("peer sent ERRO {reason} in {}", self.phase),
                ));
                out.push(Output::Ui(UiEvent::PeerError(reason)));
            }
            (Phase::Conectando, Message::Ola { version, nickname }) => {
                self.on_ola(version, nickname, out)
            }
            (Phase::Posicionando, Message::Pronto) if !self.peer_ready => {
                self.peer_ready = true;
                out.push(log(LogLevel::Info, "peer is ready".into()));
                out.push(Output::Ui(UiEvent::PeerReady));
                self.start_if_ready(out);
            }
            (phase, message) => {
                out.push(log(
                    LogLevel::Warn,
                    format!("{message} not allowed in {phase}"),
                ));
                out.push(Output::Send(Message::Erro(ErrorReason::Turno)));
            }
        }
    }

    fn on_ola(&mut self, version: u32, nickname: String, out: &mut Vec<Output>) {
        if version != PROTOCOL_VERSION {
            out.push(log(
                LogLevel::Error,
                format!(
                    "peer {nickname:?} speaks protocol version {version}, we speak {PROTOCOL_VERSION}"
                ),
            ));
            out.push(Output::Send(Message::Erro(ErrorReason::Versao)));
            let reason = format!("the opponent uses protocol version {version}");
            self.close(true, &reason, out);
            return;
        }
        out.push(log(LogLevel::Info, format!("peer is {nickname:?}")));
        self.peer_nickname = Some(nickname.clone());
        self.phase = Phase::Posicionando;
        out.push(Output::Ui(UiEvent::PeerJoined { nickname }));
        // The fleet may have been placed while the handshake was running.
        if self.own.is_some() {
            self.send_pronto(out);
        }
    }

    fn on_place_fleet(&mut self, fleet: Fleet, out: &mut Vec<Output>) {
        if !self.before_game() || self.own.is_some() {
            out.push(log(
                LogLevel::Warn,
                format!("PlaceFleet in {} ignored: fleet already placed", self.phase),
            ));
            return;
        }
        out.push(log(LogLevel::Info, "fleet placed".into()));
        self.own = Some(OwnBoard::new(fleet));
        if self.phase == Phase::Posicionando {
            self.send_pronto(out);
        }
        // In Conectando, PRONTO waits for the peer's OLA.
    }

    fn send_pronto(&mut self, out: &mut Vec<Output>) {
        self.pronto_sent = true;
        out.push(Output::Send(Message::Pronto));
        self.start_if_ready(out);
    }

    fn start_if_ready(&mut self, out: &mut Vec<Output>) {
        if !(self.pronto_sent && self.peer_ready) {
            return;
        }
        let my_turn = self.role == Role::Host;
        self.phase = if my_turn {
            Phase::MinhaVez
        } else {
            Phase::VezDoOutro
        };
        out.push(log(
            LogLevel::Info,
            format!("game started in {}", self.phase),
        ));
        out.push(Output::Ui(UiEvent::GameStarted { my_turn }));
    }

    /// Ends the game: optionally says `TCHAU`, then closes.
    fn close(&mut self, say_tchau: bool, reason: &str, out: &mut Vec<Output>) {
        if say_tchau {
            out.push(Output::Send(Message::Tchau));
        }
        out.push(Output::Close);
        out.push(Output::Ui(UiEvent::Closed {
            reason: reason.to_owned(),
        }));
        self.phase = Phase::Encerrado;
    }
}

fn log(level: LogLevel, text: String) -> Output {
    Output::Log(level, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet::Orientation::{Horizontal as H, Vertical as V};
    use crate::fleet::{Ship, ShipKind::*};
    use crate::protocol::parse;

    fn fleet() -> Fleet {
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

    fn recv(line: &str) -> Input {
        Input::Received(parse(line).unwrap())
    }

    /// The protocol lines among the outputs, as wire text.
    fn sent(out: &[Output]) -> Vec<String> {
        out.iter()
            .filter_map(|o| match o {
                Output::Send(m) => Some(m.to_string()),
                _ => None,
            })
            .collect()
    }

    fn ui(out: &[Output]) -> Vec<UiEvent> {
        out.iter()
            .filter_map(|o| match o {
                Output::Ui(e) => Some(e.clone()),
                _ => None,
            })
            .collect()
    }

    fn closes(out: &[Output]) -> bool {
        out.contains(&Output::Close)
    }

    /// Runs the inputs and returns all outputs of the last one.
    fn script(game: &mut Game, inputs: Vec<Input>) -> Vec<Output> {
        let mut last = Vec::new();
        for input in inputs {
            last = game.handle(input);
        }
        last
    }

    /// A game that has finished the handshake.
    fn after_handshake(role: Role) -> Game {
        let mut game = Game::new(role, "ana");
        script(&mut game, vec![Input::Connected, recv("OLA 1 beto")]);
        assert_eq!(game.phase(), Phase::Posicionando);
        game
    }

    #[test]
    fn connected_sends_ola_with_nickname() {
        let mut game = Game::new(Role::Host, "ana");
        let out = game.handle(Input::Connected);
        assert_eq!(sent(&out), ["OLA 1 ana"]);
        assert_eq!(game.phase(), Phase::Conectando);
    }

    #[test]
    fn peer_ola_moves_to_placement() {
        let mut game = Game::new(Role::Guest, "beto");
        game.handle(Input::Connected);
        let out = game.handle(recv("OLA 1 ana"));
        assert_eq!(sent(&out), Vec::<String>::new());
        assert_eq!(
            ui(&out),
            [UiEvent::PeerJoined {
                nickname: "ana".into()
            }]
        );
        assert_eq!(game.phase(), Phase::Posicionando);
        assert_eq!(game.view().peer_nickname.as_deref(), Some("ana"));
    }

    #[test]
    fn wrong_version_is_rejected_and_closed() {
        let mut game = Game::new(Role::Host, "ana");
        game.handle(Input::Connected);
        let out = game.handle(recv("OLA 2 beto"));
        assert_eq!(sent(&out), ["ERRO versao", "TCHAU"]);
        // TCHAU is sent before the connection closes.
        let tchau = out.iter().position(|o| *o == Output::Send(Message::Tchau));
        let close = out.iter().position(|o| *o == Output::Close);
        assert!(tchau < close);
        assert!(matches!(&ui(&out)[..], [UiEvent::Closed { .. }]));
        assert!(
            out.iter()
                .any(|o| matches!(o, Output::Log(LogLevel::Error, t) if t.contains("version 2")))
        );
        assert_eq!(game.phase(), Phase::Encerrado);
        assert_eq!(game.view().peer_nickname, None);
    }

    #[test]
    fn nothing_happens_after_the_game_is_over() {
        let mut game = Game::new(Role::Host, "ana");
        script(&mut game, vec![Input::Connected, recv("OLA 2 beto")]);
        for input in [recv("PRONTO"), Input::PlaceFleet(fleet()), Input::Quit] {
            let out = game.handle(input);
            assert!(sent(&out).is_empty() && !closes(&out), "{out:?}");
        }
        assert_eq!(game.phase(), Phase::Encerrado);
    }

    #[test]
    fn place_fleet_sends_pronto_and_waits_for_peer() {
        let mut game = after_handshake(Role::Host);
        let out = game.handle(Input::PlaceFleet(fleet()));
        assert_eq!(sent(&out), ["PRONTO"]);
        assert_eq!(game.phase(), Phase::Posicionando);
        assert!(game.view().fleet_placed);
        assert!(!game.view().peer_ready);
    }

    #[test]
    fn host_starts_in_minha_vez_when_peer_is_ready_last() {
        let mut game = after_handshake(Role::Host);
        game.handle(Input::PlaceFleet(fleet()));
        let out = game.handle(recv("PRONTO"));
        assert_eq!(sent(&out), Vec::<String>::new());
        assert_eq!(
            ui(&out),
            [UiEvent::PeerReady, UiEvent::GameStarted { my_turn: true }]
        );
        assert_eq!(game.phase(), Phase::MinhaVez);
    }

    #[test]
    fn guest_starts_in_vez_do_outro_when_it_is_ready_last() {
        let mut game = after_handshake(Role::Guest);
        let out = game.handle(recv("PRONTO"));
        assert_eq!(ui(&out), [UiEvent::PeerReady]);
        assert_eq!(game.phase(), Phase::Posicionando);
        assert!(game.view().peer_ready);

        let out = game.handle(Input::PlaceFleet(fleet()));
        assert_eq!(sent(&out), ["PRONTO"]);
        assert_eq!(ui(&out), [UiEvent::GameStarted { my_turn: false }]);
        assert_eq!(game.phase(), Phase::VezDoOutro);
    }

    #[test]
    fn fleet_placed_during_handshake_waits_for_ola() {
        let mut game = Game::new(Role::Host, "ana");
        game.handle(Input::Connected);
        let out = game.handle(Input::PlaceFleet(fleet()));
        assert_eq!(
            sent(&out),
            Vec::<String>::new(),
            "PRONTO must not precede OLA"
        );

        let out = game.handle(recv("OLA 1 beto"));
        assert_eq!(sent(&out), ["PRONTO"]);
        let out = game.handle(recv("PRONTO"));
        assert_eq!(
            ui(&out),
            [UiEvent::PeerReady, UiEvent::GameStarted { my_turn: true }]
        );
    }

    #[test]
    fn full_handshake_between_two_games() {
        // Wire the two games together and deliver every message.
        let mut host = Game::new(Role::Host, "ana");
        let mut guest = Game::new(Role::Guest, "beto");
        let mut to_guest = sent(&host.handle(Input::Connected));
        let mut to_host = sent(&guest.handle(Input::Connected));
        to_guest.extend(sent(&host.handle(Input::PlaceFleet(fleet()))));
        to_host.extend(sent(&guest.handle(Input::PlaceFleet(fleet()))));
        while !(to_guest.is_empty() && to_host.is_empty()) {
            for line in std::mem::take(&mut to_guest) {
                to_host.extend(sent(&guest.handle(recv(&line))));
            }
            for line in std::mem::take(&mut to_host) {
                to_guest.extend(sent(&host.handle(recv(&line))));
            }
        }
        assert_eq!(host.phase(), Phase::MinhaVez);
        assert_eq!(guest.phase(), Phase::VezDoOutro);
        assert_eq!(host.view().peer_nickname.as_deref(), Some("beto"));
        assert_eq!(guest.view().peer_nickname.as_deref(), Some("ana"));
    }

    #[test]
    fn messages_out_of_order_get_erro_turno() {
        let mut game = Game::new(Role::Host, "ana");
        game.handle(Input::Connected);
        assert_eq!(sent(&game.handle(recv("PRONTO"))), ["ERRO turno"]);
        assert_eq!(sent(&game.handle(recv("TIRO 1 B7"))), ["ERRO turno"]);
        assert_eq!(game.phase(), Phase::Conectando);

        game.handle(recv("OLA 1 beto"));
        assert_eq!(sent(&game.handle(recv("OLA 1 beto"))), ["ERRO turno"]);
        assert_eq!(sent(&game.handle(recv("TIRO 1 B7"))), ["ERRO turno"]);
        game.handle(recv("PRONTO"));
        assert_eq!(
            sent(&game.handle(recv("PRONTO"))),
            ["ERRO turno"],
            "second PRONTO"
        );
        assert_eq!(game.phase(), Phase::Posicionando);
    }

    #[test]
    fn malformed_line_gets_erro_invalida() {
        let mut game = after_handshake(Role::Host);
        let out = game.handle(Input::Malformed("\"TIRO 1\": TIRO takes 2 field(s)".into()));
        assert_eq!(sent(&out), ["ERRO invalida"]);
        assert!(matches!(&out[0], Output::Log(LogLevel::Warn, t) if t.contains("TIRO 1")));
        assert_eq!(game.phase(), Phase::Posicionando);
    }

    #[test]
    fn peer_erro_is_shown_but_changes_nothing() {
        let mut game = after_handshake(Role::Host);
        let out = game.handle(recv("ERRO turno"));
        assert_eq!(sent(&out), Vec::<String>::new());
        assert_eq!(ui(&out), [UiEvent::PeerError(ErrorReason::Turno)]);
        assert_eq!(game.phase(), Phase::Posicionando);
    }

    #[test]
    fn second_place_fleet_is_ignored() {
        let mut game = after_handshake(Role::Host);
        game.handle(Input::PlaceFleet(fleet()));
        let out = game.handle(Input::PlaceFleet(fleet()));
        assert_eq!(sent(&out), Vec::<String>::new(), "PRONTO is sent once");
    }

    #[test]
    fn peer_tchau_closes_without_answering() {
        let mut game = after_handshake(Role::Guest);
        let out = game.handle(recv("TCHAU"));
        assert_eq!(sent(&out), Vec::<String>::new());
        assert!(closes(&out));
        assert_eq!(game.phase(), Phase::Encerrado);
    }

    #[test]
    fn quit_says_tchau_and_closes() {
        let mut game = Game::new(Role::Host, "ana");
        game.handle(Input::Connected);
        let out = game.handle(Input::Quit);
        assert_eq!(sent(&out), ["TCHAU"]);
        assert!(closes(&out));
        assert_eq!(game.phase(), Phase::Encerrado);
    }

    #[test]
    fn connection_lost_before_the_game_ends_it() {
        let mut game = after_handshake(Role::Guest);
        let out = game.handle(Input::ConnectionLost);
        assert!(sent(&out).is_empty());
        assert!(closes(&out));
        assert!(matches!(&ui(&out)[..], [UiEvent::Closed { .. }]));
        assert_eq!(game.phase(), Phase::Encerrado);
    }

    #[test]
    fn view_reflects_the_game() {
        let mut game = Game::new(Role::Guest, "beto");
        let view = game.view();
        assert_eq!((view.role, view.nickname.as_str()), (Role::Guest, "beto"));
        assert_eq!(view.phase, Phase::Conectando);
        assert!(view.own.is_none() && !view.fleet_placed && !view.peer_ready);

        script(
            &mut game,
            vec![
                Input::Connected,
                recv("OLA 1 ana"),
                Input::PlaceFleet(fleet()),
            ],
        );
        let view = game.view();
        assert_eq!(view.phase, Phase::Posicionando);
        let own = view.own.expect("own board after placement");
        assert_eq!(own.ships_afloat(), 6);
        assert!(view.fleet_placed);
    }
}
