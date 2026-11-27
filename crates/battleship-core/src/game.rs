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
//! a RESULTADO with FIM, sent or received ──► Fim: send FROTA
//! Fim ──peer's FROTA / verify, send TCHAU, Close──► Encerrado
//! ```
//!
//! In `Fim` each side reveals its fleet with `FROTA` and checks the peer's
//! against every `RESULTADO` the peer gave (see [`verify`]), then says
//! `TCHAU` and closes. A `TCHAU` received at any point ends the game.
//!
//! Seq bookkeeping: `my_seq` is the last `TIRO` seq I sent, `peer_seq` the
//! last one I accepted. Every `RESULTADO` I send is cached by seq, so a
//! retransmitted `TIRO` gets the same answer again and is never applied
//! twice. A `RESULTADO` that does not answer my pending `TIRO` is a late
//! duplicate: it is logged and ignored, never answered with `ERRO`, so the
//! two sides cannot get into an error ping-pong.
//!
//! Retransmission: every `TIRO` sent arms a result timer (the session picks
//! its length, 3 s). When it expires the same `TIRO` is resent and the timer
//! re-armed. If the timer expires again after [`MAX_RESENDS`] consecutive
//! resends, the game gives up on the connection ([`Output::ConnectionLost`])
//! but keeps the pending `TIRO`, to resend it once the connection is back.
//!
//! Pause and resume: a lost connection during the game moves any in-game
//! state to `Pausado`, remembering it. On `Reconnected` the host sends
//! `RETOMAR <my_seq> <peer_seq>`; the guest answers with its own. Then each
//! side resends only what the other is missing and returns to the saved state:
//!
//! * My pending `TIRO` is resent. If the peer's last received seq is below
//!   it, the `TIRO` itself was lost; otherwise its `RESULTADO` was, and the
//!   repeated seq makes the peer resend its cached answer. Either way exactly
//!   one message fixes it, and with nothing pending nothing is sent.
//! * Paused in `Fim`, my `FROTA` is resent (the peer may not have it). A
//!   `FROTA` that arrives while I still wait for the final `RESULTADO` is
//!   kept and checked once the game reaches `Fim`.
//!
//! Handled in every state: a malformed line gets `ERRO invalida`; a message
//! the current state does not allow gets `ERRO turno`; an `ERRO` received is
//! logged and shown but changes nothing; `TCHAU` received or `Quit` ends the
//! game. Before the game starts there is nothing to resume, so a lost
//! connection ends it.

use std::collections::BTreeMap;
use std::fmt;

use crate::board::{OwnBoard, OwnBoardView, TargetBoard, TargetBoardView};
use crate::coord::Coord;
use crate::fleet::{Fleet, Ship};
use crate::protocol::{ErrorReason, Message, PROTOCOL_VERSION, ShotResult};
use crate::role::Role;
use crate::verify::{Discrepancy, verify};

/// Resends of one `TIRO` without an answer before the connection counts as
/// lost. With a 3 s timer that is 15 s after the first resend.
pub const MAX_RESENDS: u32 = 5;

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
    /// The reconnection window ran out: the game is abandoned.
    ReconnectFailed,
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
    /// The connection looks dead although the socket has not reported it:
    /// close the socket and handle it like any other lost connection (feed
    /// back [`Input::ConnectionLost`] and reconnect). Unlike [`Output::Close`],
    /// the game is not over.
    ConnectionLost,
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
    /// The connection dropped; the game waits for it to come back.
    Paused,
    /// The connection is back and the game goes on where it stopped.
    Resumed,
    /// No answer to my shot yet: the same `TIRO` was sent again. `attempt`
    /// counts the resends of this shot, from 1 to [`MAX_RESENDS`].
    Resending {
        seq: u32,
        coord: Coord,
        attempt: u32,
    },
    /// The peer sent `ERRO`.
    PeerError(ErrorReason),
    /// Someone's last ship sank. My `FROTA` has been sent; the peer's is
    /// awaited.
    GameOver(GameOutcome),
    /// The peer's `FROTA` arrived and was checked against its answers.
    /// Empty means it played fair.
    Verified(Vec<Discrepancy>),
    /// The game is over and the connection is closing.
    Closed { reason: CloseReason },
}

/// Why the game ended. The UI words it for the player; `Display` is the
/// English text used in the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    /// The game was played to the end.
    Finished(GameOutcome),
    /// The player quit.
    PlayerQuit,
    /// The peer said `TCHAU` during the game.
    PeerLeft,
    /// The peer said `TCHAU` after the end but before revealing its fleet.
    PeerLeftWithoutFrota,
    /// The connection dropped before the game started (nothing to resume).
    ConnectionLostBeforeStart,
    /// The connection dropped mid-game and was not restored in time.
    ReconnectFailed,
    /// The peer's `OLA` named another protocol version.
    VersionMismatch { version: u32 },
}

impl fmt::Display for CloseReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CloseReason::Finished(GameOutcome::Won) => f.write_str("game over: you won"),
            CloseReason::Finished(GameOutcome::Lost) => f.write_str("game over: you lost"),
            CloseReason::PlayerQuit => f.write_str("you left the game"),
            CloseReason::PeerLeft => f.write_str("the opponent left the game"),
            CloseReason::PeerLeftWithoutFrota => {
                f.write_str("the opponent left without revealing its fleet")
            }
            CloseReason::ConnectionLostBeforeStart => {
                f.write_str("connection lost before the game started")
            }
            CloseReason::ReconnectFailed => {
                f.write_str("the connection could not be restored; game abandoned")
            }
            CloseReason::VersionMismatch { version } => {
                write!(f, "the opponent uses protocol version {version}")
            }
        }
    }
}

/// Who won.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameOutcome {
    /// I sank the peer's whole fleet (I received `FIM`).
    Won,
    /// The peer sank mine (I sent `FIM`).
    Lost,
}

/// Why the game refused the player's shot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShotRejection {
    /// It is not my turn, or my last shot is still unanswered.
    NotYourTurn,
    /// I already shot at that square.
    AlreadyShot,
    /// The game is paused until the connection is back.
    Paused,
}

