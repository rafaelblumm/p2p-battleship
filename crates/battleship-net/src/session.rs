//! The session driver: the event loop between the network, the UI and the
//! game.
//!
//! One thread owns the [`Game`], the socket's writer half and the result
//! timers. Everything that can happen arrives on a single channel: lines
//! from the reader thread, commands from the UI ([`Commands`]), and, through
//! `recv_timeout`, timer deadlines. Each becomes an [`Input`]; the session
//! carries out the game's [`Output`]s in order:
//!
//! | Output | Session |
//! |---|---|
//! | `Send` | write the line to the socket (and the wire log); a write error counts as a lost connection |
//! | `Ui` | forward to the UI as [`SessionEvent::Game`] |
//! | `ArmTimer` / `CancelTimer` | start / stop the result timer for that seq |
//! | `Log` | write to the log file |
//! | `Close` | graceful close, then the session ends |
//! | `ConnectionLost` | drop the socket and feed `Input::ConnectionLost` back |
//!
//! After every input the UI also gets a fresh [`SessionEvent::View`].

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::io::{self, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use battleship_core::protocol::parse;
use battleship_core::{Coord, Fleet, Game, GameView, Input, LogLevel, Output, Phase, UiEvent};

use crate::connection::{ConnWriter, Connection};
use crate::reader::{self, NetEvent};
use crate::wire;

/// How long to wait for a `RESULTADO` before resending the `TIRO`.
pub const RESULT_TIMEOUT: Duration = Duration::from_secs(3);
/// How long to keep reading after a graceful close, waiting for the peer
/// to close its side.
pub const CLOSE_LINGER: Duration = Duration::from_secs(2);

/// Timings, adjustable for tests.
#[derive(Debug, Clone, Copy)]
pub struct SessionConfig {
    pub result_timeout: Duration,
    pub close_linger: Duration,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            result_timeout: RESULT_TIMEOUT,
            close_linger: CLOSE_LINGER,
        }
    }
}

/// What the UI can ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiCommand {
    PlaceFleet(Fleet),
    Shoot(Coord),
    Quit,
}

/// What the session tells the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    /// Something happened in the game (shot results, errors, game over...).
    Game(UiEvent),
    /// The state of the game after the latest input.
    View(Box<GameView>),
}

/// The UI's end of a running session.
#[derive(Debug)]
pub struct SessionHandle {
    pub commands: Commands,
    pub events: Receiver<SessionEvent>,
    thread: JoinHandle<()>,
}

impl SessionHandle {
    /// Waits for the session thread to finish (after the game is over).
    pub fn join(self) -> thread::Result<()> {
        self.thread.join()
    }
}

/// Sends [`UiCommand`]s to the session. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Commands(Sender<Event>);

/// The session has ended; the command was not delivered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEnded(pub UiCommand);

impl fmt::Display for SessionEnded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the session has ended")
    }
}

impl std::error::Error for SessionEnded {}

impl Commands {
    pub fn send(&self, command: UiCommand) -> Result<(), SessionEnded> {
        self.0
            .send(Event::Command(command))
            .map_err(|mpsc::SendError(event)| match event {
                Event::Command(command) => SessionEnded(command),
                Event::Net { .. } => unreachable!("only commands are sent here"),
            })
    }
}

/// Everything the session thread waits for, on one channel.
#[derive(Debug)]
enum Event {
    /// From the reader thread of connection number `conn`.
    Net {
        conn: u64,
        event: NetEvent,
    },
    Command(UiCommand),
}

/// Starts the session for an established connection. The game starts with
/// `Input::Connected`, which sends `OLA`.
pub fn spawn(game: Game, conn: Connection, config: SessionConfig) -> io::Result<SessionHandle> {
    let (tx, rx) = mpsc::channel();
    let (events_tx, events) = mpsc::channel();
    let mut session = Session {
        game,
        config,
        tx: tx.clone(),
        rx,
        events: events_tx,
        conn_id: 0,
        writer: None,
        readers: Vec::new(),
        timers: BTreeMap::new(),
        ui_gone: false,
    };
    session.attach(conn)?;
    let thread = thread::Builder::new()
        .name("session".into())
        .spawn(move || session.run())?;
    Ok(SessionHandle {
        commands: Commands(tx),
        events,
        thread,
    })
}

