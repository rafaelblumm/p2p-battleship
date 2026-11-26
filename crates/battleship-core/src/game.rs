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
//! MinhaVez ──Shoot / send TIRO──► AguardandoResultado ──RESULTADO──► VezDoOutro
//! VezDoOutro ──TIRO / send RESULTADO──► MinhaVez
//! a RESULTADO with FIM, sent or received ──► Fim
//! ```
//!
//! Seq bookkeeping: `my_seq` is the last `TIRO` seq I sent, `peer_seq` the
//! last one I accepted. Every `RESULTADO` I send is cached by seq, so a
//! retransmitted `TIRO` gets the same answer again and is never applied
//! twice. A `RESULTADO` that does not answer my pending `TIRO` is a late
//! duplicate: it is logged and ignored, never answered with `ERRO`, so the
//! two sides cannot get into an error ping-pong.
//!
//! Handled in every state: a malformed line gets `ERRO invalida`; a message
//! the current state does not allow gets `ERRO turno`; an `ERRO` received is
//! logged and shown but changes nothing; `TCHAU` received or `Quit` ends the
//! game. Before the game starts there is nothing to resume, so a lost
//! connection ends it too.

use std::collections::BTreeMap;
use std::fmt;

use crate::board::{OwnBoard, OwnBoardView, TargetBoard, TargetBoardView};
use crate::coord::Coord;
use crate::fleet::Fleet;
use crate::protocol::{ErrorReason, Message, PROTOCOL_VERSION, ShotResult};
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
    /// I fired: the `TIRO` with this seq went out.
    ShotFired { seq: u32, coord: Coord },
    /// The answer to my shot at `coord`.
    ShotAnswered { coord: Coord, result: ShotResult },
    /// The peer shot at `coord` on my board and I answered `result`.
    ShotReceived { coord: Coord, result: ShotResult },
    /// A `Shoot` was refused locally; nothing was sent.
    ShotRejected { coord: Coord, reason: ShotRejection },
    /// The peer sent `ERRO`.
    PeerError(ErrorReason),
    /// The game is over and the connection is closing.
    Closed { reason: String },
}

/// Why the game refused the player's shot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShotRejection {
    /// It is not my turn, or my last shot is still unanswered.
    NotYourTurn,
    /// I already shot at that square.
    AlreadyShot,
}