impl fmt::Display for ShotRejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ShotRejection::NotYourTurn => "not your turn",
            ShotRejection::AlreadyShot => "you already shot there",
            ShotRejection::Paused => "the game is paused",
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
    /// Set once the last ship of either fleet sank.
    pub outcome: Option<GameOutcome>,
    /// The check of the peer's `FROTA`, once it arrived.
    pub verification: Option<Vec<Discrepancy>>,
    /// The peer's fleet as revealed in its `FROTA`, once it arrived.
    pub peer_fleet: Option<Vec<Ship>>,
    /// While `Pausado`: the phase the game resumes in.
    pub paused_from: Option<Phase>,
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
    ola_sent: bool,
    pronto_sent: bool,
    peer_ready: bool,
    /// Last `TIRO` seq I sent (0: none yet).
    my_seq: u32,
    /// My `TIRO` still waiting for its `RESULTADO`: (seq, coord).
    pending: Option<(u32, Coord)>,
    /// Consecutive resends of the pending `TIRO`.
    resends: u32,
    /// Last `TIRO` seq from the peer that I accepted (0: none yet).
    peer_seq: u32,
    /// Every `RESULTADO` I sent, by seq, with the square it answered.
    answered: BTreeMap<u32, (Coord, ShotResult)>,
    outcome: Option<GameOutcome>,
    verification: Option<Vec<Discrepancy>>,
    peer_fleet: Option<Vec<Ship>>,
    /// While `Pausado`: the phase to return to.
    paused_from: Option<Phase>,
    /// My `RETOMAR` for the current reconnection has been sent.
    retomar_sent: bool,
    /// The peer's `FROTA`, received before I reached `Fim`.
    early_frota: Option<Vec<Ship>>,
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
            ola_sent: false,
            pronto_sent: false,
            peer_ready: false,
            my_seq: 0,
            pending: None,
            resends: 0,
            peer_seq: 0,
            answered: BTreeMap::new(),
            outcome: None,
            verification: None,
            peer_fleet: None,
            paused_from: None,
            retomar_sent: false,
            early_frota: None,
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
            outcome: self.outcome,
            verification: self.verification.clone(),
            peer_fleet: self.peer_fleet.clone(),
            paused_from: self.paused_from,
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
            Input::ResultTimeout(seq) => self.on_result_timeout(seq, &mut out),
            Input::Quit => {
                out.push(log(LogLevel::Info, "player quit".into()));
                self.close(true, CloseReason::PlayerQuit, &mut out);
            }
            Input::ConnectionLost if self.before_game() => {
                out.push(log(
                    LogLevel::Warn,
                    format!("connection lost in {}", self.phase),
                ));
                self.close(false, CloseReason::ConnectionLostBeforeStart, &mut out);
            }
            Input::ConnectionLost if self.in_game() => self.pause(&mut out),
            Input::Reconnected if self.phase == Phase::Pausado => self.on_reconnected(&mut out),
            Input::ReconnectFailed if self.phase == Phase::Pausado => {
                out.push(log(
                    LogLevel::Warn,
                    "could not reconnect in time, abandoning the game".into(),
                ));
                self.close(false, CloseReason::ReconnectFailed, &mut out);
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
        // The peer's OLA may already have arrived (Posicionando).
        if !self.before_game() || self.ola_sent {
            out.push(log(
                LogLevel::Warn,
                format!("Connected in {}, ignored", self.phase),
            ));
            return;
        }
        self.ola_sent = true;
        out.push(Output::Send(Message::ola(self.nickname.clone())));
        self.send_pronto_if_due(out);
    }

    fn on_message(&mut self, message: Message, out: &mut Vec<Output>) {
        match (self.phase, message) {
            (phase, Message::Tchau) => {
                out.push(log(LogLevel::Info, format!("peer said TCHAU in {phase}")));
                let reason = if phase == Phase::Fim {
                    CloseReason::PeerLeftWithoutFrota
                } else {
                    CloseReason::PeerLeft
                };
                self.close(false, reason, out);
            }
            (Phase::Fim, Message::Frota(ships)) => self.on_frota(ships, out),
            // The peer reached Fim first: its RESULTADO FIM is on the way.
            (Phase::AguardandoResultado, Message::Frota(ships)) if self.early_frota.is_none() => {
                out.push(log(
                    LogLevel::Warn,
                    "FROTA before the final RESULTADO, keeping it for later".into(),
                ));
                self.early_frota = Some(ships);
            }
            (
                Phase::Pausado,
                Message::Retomar {
                    last_sent,
                    last_received,
                },
            ) => self.on_retomar(last_sent, last_received, out),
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
            self.close(true, CloseReason::VersionMismatch { version }, out);
            return;
        }
        out.push(log(LogLevel::Info, format!("peer is {nickname:?}")));
        self.peer_nickname = Some(nickname.clone());
        self.phase = Phase::Posicionando;
        out.push(Output::Ui(UiEvent::PeerJoined { nickname }));
        // The fleet may have been placed while the handshake was running.
        self.send_pronto_if_due(out);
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
        self.send_pronto_if_due(out);
    }

    /// Sends PRONTO once the fleet is placed and both OLAs have gone by:
    /// PRONTO never precedes either side's OLA.
    fn send_pronto_if_due(&mut self, out: &mut Vec<Output>) {
        let due = self.phase == Phase::Posicionando
            && self.ola_sent
            && self.own.is_some()
            && !self.pronto_sent;
        if !due {
            return;
        }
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
        let rejection = if self.phase == Phase::Pausado {
            Some(ShotRejection::Paused)
        } else if self.phase != Phase::MinhaVez {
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
        self.resends = 0;
        out.push(Output::Send(Message::Tiro { seq, coord }));
        out.push(Output::ArmTimer(seq));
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
        out.push(Output::CancelTimer(seq));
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
        if result.is_fim() {
            self.enter_fim(GameOutcome::Won, out);
        } else {
            self.phase = Phase::VezDoOutro;
        }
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
        if result.is_fim() {
            self.enter_fim(GameOutcome::Lost, out);
        } else {
            self.phase = Phase::MinhaVez;
        }
    }

    /// The last ship sank: reveal my fleet and wait for the peer's.
    fn enter_fim(&mut self, outcome: GameOutcome, out: &mut Vec<Output>) {
        self.phase = Phase::Fim;
        self.outcome = Some(outcome);
        out.push(log(LogLevel::Info, format!("game over: {outcome:?}")));
        out.push(Output::Ui(UiEvent::GameOver(outcome)));
        let ships = self
            .own
            .as_ref()
            .expect("in game, so the fleet is placed")
            .fleet()
            .ships()
            .to_vec();
        out.push(Output::Send(Message::Frota(ships)));
        if let Some(ships) = self.early_frota.take() {
            self.on_frota(ships, out);
        }
    }

    fn pause(&mut self, out: &mut Vec<Output>) {
        let prev = self.phase;
        out.push(log(
            LogLevel::Warn,
            format!(
                "connection lost in {prev} (my_seq {}, peer_seq {}), pausing",
                self.my_seq, self.peer_seq
            ),
        ));
        if let Some((seq, _)) = self.pending {
            // No connection to resend on; re-armed after RETOMAR.
            out.push(Output::CancelTimer(seq));
        }
        self.resends = 0;
        self.paused_from = Some(prev);
        self.retomar_sent = false;
        self.phase = Phase::Pausado;
        out.push(Output::Ui(UiEvent::Paused));
    }

    fn on_reconnected(&mut self, out: &mut Vec<Output>) {
        if self.role == Role::Host {
            out.push(log(LogLevel::Info, "reconnected, sending RETOMAR".into()));
            self.send_retomar(out);
        } else {
            out.push(log(
                LogLevel::Info,
                "reconnected, waiting for the host's RETOMAR".into(),
            ));
        }
    }

    fn send_retomar(&mut self, out: &mut Vec<Output>) {
        if self.retomar_sent {
            return;
        }
        self.retomar_sent = true;
        out.push(Output::Send(Message::Retomar {
            last_sent: self.my_seq,
            last_received: self.peer_seq,
        }));
    }

    /// The peer's `RETOMAR`: answer it if I have not sent mine (guest),
    /// resend what the peer is missing and resume.
    fn on_retomar(&mut self, peer_sent: u32, peer_received: u32, out: &mut Vec<Output>) {
        out.push(log(
            LogLevel::Info,
            format!(
                "peer RETOMAR {peer_sent} {peer_received}; mine: my_seq {}, peer_seq {}",
                self.my_seq, self.peer_seq
            ),
        ));
        self.send_retomar(out);
        if peer_received > self.my_seq || peer_sent < self.peer_seq {
            out.push(log(
                LogLevel::Warn,
                "RETOMAR numbers do not match my state; resuming anyway".into(),
            ));
        }
        if peer_sent > self.peer_seq {
            out.push(log(
                LogLevel::Info,
                format!("peer's TIRO {peer_sent} never arrived; the peer resends it"),
            ));
        }
        let prev = self.paused_from.take().expect("Pausado has a saved phase");
        self.phase = prev;
        out.push(log(LogLevel::Info, format!("resuming in {prev}")));
        out.push(Output::Ui(UiEvent::Resumed));

        if let Some((seq, coord)) = self.pending {
            let lost = if peer_received < seq {
                "the TIRO"
            } else {
                "its RESULTADO"
            };
            out.push(log(
                LogLevel::Info,
                format!("TIRO {seq} {coord}: {lost} was lost, resending the TIRO"),
            ));
            out.push(Output::Send(Message::Tiro { seq, coord }));
            out.push(Output::ArmTimer(seq));
        }
        if prev == Phase::Fim {
            let ships = self.own.as_ref().expect("in game").fleet().ships().to_vec();
            out.push(log(LogLevel::Info, "resending FROTA".into()));
            out.push(Output::Send(Message::Frota(ships)));
        }
    }

    /// The peer revealed its fleet: check it, report, say goodbye.
    fn on_frota(&mut self, ships: Vec<Ship>, out: &mut Vec<Output>) {
        let found = verify(&ships, self.target.shots());
        if found.is_empty() {
            out.push(log(
                LogLevel::Info,
                "peer's FROTA matches all its answers".into(),
            ));
        }
        for d in &found {
            out.push(log(LogLevel::Warn, format!("FROTA check: {d}")));
        }
        self.verification = Some(found.clone());
        self.peer_fleet = Some(ships);
        out.push(Output::Ui(UiEvent::Verified(found)));
        let outcome = self.outcome.expect("Fim has an outcome");
        self.close(true, CloseReason::Finished(outcome), out);
    }

    fn on_result_timeout(&mut self, seq: u32, out: &mut Vec<Output>) {
        let coord = match self.pending {
            Some((pending_seq, coord))
                if pending_seq == seq && self.phase == Phase::AguardandoResultado =>
            {
                coord
            }
            // The RESULTADO arrived just before the timer fired, or the game
            // moved on (e.g. paused): nothing to resend.
            _ => {
                out.push(log(
                    LogLevel::Debug,
                    format!("stale timeout for seq {seq} in {}", self.phase),
                ));
                return;
            }
        };
        if self.resends >= MAX_RESENDS {
            out.push(log(
                LogLevel::Warn,
                format!(
                    "TIRO {seq} {coord}: no answer after {MAX_RESENDS} resends, connection lost"
                ),
            ));
            // Keep the pending TIRO; it is resent once the connection is back.
            self.resends = 0;
            out.push(Output::ConnectionLost);
            return;
        }
        self.resends += 1;
        let attempt = self.resends;
        out.push(log(
            LogLevel::Warn,
            format!("no answer to TIRO {seq} {coord}, resending ({attempt}/{MAX_RESENDS})"),
        ));
        out.push(Output::Send(Message::Tiro { seq, coord }));
        out.push(Output::ArmTimer(seq));
        out.push(Output::Ui(UiEvent::Resending {
            seq,
            coord,
            attempt,
        }));
    }

    /// Ends the game: optionally says `TCHAU`, then closes.
    fn close(&mut self, say_tchau: bool, reason: CloseReason, out: &mut Vec<Output>) {
        if let Some((seq, _)) = self.pending {
            out.push(Output::CancelTimer(seq));
        }
        if say_tchau {
            out.push(Output::Send(Message::Tchau));
        }
        out.push(Output::Close);
        out.push(log(LogLevel::Info, format!("game closed: {reason}")));
        out.push(Output::Ui(UiEvent::Closed { reason }));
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
    fn peer_ola_before_connected_still_gets_our_ola_first() {
        let mut game = Game::new(Role::Guest, "beto");
        game.handle(recv("OLA 1 ana"));
        assert_eq!(game.phase(), Phase::Posicionando);
        let out = game.handle(Input::PlaceFleet(fleet()));
        assert!(sent(&out).is_empty(), "PRONTO must not precede our OLA");
        let out = game.handle(Input::Connected);
        assert_eq!(sent(&out), ["OLA 1 beto", "PRONTO"]);
        assert!(
            sent(&game.handle(Input::Connected)).is_empty(),
            "OLA only once"
        );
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
        assert_eq!(
            sent(&out),
            [
                "RESULTADO 19 AFUNDOU DE FIM",
                "FROTA PA:A1:H EN:B1:H CR:J8:H CR:C4:V DE:I1:V DE:E6:V",
            ]
        );
        assert_eq!(ui(&out)[1], UiEvent::GameOver(GameOutcome::Lost));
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

    // ── End of game ────────────────────────────────────────────────────────

    /// A host that has just won with its first shot (scripted FIM).
    fn host_that_won() -> Game {
        let mut game = started(Role::Host);
        game.handle(Input::Shoot(c("B7")));
        let out = game.handle(recv("RESULTADO 1 AFUNDOU DE FIM"));
        assert_eq!(
            sent(&out),
            ["FROTA PA:A1:H EN:B1:H CR:J8:H CR:C4:V DE:I1:V DE:E6:V"]
        );
        assert_eq!(game.phase(), Phase::Fim);
        game
    }

    #[test]
    fn fim_received_reveals_my_fleet_and_waits() {
        let game = host_that_won();
        let view = game.view();
        assert_eq!(view.outcome, Some(GameOutcome::Won));
        assert_eq!(view.verification, None);
    }

    #[test]
    fn peer_frota_is_verified_then_tchau_and_close() {
        let mut game = host_that_won();
        // The peer said "AFUNDOU DE FIM" at B7, but its FROTA puts a DE at
        // B7-B8 and B8 was never hit: one discrepancy.
        let out = game.handle(recv(
            "FROTA PA:J1:H EN:H1:H CR:F1:H CR:D1:H DE:B7:H DE:A9:H",
        ));
        let Some(UiEvent::Verified(found)) = ui(&out).into_iter().next() else {
            panic!("{out:?}")
        };
        assert_eq!(
            found.iter().map(ToString::to_string).collect::<Vec<_>>(),
            ["shot 1: AFUNDOU DE FIM at B7 but DE still had squares not hit (expected ACERTOU)"]
        );
        assert_eq!(sent(&out), ["TCHAU"]);
        let tchau = out.iter().position(|o| *o == Output::Send(Message::Tchau));
        assert!(tchau < out.iter().position(|o| *o == Output::Close));
        assert_eq!(game.phase(), Phase::Encerrado);
        assert_eq!(game.view().verification, Some(found));
        assert!(matches!(
            ui(&out).last(),
            Some(UiEvent::Closed {
                reason: CloseReason::Finished(GameOutcome::Won)
            })
        ));
    }

    #[test]
    fn invalid_frota_is_reported_even_when_the_answers_match() {
        let mut game = started(Role::Guest);
        script(
            &mut game,
            vec![
                recv("TIRO 1 G7"),
                Input::Shoot(c("B7")),
                recv("RESULTADO 1 ACERTOU"),
                recv("TIRO 2 G8"),
                Input::Shoot(c("B8")),
            ],
        );
        let out = game.handle(recv("RESULTADO 2 AFUNDOU DE FIM"));
        assert_eq!(ui(&out).last(), Some(&UiEvent::GameOver(GameOutcome::Won)));
        // A lone DE at B7-B8 explains both answers, but is not a fleet.
        let out = game.handle(recv("FROTA DE:B7:H"));
        let Some(UiEvent::Verified(found)) = ui(&out).into_iter().next() else {
            panic!("{out:?}")
        };
        assert!(
            matches!(&found[..], [Discrepancy::InvalidFleet(_)]),
            "{found:?}"
        );
        assert_eq!(sent(&out), ["TCHAU"]);
    }

    #[test]
    fn frota_before_the_end_gets_erro_turno() {
        let mut game = started(Role::Host);
        let out = game.handle(recv("FROTA PA:A1:H"));
        assert_eq!(sent(&out), ["ERRO turno"]);
        assert_eq!(game.phase(), Phase::MinhaVez);
    }

    #[test]
    fn tchau_in_fim_before_frota_ends_the_game() {
        let mut game = host_that_won();
        let out = game.handle(recv("TCHAU"));
        assert!(sent(&out).is_empty(), "no TCHAU back");
        assert!(closes(&out));
        assert!(matches!(
            ui(&out).last(),
            Some(UiEvent::Closed {
                reason: CloseReason::PeerLeftWithoutFrota
            })
        ));
        assert_eq!(game.phase(), Phase::Encerrado);
        assert_eq!(game.view().verification, None);
    }

    #[test]
    fn tchau_is_handled_in_every_phase() {
        let make: Vec<(Phase, Box<dyn Fn() -> Game>)> = vec![
            (
                Phase::Conectando,
                Box::new(|| {
                    let mut g = Game::new(Role::Host, "ana");
                    g.handle(Input::Connected);
                    g
                }),
            ),
            (
                Phase::Posicionando,
                Box::new(|| after_handshake(Role::Host)),
            ),
            (Phase::MinhaVez, Box::new(|| started(Role::Host))),
            (
                Phase::AguardandoResultado,
                Box::new(|| {
                    let mut g = started(Role::Host);
                    g.handle(Input::Shoot(c("B7")));
                    g
                }),
            ),
            (Phase::VezDoOutro, Box::new(|| started(Role::Guest))),
            (Phase::Fim, Box::new(host_that_won)),
        ];
        for (phase, make) in make {
            let mut game = make();
            assert_eq!(game.phase(), phase);
            let out = game.handle(recv("TCHAU"));
            assert!(sent(&out).is_empty() && closes(&out), "{phase}: {out:?}");
            assert_eq!(game.phase(), Phase::Encerrado, "{phase}");
        }
    }

    #[test]
    fn quit_in_fim_says_tchau() {
        let mut game = host_that_won();
        let out = game.handle(Input::Quit);
        assert_eq!(sent(&out), ["TCHAU"]);
        assert!(closes(&out));
    }

    /// Two games connected back to back: every `Send` from one is delivered
    /// to the other, in order, until both have nothing left to say.
    struct Match {
        host: Game,
        guest: Game,
        /// Every line each side put on the wire: (host's, guest's).
        wire: (Vec<String>, Vec<String>),
        closed: (bool, bool),
        /// Replaces the guest's FROTA on the wire, to play a cheater.
        forged_guest_frota: Option<String>,
    }

    impl Match {
        fn new() -> Self {
            Match {
                host: Game::new(Role::Host, "ana"),
                guest: Game::new(Role::Guest, "beto"),
                wire: (Vec::new(), Vec::new()),
                closed: (false, false),
                forged_guest_frota: None,
            }
        }

        /// Gives `input` to one side and pumps messages until quiet.
        fn act(&mut self, host: bool, input: Input) {
            let mut queue = vec![(host, input)];
            while !queue.is_empty() {
                let (to_host, input) = queue.remove(0);
                let (game, wire, closed) = if to_host {
                    (&mut self.host, &mut self.wire.0, &mut self.closed.0)
                } else {
                    (&mut self.guest, &mut self.wire.1, &mut self.closed.1)
                };
                for o in game.handle(input) {
                    match o {
                        // After Close, nothing more reaches the wire.
                        Output::Send(m) if !*closed => {
                            let mut line = m.to_string();
                            if let (false, Message::Frota(_), Some(forged)) =
                                (to_host, &m, &self.forged_guest_frota)
                            {
                                line = forged.clone();
                            }
                            queue.push((!to_host, recv(&line)));
                            wire.push(line);
                        }
                        Output::Close => *closed = true,
                        _ => {}
                    }
                }
            }
        }
    }

    #[test]
    fn full_game_from_start_to_finish() {
        let mut m = Match::new();
        m.act(true, Input::Connected);
        m.act(false, Input::Connected);
        m.act(false, Input::PlaceFleet(fleet()));
        m.act(true, Input::PlaceFleet(fleet()));
        assert_eq!(m.host.phase(), Phase::MinhaVez);

        // The host sweeps row by row, the guest from J10 backwards.
        let mut host_targets = Coord::all();
        let mut guest_targets = Coord::all().collect::<Vec<_>>().into_iter().rev();
        for _ in 0..200 {
            if m.host.phase() == Phase::MinhaVez {
                let target = host_targets.next().unwrap();
                m.act(true, Input::Shoot(target));
            } else if m.guest.phase() == Phase::MinhaVez {
                let target = guest_targets.next().unwrap();
                m.act(false, Input::Shoot(target));
            } else {
                break;
            }
        }

        // Both revealed, verified, said goodbye and closed.
        assert_eq!(
            (m.host.phase(), m.guest.phase()),
            (Phase::Encerrado, Phase::Encerrado)
        );
        assert!(m.closed.0 && m.closed.1);
        let (host_view, guest_view) = (m.host.view(), m.guest.view());
        assert_eq!(host_view.verification, Some(vec![]));
        assert_eq!(guest_view.verification, Some(vec![]));
        // The host sweeps from A1 and reaches the fleet's last square (F6)
        // long before the guest, sweeping from J10, reaches A1.
        assert_eq!(host_view.outcome, Some(GameOutcome::Won));
        assert_eq!(guest_view.outcome, Some(GameOutcome::Lost));

        // The wire shows the protocol in order on each side.
        let (host_wire, guest_wire) = &m.wire;
        assert_eq!(host_wire[..2], ["OLA 1 ana", "PRONTO"]);
        assert_eq!(guest_wire[..2], ["OLA 1 beto", "PRONTO"]);
        let tail = |w: &[String]| w[w.len() - 2..].to_vec();
        assert!(tail(guest_wire)[0].starts_with("FROTA "), "{guest_wire:?}");
        assert_eq!(tail(guest_wire)[1], "TCHAU");
        assert_eq!(tail(host_wire)[1], "TCHAU");
        let fim = guest_wire.iter().position(|l| l.ends_with(" FIM")).unwrap();
        assert_eq!(
            guest_wire[fim + 1],
            tail(guest_wire)[0],
            "FROTA right after FIM"
        );
        // The host's FROTA goes out before it hears the guest's.
        assert!(host_wire[host_wire.len() - 2].starts_with("FROTA "));
        // No errors anywhere in an honest game.
        assert!(
            host_wire
                .iter()
                .chain(guest_wire)
                .all(|l| !l.starts_with("ERRO"))
        );
    }

    #[test]
    fn full_game_reports_a_cheating_peer() {
        // The guest reveals a FROTA with its PA moved from A1-A5 to G1-G5.
        let mut m = Match::new();
        m.forged_guest_frota = Some("FROTA PA:G1:H EN:B1:H CR:J8:H CR:C4:V DE:I1:V DE:E6:V".into());
        m.act(true, Input::Connected);
        m.act(false, Input::Connected);
        m.act(false, Input::PlaceFleet(fleet()));
        m.act(true, Input::PlaceFleet(fleet()));
        // The host misses once, then sinks every ship; the guest sweeps from J10.
        let mut host_targets = vec![c("G7")];
        host_targets.extend(fleet().ships().iter().flat_map(|s| s.cells()));
        let mut host_targets = host_targets.into_iter();
        let mut guest_targets = Coord::all().collect::<Vec<_>>().into_iter().rev();
        while m.host.phase() != Phase::Encerrado {
            if m.host.phase() == Phase::MinhaVez {
                m.act(true, Input::Shoot(host_targets.next().unwrap()));
            } else {
                m.act(false, Input::Shoot(guest_targets.next().unwrap()));
            }
        }
        let found = m.host.view().verification.unwrap();
        let messages: Vec<_> = found.iter().map(ToString::to_string).collect();
        // Shots 2-6 hit the real PA at A1-A5; the forged fleet has water there.
        assert_eq!(messages[0], "shot 2: ACERTOU at A1 but no ship occupies A1");
        assert_eq!(
            messages[4],
            "shot 6: AFUNDOU PA at A5 but no ship occupies A5"
        );
        // And FIM came while the forged PA was still afloat.
        assert!(
            messages[5].ends_with("but other ships were still afloat"),
            "{messages:?}"
        );
        assert_eq!(messages.len(), 6);
        assert_eq!(m.host.view().outcome, Some(GameOutcome::Won));
        assert!(m.closed.0);
    }

    // ── Retransmission ─────────────────────────────────────────────────────

    fn timers(out: &[Output]) -> Vec<Output> {
        out.iter()
            .filter(|o| matches!(o, Output::ArmTimer(_) | Output::CancelTimer(_)))
            .cloned()
            .collect()
    }

    #[test]
    fn tiro_arms_and_resultado_cancels_the_timer() {
        let mut game = started(Role::Host);
        let out = game.handle(Input::Shoot(c("B7")));
        assert_eq!(timers(&out), [Output::ArmTimer(1)]);
        let send = out.iter().position(|o| matches!(o, Output::Send(_)));
        let arm = out.iter().position(|o| *o == Output::ArmTimer(1));
        assert!(send < arm, "armed after the TIRO is written");

        let out = game.handle(recv("RESULTADO 1 AGUA"));
        assert_eq!(timers(&out), [Output::CancelTimer(1)]);
    }

    #[test]
    fn single_timeout_resends_the_same_tiro() {
        let mut game = started(Role::Host);
        game.handle(Input::Shoot(c("B7")));
        let out = game.handle(Input::ResultTimeout(1));
        assert_eq!(sent(&out), ["TIRO 1 B7"], "same seq, same square");
        assert_eq!(timers(&out), [Output::ArmTimer(1)]);
        assert_eq!(
            ui(&out),
            [UiEvent::Resending {
                seq: 1,
                coord: c("B7"),
                attempt: 1
            }]
        );
        assert!(logs(&out, LogLevel::Warn)[0].contains("resending (1/5)"));
        assert_eq!(game.phase(), Phase::AguardandoResultado);

        // The answer finally arrives and the game goes on normally.
        let out = game.handle(recv("RESULTADO 1 ACERTOU"));
        assert_eq!(timers(&out), [Output::CancelTimer(1)]);
        assert_eq!(game.phase(), Phase::VezDoOutro);
        assert_eq!(game.target.shots().len(), 1);
        // Its duplicate (answer to the resend) is ignored.
        assert!(
            game.handle(recv("RESULTADO 1 ACERTOU"))
                .iter()
                .all(|o| matches!(o, Output::Log(..)))
        );
    }

    #[test]
    fn five_unanswered_resends_lose_the_connection_and_keep_the_tiro() {
        let mut game = started(Role::Host);
        game.handle(Input::Shoot(c("B7")));
        for attempt in 1..=MAX_RESENDS {
            let out = game.handle(Input::ResultTimeout(1));
            assert_eq!(sent(&out), ["TIRO 1 B7"], "resend {attempt}");
            assert_eq!(timers(&out), [Output::ArmTimer(1)]);
            assert_eq!(
                ui(&out),
                [UiEvent::Resending {
                    seq: 1,
                    coord: c("B7"),
                    attempt
                }]
            );
            assert!(!out.contains(&Output::ConnectionLost));
        }
        // The timer after the 5th resend: give up on the connection.
        let out = game.handle(Input::ResultTimeout(1));
        assert!(out.contains(&Output::ConnectionLost));
        assert!(sent(&out).is_empty(), "no 6th resend");
        assert!(timers(&out).is_empty(), "not re-armed");
        assert!(!closes(&out), "the game is not over");
        assert!(logs(&out, LogLevel::Warn)[0].contains("connection lost"));
        assert_eq!(game.view().pending_shot, Some(c("B7")), "pending TIRO kept");
        assert_eq!(game.my_seq, 1);
    }

    #[test]
    fn resends_are_counted_per_shot() {
        let mut game = started(Role::Host);
        game.handle(Input::Shoot(c("B7")));
        for _ in 0..4 {
            game.handle(Input::ResultTimeout(1));
        }
        script(&mut game, vec![recv("RESULTADO 1 AGUA"), recv("TIRO 1 G7")]);
        // A new shot starts again from zero: 5 more resends are allowed.
        game.handle(Input::Shoot(c("B8")));
        for attempt in 1..=MAX_RESENDS {
            let out = game.handle(Input::ResultTimeout(2));
            assert_eq!(sent(&out), ["TIRO 2 B8"], "resend {attempt}");
        }
        assert!(
            game.handle(Input::ResultTimeout(2))
                .contains(&Output::ConnectionLost)
        );
    }

    #[test]
    fn stale_timeouts_are_ignored() {
        let mut game = started(Role::Host);
        // A timeout that fires just after the RESULTADO arrived.
        script(
            &mut game,
            vec![Input::Shoot(c("B7")), recv("RESULTADO 1 AGUA")],
        );
        let out = game.handle(Input::ResultTimeout(1));
        assert!(sent(&out).is_empty() && timers(&out).is_empty());
        assert_eq!(game.phase(), Phase::VezDoOutro);
        // A timeout for a seq other than the pending one.
        script(&mut game, vec![recv("TIRO 1 G7"), Input::Shoot(c("B8"))]);
        let out = game.handle(Input::ResultTimeout(1));
        assert!(sent(&out).is_empty() && timers(&out).is_empty());
        assert_eq!(game.view().pending_shot, Some(c("B8")));
    }

    #[test]
    fn ending_the_game_cancels_the_pending_timer() {
        let mut game = started(Role::Host);
        game.handle(Input::Shoot(c("B7")));
        let out = game.handle(Input::Quit);
        assert_eq!(timers(&out), [Output::CancelTimer(1)]);
        assert!(closes(&out));
    }

    // ── Pause and RETOMAR ──────────────────────────────────────────────────

    /// Feeds `input` to `game` and returns the lines it sent.
    fn lines(game: &mut Game, input: Input) -> Vec<String> {
        sent(&game.handle(input))
    }

    /// Delivers `lines` to `game` and returns everything it sent back.
    fn deliver(game: &mut Game, lines: Vec<String>) -> Vec<String> {
        lines
            .iter()
            .flat_map(|l| sent(&game.handle(recv(l))))
            .collect()
    }

    /// Both sides lose the connection, then it comes back: returns the
    /// host's RETOMAR (already checked) for the test to deliver.
    fn drop_and_reconnect(host: &mut Game, guest: &mut Game) -> Vec<String> {
        for game in [&mut *host, &mut *guest] {
            let out = game.handle(Input::ConnectionLost);
            assert!(ui(&out).contains(&UiEvent::Paused));
            assert_eq!(game.phase(), Phase::Pausado);
        }
        assert!(
            lines(guest, Input::Reconnected).is_empty(),
            "the guest waits"
        );
        let retomar = lines(host, Input::Reconnected);
        assert_eq!(retomar.len(), 1);
        assert!(retomar[0].starts_with("RETOMAR "));
        retomar
    }

    #[test]
    fn connection_lost_pauses_and_remembers_the_phase() {
        let mut game = started(Role::Host);
        game.handle(Input::Shoot(c("B7")));
        let out = game.handle(Input::ConnectionLost);
        assert_eq!(
            timers(&out),
            [Output::CancelTimer(1)],
            "no resends while offline"
        );
        assert_eq!(ui(&out), [UiEvent::Paused]);
        assert!(!closes(&out));
        let view = game.view();
        assert_eq!(view.phase, Phase::Pausado);
        assert_eq!(view.paused_from, Some(Phase::AguardandoResultado));
        assert_eq!(view.pending_shot, Some(c("B7")));
    }

    #[test]
    fn drop_before_the_tiro_arrived() {
        let (mut host, mut guest) = (started(Role::Host), started(Role::Guest));
        // The host's TIRO is lost with the connection.
        assert_eq!(lines(&mut host, Input::Shoot(c("B7"))), ["TIRO 1 B7"]);

        let retomar = drop_and_reconnect(&mut host, &mut guest);
        assert_eq!(retomar, ["RETOMAR 1 0"]);
        // The guest has nothing to resend: it answers and resumes.
        let answer = deliver(&mut guest, retomar);
        assert_eq!(answer, ["RETOMAR 0 0"]);
        assert_eq!(guest.phase(), Phase::VezDoOutro);
        // The guest never received seq 1: the host resends the TIRO.
        let out = host.handle(recv(&answer[0]));
        assert_eq!(sent(&out), ["TIRO 1 B7"]);
        assert_eq!(timers(&out), [Output::ArmTimer(1)]);
        assert!(
            logs(&out, LogLevel::Info)
                .iter()
                .any(|l| l.contains("the TIRO was lost"))
        );
        assert_eq!(host.phase(), Phase::AguardandoResultado);
        assert!(ui(&out).contains(&UiEvent::Resumed));

        // The game goes on normally.
        let resultado = deliver(&mut guest, sent(&out));
        assert_eq!(resultado, ["RESULTADO 1 AGUA"]);
        deliver(&mut host, resultado);
        assert_eq!(
            (host.phase(), guest.phase()),
            (Phase::VezDoOutro, Phase::MinhaVez)
        );
    }

    #[test]
    fn drop_before_the_resultado_arrived() {
        let (mut host, mut guest) = (started(Role::Host), started(Role::Guest));
        let tiro = lines(&mut host, Input::Shoot(c("C4")));
        // The guest applies the shot, but its RESULTADO is lost.
        assert_eq!(deliver(&mut guest, tiro), ["RESULTADO 1 ACERTOU"]);

        let retomar = drop_and_reconnect(&mut host, &mut guest);
        assert_eq!(retomar, ["RETOMAR 1 0"]);
        let answer = deliver(&mut guest, retomar);
        assert_eq!(
            answer,
            ["RETOMAR 0 1"],
            "only its RETOMAR, no speculative resend"
        );
        assert_eq!(guest.phase(), Phase::MinhaVez);
        // The guest got seq 1, so the RESULTADO was lost: the repeated TIRO
        // makes the guest resend its cached answer.
        let out = host.handle(recv(&answer[0]));
        assert_eq!(sent(&out), ["TIRO 1 C4"]);
        assert!(
            logs(&out, LogLevel::Info)
                .iter()
                .any(|l| l.contains("its RESULTADO was lost"))
        );
        let resultado = deliver(&mut guest, sent(&out));
        assert_eq!(resultado, ["RESULTADO 1 ACERTOU"]);
        assert_eq!(guest.own.as_ref().unwrap().shots().len(), 1, "applied once");
        assert_eq!(guest.phase(), Phase::MinhaVez);
        deliver(&mut host, resultado);
        assert_eq!(host.phase(), Phase::VezDoOutro);
        assert_eq!(host.target.shots().len(), 1);
    }

    #[test]
    fn drop_with_nothing_pending() {
        let (mut host, mut guest) = (started(Role::Host), started(Role::Guest));
        let tiro = lines(&mut host, Input::Shoot(c("B7")));
        let resultado = deliver(&mut guest, tiro);
        deliver(&mut host, resultado);
        assert_eq!(
            (host.phase(), guest.phase()),
            (Phase::VezDoOutro, Phase::MinhaVez)
        );

        let retomar = drop_and_reconnect(&mut host, &mut guest);
        assert_eq!(retomar, ["RETOMAR 1 0"]);
        let answer = deliver(&mut guest, retomar);
        assert_eq!(answer, ["RETOMAR 0 1"]);
        let out = host.handle(recv(&answer[0]));
        assert!(sent(&out).is_empty(), "nothing to resend: {out:?}");
        assert!(timers(&out).is_empty());
        assert_eq!(
            (host.phase(), guest.phase()),
            (Phase::VezDoOutro, Phase::MinhaVez)
        );
        // The guest shoots as if nothing happened.
        let tiro = lines(&mut guest, Input::Shoot(c("G7")));
        assert_eq!(tiro, ["TIRO 1 G7"]);
        assert_eq!(deliver(&mut host, tiro), ["RESULTADO 1 AGUA"]);
    }

    #[test]
    fn guest_with_a_pending_tiro_resends_after_its_retomar() {
        let (mut host, mut guest) = (started(Role::Host), started(Role::Guest));
        let tiro = lines(&mut host, Input::Shoot(c("B7")));
        let resultado = deliver(&mut guest, tiro);
        deliver(&mut host, resultado);
        // The guest's TIRO is lost.
        assert_eq!(lines(&mut guest, Input::Shoot(c("G7"))), ["TIRO 1 G7"]);

        let retomar = drop_and_reconnect(&mut host, &mut guest);
        assert_eq!(retomar, ["RETOMAR 1 0"]);
        let answer = deliver(&mut guest, retomar);
        assert_eq!(answer, ["RETOMAR 1 1", "TIRO 1 G7"], "RETOMAR first");
        assert_eq!(guest.phase(), Phase::AguardandoResultado);
        let replies = deliver(&mut host, answer);
        assert_eq!(replies, ["RESULTADO 1 AGUA"]);
        deliver(&mut guest, replies);
        assert_eq!(
            (host.phase(), guest.phase()),
            (Phase::MinhaVez, Phase::VezDoOutro)
        );
    }

    #[test]
    fn drop_at_the_end_still_finishes_the_game() {
        // The guest's fleet is one shot from sinking; the host shoots only at
        // ships, the guest only at the host's empty rows G and H.
        let (mut host, mut guest) = (started(Role::Host), started(Role::Guest));
        let ship_squares: Vec<Coord> = fleet().ships().iter().flat_map(|s| s.cells()).collect();
        let water = Coord::all().filter(|c| c.row() == 6 || c.row() == 7);
        let (last, rest) = ship_squares.split_last().unwrap();
        for (&target, miss) in rest.iter().zip(water) {
            let resultado = deliver(&mut guest, lines(&mut host, Input::Shoot(target)));
            deliver(&mut host, resultado);
            let resultado = deliver(&mut host, lines(&mut guest, Input::Shoot(miss)));
            deliver(&mut guest, resultado);
        }
        // The final RESULTADO ... FIM and the guest's FROTA are lost.
        let tiro = lines(&mut host, Input::Shoot(*last));
        let lost = deliver(&mut guest, tiro);
        assert_eq!(lost.len(), 2, "{lost:?}");
        assert!(lost[0].ends_with(" FIM") && lost[1].starts_with("FROTA "));
        assert_eq!(
            (host.phase(), guest.phase()),
            (Phase::AguardandoResultado, Phase::Fim)
        );

        let retomar = drop_and_reconnect(&mut host, &mut guest);
        assert_eq!(retomar, ["RETOMAR 19 18"]);
        // Paused in Fim, the guest resends its FROTA after its RETOMAR.
        let answer = deliver(&mut guest, retomar);
        assert_eq!(answer[0], "RETOMAR 18 19");
        assert!(answer[1].starts_with("FROTA "));
        assert_eq!(answer.len(), 2);
        // The host keeps the early FROTA and asks for the final RESULTADO.
        let to_guest = deliver(&mut host, answer);
        assert_eq!(to_guest, ["TIRO 19 F6"]);
        assert_eq!(host.phase(), Phase::AguardandoResultado);
        let to_host = deliver(&mut guest, to_guest);
        assert_eq!(to_host, ["RESULTADO 19 AFUNDOU DE FIM"]);
        // FIM: the host reveals, checks the kept FROTA and says goodbye.
        let to_guest = deliver(&mut host, to_host);
        assert!(to_guest[0].starts_with("FROTA "));
        assert_eq!(to_guest[1], "TCHAU");
        assert_eq!(host.view().verification, Some(vec![]));
        assert_eq!(host.view().outcome, Some(GameOutcome::Won));
        deliver(&mut guest, to_guest);
        assert_eq!(guest.view().verification, Some(vec![]));
        assert_eq!(
            (host.phase(), guest.phase()),
            (Phase::Encerrado, Phase::Encerrado)
        );
    }

    #[test]
    fn while_paused() {
        let mut game = started(Role::Host);
        game.handle(Input::Shoot(c("B7")));
        game.handle(Input::ConnectionLost);
        // A second loss changes nothing.
        game.handle(Input::ConnectionLost);
        assert_eq!(game.view().paused_from, Some(Phase::AguardandoResultado));
        // No shooting, no resends.
        let out = game.handle(Input::Shoot(c("B8")));
        assert_eq!(
            ui(&out),
            [UiEvent::ShotRejected {
                coord: c("B8"),
                reason: ShotRejection::Paused
            }]
        );
        assert!(sent(&game.handle(Input::ResultTimeout(1))).is_empty());
        // Only RETOMAR is accepted.
        assert_eq!(lines(&mut game, recv("TIRO 1 C4")), ["ERRO turno"]);
        assert_eq!(game.phase(), Phase::Pausado);
        // Quitting while paused still ends the game.
        assert!(closes(&game.handle(Input::Quit)));
    }

    #[test]
    fn retomar_and_reconnected_outside_a_pause() {
        let mut game = started(Role::Host);
        assert_eq!(lines(&mut game, recv("RETOMAR 0 0")), ["ERRO turno"]);
        assert!(lines(&mut game, Input::Reconnected).is_empty());
        assert_eq!(game.phase(), Phase::MinhaVez);
    }

    #[test]
    fn host_sends_retomar_only_once_per_reconnection() {
        let mut game = started(Role::Host);
        game.handle(Input::ConnectionLost);
        assert_eq!(lines(&mut game, Input::Reconnected), ["RETOMAR 0 0"]);
        assert!(lines(&mut game, Input::Reconnected).is_empty());
        assert!(
            lines(&mut game, recv("RETOMAR 0 0")).is_empty(),
            "no second RETOMAR"
        );
        assert_eq!(game.phase(), Phase::MinhaVez);
        // A later drop gets a fresh RETOMAR.
        game.handle(Input::ConnectionLost);
        assert_eq!(lines(&mut game, Input::Reconnected), ["RETOMAR 0 0"]);
    }

    #[test]
    fn early_frota_only_while_waiting_for_the_final_resultado() {
        let mut game = started(Role::Host);
        game.handle(Input::Shoot(c("B7")));
        let out = game.handle(recv("FROTA DE:B7:V"));
        assert!(sent(&out).is_empty(), "kept, not ERRO");
        let out = game.handle(recv("RESULTADO 1 AFUNDOU DE FIM"));
        // Fim: my FROTA goes out, the kept one is checked, then TCHAU.
        let lines = sent(&out);
        assert!(lines[0].starts_with("FROTA "));
        assert_eq!(lines[1], "TCHAU");
        assert!(matches!(game.view().verification.as_deref(), Some([_, ..])));
    }

    #[test]
    fn reconnect_failed_abandons_a_paused_game() {
        let mut game = started(Role::Guest);
        assert!(
            game.handle(Input::ReconnectFailed)
                .iter()
                .all(|o| matches!(o, Output::Log(..))),
            "ignored unless paused"
        );
        game.handle(Input::ConnectionLost);
        let out = game.handle(Input::ReconnectFailed);
        assert!(sent(&out).is_empty(), "nobody to say TCHAU to");
        assert!(closes(&out));
        assert!(matches!(
            ui(&out).last(),
            Some(UiEvent::Closed {
                reason: CloseReason::ReconnectFailed
            })
        ));
        assert_eq!(game.phase(), Phase::Encerrado);
    }

    #[test]
    fn the_view_keeps_the_revealed_fleet() {
        let mut game = host_that_won();
        assert_eq!(game.view().peer_fleet, None);
        game.handle(recv("FROTA DE:B7:H"));
        let revealed: Ship = "DE:B7:H".parse().unwrap();
        assert_eq!(game.view().peer_fleet, Some(vec![revealed]));
    }
}