struct Session {
    game: Game,
    config: SessionConfig,
    /// Kept to hand to each new reader thread.
    tx: Sender<Event>,
    rx: Receiver<Event>,
    events: Sender<SessionEvent>,
    /// Number of the current connection. Events from older readers (still
    /// draining after a drop) carry older numbers and are ignored.
    conn_id: u64,
    /// `None` while there is no usable connection.
    writer: Option<ConnWriter>,
    readers: Vec<JoinHandle<()>>,
    /// Result timer deadlines by `TIRO` seq.
    timers: BTreeMap<u32, Instant>,
    /// The UI dropped its event receiver.
    ui_gone: bool,
}

impl Session {
    /// Makes `conn` the current connection and starts its reader thread.
    fn attach(&mut self, conn: Connection) -> io::Result<()> {
        self.conn_id += 1;
        let id = self.conn_id;
        let (reader_half, writer) = conn.split()?;
        let name = format!("reader {} #{id}", writer.peer_addr());
        let handle = reader::spawn_with(name, reader_half, self.tx.clone(), move |event| {
            Event::Net { conn: id, event }
        })?;
        self.readers.push(handle);
        self.writer = Some(writer);
        log::info!("session: connection #{id} to {} attached", self.peer());
        Ok(())
    }

    fn peer(&self) -> String {
        self.writer
            .as_ref()
            .map_or_else(|| "(none)".into(), |w| w.peer_addr().to_string())
    }

    fn run(mut self) {
        self.feed(Input::Connected);
        while self.game.phase() != Phase::Encerrado {
            match self.next_event() {
                Some(event) => self.on_event(event),
                None => self.fire_timers(),
            }
        }
        self.linger();
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
        log::info!("session: ended");
    }

    /// The next event, or `None` when the earliest timer is due.
    fn next_event(&self) -> Option<Event> {
        match self.timers.values().min() {
            None => Some(self.rx.recv().expect("the session holds a sender")),
            Some(&deadline) => {
                let wait = deadline.saturating_duration_since(Instant::now());
                match self.rx.recv_timeout(wait) {
                    Ok(event) => Some(event),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => {
                        unreachable!("the session holds a sender")
                    }
                }
            }
        }
    }

    fn fire_timers(&mut self) {
        let now = Instant::now();
        let due: Vec<u32> = self
            .timers
            .iter()
            .filter(|&(_, &deadline)| deadline <= now)
            .map(|(&seq, _)| seq)
            .collect();
        for seq in due {
            self.timers.remove(&seq);
            log::debug!(target: "timer", "result timer for seq {seq} expired");
            self.feed(Input::ResultTimeout(seq));
        }
    }

    fn on_event(&mut self, event: Event) {
        let input = match event {
            Event::Command(command) => match command {
                UiCommand::PlaceFleet(fleet) => Input::PlaceFleet(fleet),
                UiCommand::Shoot(coord) => Input::Shoot(coord),
                UiCommand::Quit => Input::Quit,
            },
            Event::Net { conn, event } if conn != self.conn_id => {
                log::debug!("session: ignoring {event:?} from old connection #{conn}");
                return;
            }
            Event::Net { event, .. } => match event {
                NetEvent::Line(line) => match parse(&line) {
                    Ok(message) => Input::Received(message),
                    Err(e) => Input::Malformed(format!("{line:?}: {e}")),
                },
                NetEvent::Malformed(bad) => Input::Malformed(bad.to_string()),
                NetEvent::Closed(reason) => {
                    log::warn!("session: connection #{} closed: {reason}", self.conn_id);
                    self.drop_connection();
                    Input::ConnectionLost
                }
            },
        };
        self.feed(input);
    }

    /// Runs `input` through the game and carries out the outputs, including
    /// any inputs they cause (a failed write becomes `ConnectionLost`).
    fn feed(&mut self, input: Input) {
        let mut queue = VecDeque::from([input]);
        while let Some(input) = queue.pop_front() {
            log::debug!(target: "game", "input: {input:?}");
            for output in self.game.handle(input) {
                self.carry_out(output, &mut queue);
            }
            let view = self.game.view();
            self.emit(SessionEvent::View(Box::new(view)), &mut queue);
        }
    }