impl fmt::Display for ShotRejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ShotRejection::NotYourTurn => "not your turn",
            ShotRejection::AlreadyShot => "you already shot there",
        })
    }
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
    /// My shot waiting for its `RESULTADO`, if any.
    pub pending_shot: Option<Coord>,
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
    /// Last `TIRO` seq I sent (0: none yet).
    my_seq: u32,
    /// My `TIRO` still waiting for its `RESULTADO`: (seq, coord).
    pending: Option<(u32, Coord)>,
    /// Last `TIRO` seq from the peer that I accepted (0: none yet).
    peer_seq: u32,
    /// Every `RESULTADO` I sent, by seq, with the square it answered.
    answered: BTreeMap<u32, (Coord, ShotResult)>,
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
            my_seq: 0,
            pending: None,
            peer_seq: 0,
            answered: BTreeMap::new(),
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
            pending_shot: self.pending.map(|(_, coord)| coord),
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
            Input::Shoot(coord) => self.on_shoot(coord, &mut out),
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

    /// The fleets are placed and shots may still be in flight.
    fn in_game(&self) -> bool {
        matches!(
            self.phase,
            Phase::MinhaVez | Phase::AguardandoResultado | Phase::VezDoOutro | Phase::Fim
        )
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
            (_, Message::Tiro { seq, coord }) if self.in_game() => self.on_tiro(seq, coord, out),
            (_, Message::Resultado { seq, result }) if self.in_game() => {
                self.on_resultado(seq, result, out)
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

    fn on_shoot(&mut self, coord: Coord, out: &mut Vec<Output>) {
        let rejection = if self.phase != Phase::MinhaVez {
            Some(ShotRejection::NotYourTurn)
        } else if self.target.is_shot(coord) {
            Some(ShotRejection::AlreadyShot)
        } else {
            None
        };
        if let Some(reason) = rejection {
            out.push(log(
                LogLevel::Debug,
                format!("shot at {coord} refused in {}: {reason}", self.phase),
            ));
            out.push(Output::Ui(UiEvent::ShotRejected { coord, reason }));
            return;
        }
        self.my_seq += 1;
        let seq = self.my_seq;
        self.pending = Some((seq, coord));
        self.phase = Phase::AguardandoResultado;
        out.push(Output::Send(Message::Tiro { seq, coord }));
        out.push(Output::Ui(UiEvent::ShotFired { seq, coord }));
    }

    fn on_resultado(&mut self, seq: u32, result: ShotResult, out: &mut Vec<Output>) {
        let pending = match self.pending {
            Some((pending_seq, coord)) if pending_seq == seq => coord,
            _ => {
                // A late duplicate (the answer to a retransmission) or an
                // answer to a TIRO never sent. Never answered with ERRO.
                let waiting = match self.pending {
                    Some((s, c)) => format!("waiting for seq {s} ({c})"),
                    None => "no shot pending".into(),
                };
                out.push(log(
                    LogLevel::Info,
                    format!(
                        "ignoring stale RESULTADO {seq} {result}: {waiting}, my_seq {}",
                        self.my_seq
                    ),
                ));
                return;
            }
        };
        self.pending = None;
        if let Err(e) = self.target.record(seq, pending, result) {
            // Cannot happen: on_shoot refuses squares already shot.
            out.push(log(LogLevel::Error, format!("RESULTADO {seq}: {e}")));
        }
        out.push(log(
            LogLevel::Info,
            format!("shot {seq} at {pending}: {result}"),
        ));
        out.push(Output::Ui(UiEvent::ShotAnswered {
            coord: pending,
            result,
        }));
        self.phase = if result.is_fim() {
            Phase::Fim
        } else {
            Phase::VezDoOutro
        };
    }

    fn on_tiro(&mut self, seq: u32, coord: Coord, out: &mut Vec<Output>) {
        // A seq already answered: the peer missed my RESULTADO and resent.
        if let Some(&(answered_at, result)) = self.answered.get(&seq) {
            let note = if answered_at == coord {
                String::new()
            } else {
                format!(" (it now says {coord}, the original was {answered_at})")
            };
            out.push(log(
                LogLevel::Info,
                format!("TIRO {seq} repeated{note}: resending RESULTADO {seq} {result}"),
            ));
            out.push(Output::Send(Message::Resultado { seq, result }));
            return;
        }
        if seq <= self.peer_seq {
            out.push(log(
                LogLevel::Warn,
                format!(
                    "TIRO {seq} {coord}: old seq with no answer on record (peer_seq {})",
                    self.peer_seq
                ),
            ));
            out.push(Output::Send(Message::Erro(ErrorReason::Invalida)));
            return;
        }
        if self.phase != Phase::VezDoOutro {
            out.push(log(
                LogLevel::Warn,
                format!("TIRO {seq} {coord} not allowed in {}", self.phase),
            ));
            out.push(Output::Send(Message::Erro(ErrorReason::Turno)));
            return;
        }
        if seq != self.peer_seq + 1 {
            out.push(log(
                LogLevel::Warn,
                format!(
                    "TIRO {seq}: expected seq {}, accepting anyway",
                    self.peer_seq + 1
                ),
            ));
        }
        let own = self.own.as_mut().expect("in game, so the fleet is placed");
        let result = match own.receive_shot(seq, coord) {
            Ok(result) => result,
            Err(e) => {
                out.push(log(LogLevel::Warn, format!("TIRO {seq}: {e}")));
                out.push(Output::Send(Message::Erro(ErrorReason::Repetida)));
                return;
            }
        };
        self.peer_seq = seq;
        self.answered.insert(seq, (coord, result));
        out.push(log(
            LogLevel::Info,
            format!("peer shot {seq} at {coord}: {result}"),
        ));
        out.push(Output::Send(Message::Resultado { seq, result }));
        out.push(Output::Ui(UiEvent::ShotReceived { coord, result }));
        self.phase = if result.is_fim() {
            Phase::Fim
        } else {
            Phase::MinhaVez
        };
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

    // ── Turns, seq tracking and error replies ──────────────────────────────
    // Fleet: PA A1-A5, EN B1-B4, CR J8-J10, CR C4-E4, DE I1-J1, DE E6-F6.

    fn c(s: &str) -> Coord {
        s.parse().unwrap()
    }

    /// A game whose fleets are placed: the host is in MinhaVez, the guest in
    /// VezDoOutro.
    fn started(role: Role) -> Game {
        let mut game = after_handshake(role);
        script(&mut game, vec![Input::PlaceFleet(fleet()), recv("PRONTO")]);
        game
    }

    fn logs(out: &[Output], level: LogLevel) -> Vec<String> {
        out.iter()
            .filter_map(|o| match o {
                Output::Log(l, t) if *l == level => Some(t.clone()),
                _ => None,
            })
            .collect()
    }

    fn own_shots(game: &Game) -> usize {
        game.own.as_ref().unwrap().shots().len()
    }

    #[test]
    fn shoot_sends_tiro_and_waits() {
        let mut game = started(Role::Host);
        assert_eq!(game.phase(), Phase::MinhaVez);
        let out = game.handle(Input::Shoot(c("B7")));
        assert_eq!(sent(&out), ["TIRO 1 B7"]);
        assert_eq!(
            ui(&out),
            [UiEvent::ShotFired {
                seq: 1,
                coord: c("B7")
            }]
        );
        assert_eq!(game.phase(), Phase::AguardandoResultado);
        assert_eq!(game.view().pending_shot, Some(c("B7")));
    }

    #[test]
    fn resultado_records_the_answer_and_passes_the_turn() {
        let mut game = started(Role::Host);
        game.handle(Input::Shoot(c("B7")));
        let out = game.handle(recv("RESULTADO 1 AGUA"));
        assert!(sent(&out).is_empty());
        assert_eq!(
            ui(&out),
            [UiEvent::ShotAnswered {
                coord: c("B7"),
                result: ShotResult::Agua
            }]
        );
        assert_eq!(game.phase(), Phase::VezDoOutro);
        let view = game.view();
        assert_eq!(view.pending_shot, None);
        assert_eq!(view.target.cell(c("B7")), crate::board::TargetCell::Miss);
    }

    #[test]
    fn seqs_count_up_from_one() {
        let mut game = started(Role::Host);
        let mut fired = Vec::new();
        for (i, (sq, theirs)) in [("B7", "C1"), ("B8", "C2"), ("B9", "C3")]
            .into_iter()
            .enumerate()
        {
            let seq = i + 1;
            fired.extend(sent(&game.handle(Input::Shoot(c(sq)))));
            game.handle(recv(&format!("RESULTADO {seq} AGUA")));
            game.handle(recv(&format!("TIRO {seq} {theirs}")));
        }
        assert_eq!(fired, ["TIRO 1 B7", "TIRO 2 B8", "TIRO 3 B9"]);
        assert_eq!(game.phase(), Phase::MinhaVez);
    }

    #[test]
    fn shooting_out_of_turn_is_refused_locally() {
        let mut guest = started(Role::Guest);
        let out = guest.handle(Input::Shoot(c("B7")));
        assert!(sent(&out).is_empty());
        assert_eq!(
            ui(&out),
            [UiEvent::ShotRejected {
                coord: c("B7"),
                reason: ShotRejection::NotYourTurn
            }]
        );

        let mut host = started(Role::Host);
        host.handle(Input::Shoot(c("B7")));
        let out = host.handle(Input::Shoot(c("B8")));
        assert!(sent(&out).is_empty(), "one shot at a time");
        assert_eq!(host.view().pending_shot, Some(c("B7")));
    }

    #[test]
    fn shooting_the_same_square_twice_is_refused_locally() {
        let mut game = started(Role::Host);
        script(
            &mut game,
            vec![
                Input::Shoot(c("B7")),
                recv("RESULTADO 1 AGUA"),
                recv("TIRO 1 J10"),
            ],
        );
        let out = game.handle(Input::Shoot(c("B7")));
        assert!(sent(&out).is_empty());
        assert_eq!(
            ui(&out),
            [UiEvent::ShotRejected {
                coord: c("B7"),
                reason: ShotRejection::AlreadyShot
            }]
        );
        assert_eq!(game.phase(), Phase::MinhaVez);
    }

    #[test]
    fn incoming_tiro_is_answered_from_the_own_board() {
        let mut game = started(Role::Guest);
        let out = game.handle(recv("TIRO 1 C4"));
        assert_eq!(sent(&out), ["RESULTADO 1 ACERTOU"]);
        assert_eq!(
            ui(&out),
            [UiEvent::ShotReceived {
                coord: c("C4"),
                result: ShotResult::Acertou
            }]
        );
        assert_eq!(game.phase(), Phase::MinhaVez);
        assert_eq!(
            game.view().own.unwrap().cell(c("C4")),
            crate::board::OwnCell::Hit(crate::fleet::ShipKind::CR)
        );
    }

    #[test]
    fn repeated_seq_gets_the_cached_answer_and_is_not_applied_twice() {
        let mut game = started(Role::Guest);
        game.handle(recv("TIRO 1 I1"));
        assert_eq!(game.phase(), Phase::MinhaVez);
        // My RESULTADO was lost; the peer resends while it is my turn.
        let out = game.handle(recv("TIRO 1 I1"));
        assert_eq!(sent(&out), ["RESULTADO 1 ACERTOU"]);
        assert!(ui(&out).is_empty());
        assert_eq!(game.phase(), Phase::MinhaVez, "turn unchanged");
        assert_eq!(own_shots(&game), 1, "the shot counted once");

        // Still answered the same way while I wait for my own RESULTADO.
        game.handle(Input::Shoot(c("B7")));
        assert_eq!(
            sent(&game.handle(recv("TIRO 1 I1"))),
            ["RESULTADO 1 ACERTOU"]
        );
        assert_eq!(game.phase(), Phase::AguardandoResultado);
    }

    #[test]
    fn repeated_seq_with_another_square_still_gets_the_cached_answer() {
        let mut game = started(Role::Guest);
        game.handle(recv("TIRO 1 G7"));
        let out = game.handle(recv("TIRO 1 C4"));
        assert_eq!(sent(&out), ["RESULTADO 1 AGUA"]);
        assert!(logs(&out, LogLevel::Info)[0].contains("the original was G7"));
        assert_eq!(own_shots(&game), 1);
    }

    #[test]
    fn new_seq_at_a_square_already_shot_gets_erro_repetida() {
        let mut game = started(Role::Guest);
        script(
            &mut game,
            vec![
                recv("TIRO 1 C4"),
                Input::Shoot(c("B7")),
                recv("RESULTADO 1 AGUA"),
            ],
        );
        let out = game.handle(recv("TIRO 2 C4"));
        assert_eq!(sent(&out), ["ERRO repetida"]);
        let warning = &logs(&out, LogLevel::Warn)[0];
        assert!(
            warning.contains("C4") && warning.contains("seq 1"),
            "{warning}"
        );
        assert_eq!(game.phase(), Phase::VezDoOutro, "still the peer's turn");
        assert_eq!(own_shots(&game), 1);
        // The rejected seq is free: the peer may use it for another square.
        assert_eq!(
            sent(&game.handle(recv("TIRO 2 D4"))),
            ["RESULTADO 2 ACERTOU"]
        );
    }

    #[test]
    fn new_tiro_out_of_turn_gets_erro_turno() {
        let mut host = started(Role::Host);
        let out = host.handle(recv("TIRO 1 C4"));
        assert_eq!(sent(&out), ["ERRO turno"]);
        assert!(logs(&out, LogLevel::Warn)[0].contains("MinhaVez"));
        host.handle(Input::Shoot(c("B7")));
        assert_eq!(sent(&host.handle(recv("TIRO 1 C4"))), ["ERRO turno"]);
        assert_eq!(host.phase(), Phase::AguardandoResultado);
        assert_eq!(own_shots(&host), 0);
    }

    #[test]
    fn seq_gap_is_accepted_with_a_warning() {
        let mut game = started(Role::Guest);
        let out = game.handle(recv("TIRO 3 G7"));
        assert_eq!(sent(&out), ["RESULTADO 3 AGUA"]);
        assert!(logs(&out, LogLevel::Warn)[0].contains("expected seq 1"));
    }

    #[test]
    fn old_seq_without_an_answer_gets_erro_invalida() {
        let mut game = started(Role::Guest);
        game.handle(recv("TIRO 3 G7")); // seqs 1 and 2 never answered
        game.handle(Input::Shoot(c("B7")));
        game.handle(recv("RESULTADO 1 AGUA"));
        assert_eq!(sent(&game.handle(recv("TIRO 2 G8"))), ["ERRO invalida"]);
        assert_eq!(game.phase(), Phase::VezDoOutro);
    }

    #[test]
    fn stale_resultado_is_logged_and_ignored() {
        let mut game = started(Role::Host);
        script(
            &mut game,
            vec![Input::Shoot(c("B7")), recv("RESULTADO 1 AGUA")],
        );
        // A duplicate answer to a retransmission, during the peer's turn.
        let out = game.handle(recv("RESULTADO 1 AGUA"));
        assert!(sent(&out).is_empty(), "never ERRO for a stale RESULTADO");
        assert!(logs(&out, LogLevel::Info)[0].contains("stale"));
        assert_eq!(game.phase(), Phase::VezDoOutro);

        // While waiting for seq 2: an old seq and one never sent.
        script(&mut game, vec![recv("TIRO 1 G7"), Input::Shoot(c("B8"))]);
        for line in ["RESULTADO 1 ACERTOU", "RESULTADO 9 AGUA"] {
            let out = game.handle(recv(line));
            assert!(sent(&out).is_empty() && ui(&out).is_empty(), "{line}");
            assert_eq!(game.phase(), Phase::AguardandoResultado);
            assert_eq!(game.view().pending_shot, Some(c("B8")));
        }
        assert_eq!(game.target.shots().len(), 1, "nothing recorded");
    }

    #[test]
    fn peer_erro_in_game_changes_nothing() {
        let mut game = started(Role::Host);
        game.handle(Input::Shoot(c("B7")));
        let out = game.handle(recv("ERRO repetida"));
        assert!(sent(&out).is_empty());
        assert_eq!(ui(&out), [UiEvent::PeerError(ErrorReason::Repetida)]);
        assert_eq!(game.phase(), Phase::AguardandoResultado);
        assert_eq!(game.view().pending_shot, Some(c("B7")));
    }

    #[test]
    fn malformed_and_out_of_place_messages_in_game() {
        let mut game = started(Role::Host);
        assert_eq!(
            sent(&game.handle(Input::Malformed("TIRO x".into()))),
            ["ERRO invalida"]
        );
        for line in ["PRONTO", "OLA 1 beto", "FROTA PA:A1:H"] {
            assert_eq!(sent(&game.handle(recv(line))), ["ERRO turno"], "{line}");
        }
        assert_eq!(game.phase(), Phase::MinhaVez);
    }

    #[test]
    fn fim_sent_moves_to_fim_and_repeats_are_still_answered() {
        let mut game = started(Role::Guest);
        let squares = [
            "A1", "A2", "A3", "A4", "A5", "B1", "B2", "B3", "B4", "J8", "J9", "J10", "C4", "D4",
            "E4", "I1", "J1", "E6", "F6",
        ];
        let mut out = Vec::new();
        for (i, sq) in squares.iter().enumerate() {
            let seq = i as u32 + 1;
            out = game.handle(recv(&format!("TIRO {seq} {sq}")));
            if seq < squares.len() as u32 {
                // My own shots in between: A1, A2, ..., each scripted as AGUA.
                game.handle(Input::Shoot(Coord::new(i / 10, i % 10).unwrap()));
                game.handle(recv(&format!("RESULTADO {seq} AGUA")));
            }
        }
        assert_eq!(sent(&out), ["RESULTADO 19 AFUNDOU DE FIM"]);
        assert_eq!(game.phase(), Phase::Fim);
        // The peer missed the final answer and resends.
        assert_eq!(
            sent(&game.handle(recv("TIRO 19 F6"))),
            ["RESULTADO 19 AFUNDOU DE FIM"]
        );
    }

    #[test]
    fn fim_received_moves_to_fim() {
        let mut game = started(Role::Host);
        game.handle(Input::Shoot(c("B7")));
        game.handle(recv("RESULTADO 1 AFUNDOU PA FIM"));
        assert_eq!(game.phase(), Phase::Fim);
        assert!(game.target.fim());
    }

    #[test]
    fn two_games_play_to_the_end_and_the_answers_check_out() {
        let mut host = started(Role::Host);
        let mut guest = started(Role::Guest);
        // The host walks the board row by row; the guest from the bottom up.
        let mut host_targets = Coord::all();
        let mut guest_targets = Coord::all().collect::<Vec<_>>().into_iter().rev();
        let deliver = |to: &mut Game, out: Vec<Output>| -> Vec<Output> {
            sent(&out)
                .iter()
                .flat_map(|line| to.handle(recv(line)))
                .collect()
        };
        for _ in 0..200 {
            let (shooter, other, targets): (&mut Game, &mut Game, &mut dyn Iterator<Item = Coord>) =
                if host.phase() == Phase::MinhaVez {
                    (&mut host, &mut guest, &mut host_targets)
                } else if guest.phase() == Phase::MinhaVez {
                    (&mut guest, &mut host, &mut guest_targets)
                } else {
                    break;
                };
            let tiro = shooter.handle(Input::Shoot(targets.next().unwrap()));
            let resultado = deliver(other, tiro);
            assert!(
                deliver(shooter, resultado)
                    .iter()
                    .all(|o| !matches!(o, Output::Send(_)))
            );
        }
        assert_eq!((host.phase(), guest.phase()), (Phase::Fim, Phase::Fim));
        // Each side's record of its shots is consistent with the other's fleet.
        let guest_fleet = guest.own.as_ref().unwrap().fleet().ships().to_vec();
        let host_fleet = host.own.as_ref().unwrap().fleet().ships().to_vec();
        assert_eq!(crate::verify::verify(&guest_fleet, host.target.shots()), []);
        assert_eq!(crate::verify::verify(&host_fleet, guest.target.shots()), []);
        assert!(host.target.fim() ^ guest.target.fim(), "exactly one winner");
    }
}