    fn carry_out(&mut self, output: Output, queue: &mut VecDeque<Input>) {
        match output {
            Output::Send(message) => {
                let line = message.to_line();
                let Some(writer) = self.writer.as_mut() else {
                    log::warn!("session: not connected, dropping {message}");
                    return;
                };
                match writer.write_all(line.as_bytes()) {
                    Ok(()) => wire::sent(&line),
                    Err(e) => {
                        log::warn!(target: wire::TARGET, "SEND failed ({e}): {message}");
                        self.drop_connection();
                        queue.push_back(Input::ConnectionLost);
                    }
                }
            }
            Output::Ui(event) => self.emit(SessionEvent::Game(event), queue),
            Output::ArmTimer(seq) => {
                log::debug!(target: "timer", "arming result timer for seq {seq}");
                self.timers
                    .insert(seq, Instant::now() + self.config.result_timeout);
            }
            Output::CancelTimer(seq) => {
                if self.timers.remove(&seq).is_some() {
                    log::debug!(target: "timer", "cancelled result timer for seq {seq}");
                }
            }
            Output::Log(level, text) => log::log!(target: "game", to_log_level(level), "{text}"),
            Output::Close => {
                self.timers.clear();
                if let Some(writer) = &self.writer
                    && let Err(e) = writer.shutdown_write()
                {
                    log::debug!("session: shutdown on close: {e}");
                }
                // The writer is kept until linger() so the socket stays open
                // while the peer's last lines drain.
            }
            Output::ConnectionLost => {
                log::warn!("session: game declared connection #{} lost", self.conn_id);
                self.drop_connection();
                queue.push_back(Input::ConnectionLost);
            }
        }
    }

    /// Abandons the current connection: its reader wakes with EOF, and
    /// anything it still reports is ignored.
    fn drop_connection(&mut self) {
        if let Some(writer) = self.writer.take() {
            let _ = writer.shutdown();
        }
        // Later events from that reader carry an old number.
        self.conn_id += 1;
    }

    fn emit(&mut self, event: SessionEvent, queue: &mut VecDeque<Input>) {
        if self.ui_gone {
            return;
        }
        if self.events.send(event).is_err() {
            log::info!("session: the UI is gone, quitting");
            self.ui_gone = true;
            queue.push_back(Input::Quit);
        }
    }

    /// After the game closed: wait (briefly) for the peer to close too, so
    /// our last lines are delivered rather than lost to a reset.
    fn linger(&mut self) {
        if self.writer.is_none() {
            return;
        }
        let deadline = Instant::now() + self.config.close_linger;
        loop {
            let wait = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(wait) {
                Ok(Event::Net {
                    conn,
                    event: NetEvent::Closed(_),
                }) if conn == self.conn_id => break,
                Ok(Event::Net {
                    conn,
                    event: NetEvent::Line(line),
                }) if conn == self.conn_id => {
                    log::debug!("session: after close, ignoring {line:?}");
                }
                Ok(_) => {}
                Err(_) => {
                    log::debug!("session: peer did not close within the linger time");
                    break;
                }
            }
        }
        if let Some(writer) = self.writer.take() {
            let _ = writer.shutdown();
        }
    }
}

fn to_log_level(level: LogLevel) -> log::Level {
    match level {
        LogLevel::Error => log::Level::Error,
        LogLevel::Warn => log::Level::Warn,
        LogLevel::Info => log::Level::Info,
        LogLevel::Debug => log::Level::Debug,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::{self, Host};
    use battleship_core::{Orientation, Role, Ship, ShipKind};
    use std::io::{BufRead, BufReader};
    use std::net::{Ipv4Addr, SocketAddr, TcpStream};

    const WAIT: Duration = Duration::from_secs(5);

    fn fast() -> SessionConfig {
        SessionConfig {
            result_timeout: Duration::from_millis(100),
            close_linger: Duration::from_millis(500),
        }
    }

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

    fn c(s: &str) -> Coord {
        s.parse().unwrap()
    }

    /// The other end of the connection, driven by hand with raw lines.
    struct Peer {
        reader: BufReader<TcpStream>,
        writer: TcpStream,
    }

    impl Peer {
        fn send(&mut self, line: &str) {
            self.writer
                .write_all(format!("{line}\n").as_bytes())
                .unwrap();
        }

        /// The next line from the session, without its `\n`.
        fn expect_line(&mut self) -> String {
            let mut line = String::new();
            self.reader.read_line(&mut line).unwrap();
            assert!(line.ends_with('\n'), "connection ended: {line:?}");
            line.pop();
            line
        }

        fn expect(&mut self, want: &str) {
            assert_eq!(self.expect_line(), want);
        }

        fn expect_eof(&mut self) {
            let mut rest = String::new();
            self.reader.read_line(&mut rest).unwrap();
            assert_eq!(rest, "", "expected EOF");
        }
    }

    /// A host session on loopback plus the raw peer connected to it.
    fn host_session() -> (SessionHandle, Peer) {
        let host = Host::bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
        let stream = TcpStream::connect(host.local_addr().unwrap()).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let conn = host.accept_timeout(WAIT).unwrap().unwrap();
        let handle = spawn(Game::new(Role::Host, "ana"), conn, fast()).unwrap();
        let peer = Peer {
            reader: BufReader::new(stream.try_clone().unwrap()),
            writer: stream,
        };
        (handle, peer)
    }

    /// Waits for a game event matching `pred`, skipping views and others.
    fn expect_game_event(handle: &SessionHandle, pred: impl Fn(&UiEvent) -> bool) -> UiEvent {
        let deadline = Instant::now() + WAIT;
        loop {
            let wait = deadline.saturating_duration_since(Instant::now());
            match handle.events.recv_timeout(wait) {
                Ok(SessionEvent::Game(event)) if pred(&event) => return event,
                Ok(_) => {}
                Err(e) => panic!("no matching event: {e}"),
            }
        }
    }

    fn latest_view(handle: &SessionHandle) -> GameView {
        let mut view = None;
        while let Ok(event) = handle.events.try_recv() {
            if let SessionEvent::View(v) = event {
                view = Some(*v);
            }
        }
        view.expect("a view")
    }

    /// Handshake and placement until the host's turn.
    fn started() -> (SessionHandle, Peer) {
        let (handle, mut peer) = host_session();
        peer.expect("OLA 1 ana");
        peer.send("OLA 1 beto");
        expect_game_event(&handle, |e| matches!(e, UiEvent::PeerJoined { .. }));
        handle
            .commands
            .send(UiCommand::PlaceFleet(fleet()))
            .unwrap();
        peer.expect("PRONTO");
        peer.send("PRONTO");
        expect_game_event(&handle, |e| *e == UiEvent::GameStarted { my_turn: true });
        (handle, peer)
    }

    #[test]
    fn handshake_placement_and_a_shot() {
        let (handle, mut peer) = started();
        handle.commands.send(UiCommand::Shoot(c("B7"))).unwrap();
        peer.expect("TIRO 1 B7");
        peer.send("RESULTADO 1 AGUA");
        let event = expect_game_event(&handle, |e| matches!(e, UiEvent::ShotAnswered { .. }));
        assert_eq!(
            event,
            UiEvent::ShotAnswered {
                coord: c("B7"),
                result: battleship_core::ShotResult::Agua
            }
        );
        // The peer's turn: its TIRO is answered from the own board.
        peer.send("TIRO 1 C4");
        peer.expect("RESULTADO 1 ACERTOU");
        expect_game_event(&handle, |e| matches!(e, UiEvent::ShotReceived { .. }));
        let view = latest_view(&handle);
        assert_eq!(view.phase, Phase::MinhaVez);
        assert_eq!(view.peer_nickname.as_deref(), Some("beto"));
    }

    #[test]
    fn unanswered_tiro_is_resent_when_the_timer_expires() {
        let (handle, mut peer) = started();
        handle.commands.send(UiCommand::Shoot(c("B7"))).unwrap();
        let sent_at = Instant::now();
        peer.expect("TIRO 1 B7");
        // No answer: the same TIRO comes again after the result timeout.
        peer.expect("TIRO 1 B7");
        assert!(sent_at.elapsed() >= fast().result_timeout);
        expect_game_event(&handle, |e| {
            matches!(e, UiEvent::Resending { attempt: 1, .. })
        });
        peer.expect("TIRO 1 B7");
        // Answering cancels the timer: no further resend.
        peer.send("RESULTADO 1 AGUA");
        expect_game_event(&handle, |e| matches!(e, UiEvent::ShotAnswered { .. }));
        peer.send("TIRO 1 G7");
        peer.expect("RESULTADO 1 AGUA");
    }

    #[test]
    fn five_unanswered_resends_drop_the_connection() {
        let (handle, mut peer) = started();
        handle.commands.send(UiCommand::Shoot(c("B7"))).unwrap();
        for _ in 0..=battleship_core::MAX_RESENDS {
            peer.expect("TIRO 1 B7");
        }
        // The session gives up on the socket instead of resending a 6th time.
        peer.expect_eof();
        let view = latest_view(&handle);
        assert_eq!(view.pending_shot, Some(c("B7")), "the TIRO is kept");
    }

    #[test]
    fn malformed_and_unparsable_lines_get_erro_invalida() {
        let (_handle, mut peer) = host_session();
        peer.expect("OLA 1 ana");
        peer.send("TIRO 1");
        peer.expect("ERRO invalida");
        peer.writer.write_all(b"\xFF\xFE\n").unwrap();
        peer.expect("ERRO invalida");
        peer.writer.write_all(&[b'x'; 2000]).unwrap();
        peer.writer.write_all(b"\n").unwrap();
        peer.expect("ERRO invalida");
        // Still talking afterwards.
        peer.send("OLA 1 beto");
        peer.send("TIRO 1 B7");
        peer.expect("ERRO turno");
    }

    #[test]
    fn quit_says_tchau_and_closes_gracefully() {
        let (handle, mut peer) = started();
        handle.commands.send(UiCommand::Quit).unwrap();
        peer.expect("TCHAU");
        peer.expect_eof();
        // The session waits for the peer to close too, then ends.
        drop(peer);
        handle.join().unwrap();
    }

    #[test]
    fn peer_disconnect_before_the_game_ends_the_session() {
        let (handle, mut peer) = host_session();
        peer.expect("OLA 1 ana");
        drop(peer);
        let event = expect_game_event(&handle, |e| matches!(e, UiEvent::Closed { .. }));
        assert!(matches!(event, UiEvent::Closed { reason } if reason.contains("connection lost")));
        handle.join().unwrap();
    }

    #[test]
    fn dropping_the_ui_quits() {
        let (handle, mut peer) = started();
        let SessionHandle {
            commands,
            events,
            thread,
        } = handle;
        drop(events);
        // The next event the session tries to deliver fails: it quits.
        commands.send(UiCommand::Shoot(c("B7"))).unwrap();
        peer.expect("TIRO 1 B7");
        peer.expect("TCHAU");
        peer.expect_eof();
        drop(peer);
        thread.join().unwrap();
        assert!(commands.send(UiCommand::Quit).is_err(), "session has ended");
    }

    #[test]
    fn full_game_against_a_scripted_peer() {
        let (handle, mut peer) = started();
        // The peer's whole fleet is one hit away from sinking: it answers
        // AFUNDOU ... FIM to the host's first shot.
        handle.commands.send(UiCommand::Shoot(c("B7"))).unwrap();
        peer.expect("TIRO 1 B7");
        peer.send("RESULTADO 1 AFUNDOU DE FIM");
        // The host reveals its fleet and waits for the peer's.
        peer.expect("FROTA PA:A1:H EN:B1:H CR:J8:H CR:C4:V DE:I1:V DE:E6:V");
        peer.send("FROTA DE:B7:V");
        let event = expect_game_event(&handle, |e| matches!(e, UiEvent::Verified(_)));
        let UiEvent::Verified(found) = event else {
            unreachable!()
        };
        // One DE is not a fleet, and B8 was never hit.
        assert_eq!(found.len(), 2, "{found:?}");
        peer.expect("TCHAU");
        peer.send("TCHAU");
        peer.expect_eof();
        drop(peer);
        handle.join().unwrap();
    }

    #[test]
    fn guest_session_connects_and_says_ola() {
        let host = Host::bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
        let conn = connection::connect(host.local_addr().unwrap()).unwrap();
        let _handle = spawn(Game::new(Role::Guest, "beto"), conn, fast()).unwrap();
        let accepted = host.accept_timeout(WAIT).unwrap().unwrap();
        let (reader, _writer) = accepted.split().unwrap();
        let mut line = String::new();
        BufReader::new(reader).read_line(&mut line).unwrap();
        assert_eq!(line, "OLA 1 beto\n");
    }
}
