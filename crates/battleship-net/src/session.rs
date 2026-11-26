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
//!
//! Reconnection: when the connection drops mid-game the game pauses, and the
//! session tries to get a new connection to the same peer for
//! [`RECONNECT_WINDOW`]:
//!
//! * The host keeps accepting on its original listener for the whole
//!   session (in a background thread). A connection that arrives while
//!   paused resumes the game. One that arrives while still connected, from
//!   the peer's IP, means the guest noticed the drop first: it replaces the
//!   old connection. Anything else is turned away.
//! * The guest tries to connect again about once per [`RETRY_INTERVAL`].
//!
//! On success a new reader thread starts and the game gets
//! `Input::Reconnected` (the host then sends `RETOMAR`). If the window runs
//! out, the game gets `Input::ReconnectFailed` and is abandoned.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use battleship_core::protocol::parse;
use battleship_core::{Coord, Fleet, Game, GameView, Input, LogLevel, Output, Phase, UiEvent};

use crate::connection::{self, ConnWriter, Connection, Host};
use crate::reader::{self, NetEvent};
use crate::wire;

/// How long to wait for a `RESULTADO` before resending the `TIRO`.
pub const RESULT_TIMEOUT: Duration = Duration::from_secs(3);
/// How long to keep reading after a graceful close, waiting for the peer
/// to close its side.
pub const CLOSE_LINGER: Duration = Duration::from_secs(2);
/// How long a paused game waits for a new connection before it is abandoned.
pub const RECONNECT_WINDOW: Duration = Duration::from_secs(30);
/// How often the guest tries to connect again while paused.
pub const RETRY_INTERVAL: Duration = Duration::from_secs(1);

/// How the host's accept thread slices its waits, to notice the session end.
const ACCEPT_SLICE: Duration = Duration::from_millis(200);

/// Timings, adjustable for tests.
#[derive(Debug, Clone, Copy)]
pub struct SessionConfig {
    pub result_timeout: Duration,
    pub close_linger: Duration,
    pub reconnect_window: Duration,
    pub retry_interval: Duration,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            result_timeout: RESULT_TIMEOUT,
            close_linger: CLOSE_LINGER,
            reconnect_window: RECONNECT_WINDOW,
            retry_interval: RETRY_INTERVAL,
        }
    }
}

/// How to get a new connection after a drop.
#[derive(Debug)]
pub enum Reconnect {
    /// Host: keep accepting on this listener (the one the game started on).
    Listen(Host),
    /// Guest: connect to the host's address again.
    Dial(SocketAddr),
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
    /// The connection dropped; the session is trying to restore it until
    /// `deadline`, after which the game is abandoned.
    Reconnecting { deadline: Instant },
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
                _ => unreachable!("only commands are sent here"),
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
    /// A new connection, from the host's accept thread or the guest's
    /// connector.
    Incoming(Connection),
}

/// Starts the session for an established connection. The game starts with
/// `Input::Connected`, which sends `OLA`. `reconnect` says how to get a new
/// connection if this one drops mid-game.
pub fn spawn(
    game: Game,
    conn: Connection,
    reconnect: Reconnect,
    config: SessionConfig,
) -> io::Result<SessionHandle> {
    let (tx, rx) = mpsc::channel();
    let (events_tx, events) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let mut helpers = Vec::new();
    let dial = match reconnect {
        Reconnect::Listen(host) => {
            let (tx, stop) = (tx.clone(), stop.clone());
            helpers.push(
                thread::Builder::new()
                    .name("accept".into())
                    .spawn(move || accept_loop(host, tx, stop))?,
            );
            None
        }
        Reconnect::Dial(addr) => Some(addr),
    };
    let mut session = Session {
        dial,
        stop,
        helpers,
        connector: None,
        reconnect_deadline: None,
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
    /// Guest: where to reconnect to. Host: `None` (the accept thread runs).
    dial: Option<SocketAddr>,
    /// Tells the accept thread and connectors that the session has ended.
    stop: Arc<AtomicBool>,
    helpers: Vec<JoinHandle<()>>,
    /// Stops the running guest connector, if any.
    connector: Option<Arc<AtomicBool>>,
    /// While paused and disconnected: when to give up.
    reconnect_deadline: Option<Instant>,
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
        self.reconnect_deadline = None;
        self.stop_connector();
        log::info!("session: connection #{id} to {} attached", self.peer());
        Ok(())
    }

    fn stop_connector(&mut self) {
        if let Some(cancel) = self.connector.take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// After every input: start reconnecting if the game just paused and
    /// there is no connection.
    fn check_reconnect(&mut self) {
        let paused = self.game.phase() == Phase::Pausado;
        if !paused || self.writer.is_some() || self.reconnect_deadline.is_some() {
            return;
        }
        let deadline = Instant::now() + self.config.reconnect_window;
        self.reconnect_deadline = Some(deadline);
        log::warn!(
            "session: reconnecting, giving up in {:?}",
            self.config.reconnect_window
        );
        let mut queue = VecDeque::new();
        self.emit(SessionEvent::Reconnecting { deadline }, &mut queue);
        if let Some(addr) = self.dial {
            let cancel = Arc::new(AtomicBool::new(false));
            let (tx, stop, interval) =
                (self.tx.clone(), cancel.clone(), self.config.retry_interval);
            match thread::Builder::new()
                .name("reconnect".into())
                .spawn(move || connect_loop(addr, interval, tx, stop))
            {
                Ok(handle) => {
                    self.helpers.push(handle);
                    self.connector = Some(cancel);
                }
                Err(e) => log::error!("session: cannot start the reconnect thread: {e}"),
            }
        }
        // The UI went away while we were at it.
        for input in queue {
            self.feed(input);
        }
    }

    /// A new connection arrived (accept thread or connector).
    fn on_incoming(&mut self, conn: Connection) {
        let peer = conn.peer_addr();
        if let Some(writer) = &self.writer {
            let same_peer = writer.peer_addr().ip() == peer.ip();
            let in_game = matches!(
                self.game.phase(),
                Phase::MinhaVez | Phase::AguardandoResultado | Phase::VezDoOutro | Phase::Fim
            );
            if !(same_peer && in_game) {
                log::warn!("session: turning away connection from {peer}: already connected");
                if let Ok((_, w)) = conn.split() {
                    let _ = w.shutdown();
                }
                return;
            }
            // The guest noticed the drop before we did.
            log::warn!(
                "session: {peer} reconnected while the old connection looked alive; replacing it"
            );
            self.drop_connection();
            self.feed(Input::ConnectionLost);
        }
        if self.game.phase() != Phase::Pausado {
            log::warn!(
                "session: connection from {peer} in {}, closing it",
                self.game.phase()
            );
            if let Ok((_, w)) = conn.split() {
                let _ = w.shutdown();
            }
            return;
        }
        if let Err(e) = self.attach(conn) {
            log::warn!("session: could not use connection from {peer}: {e}");
            return;
        }
        self.feed(Input::Reconnected);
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
        self.stop.store(true, Ordering::Relaxed);
        self.stop_connector();
        self.linger();
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
        for helper in self.helpers.drain(..) {
            let _ = helper.join();
        }
        log::info!("session: ended");
    }

    /// The next event, or `None` when the earliest deadline is due.
    fn next_event(&self) -> Option<Event> {
        let next = self.timers.values().chain(&self.reconnect_deadline).min();
        match next {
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
        if self.reconnect_deadline.is_some_and(|d| d <= now) {
            self.reconnect_deadline = None;
            self.stop_connector();
            log::warn!(
                "session: no new connection within {:?}",
                self.config.reconnect_window
            );
            self.feed(Input::ReconnectFailed);
        }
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
            Event::Incoming(conn) => return self.on_incoming(conn),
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
        self.check_reconnect();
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

/// Host: accepts connections until the session ends.
fn accept_loop(host: Host, tx: Sender<Event>, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::Relaxed) {
        match host.accept_timeout(ACCEPT_SLICE) {
            Ok(Some(conn)) => {
                if tx.send(Event::Incoming(conn)).is_err() {
                    return;
                }
            }
            Ok(None) => {}
            Err(e) => {
                log::warn!("accept failed: {e}");
                thread::sleep(ACCEPT_SLICE);
            }
        }
    }
}

/// Guest: tries to connect about once per `interval` until it succeeds or
/// is cancelled.
fn connect_loop(addr: SocketAddr, interval: Duration, tx: Sender<Event>, stop: Arc<AtomicBool>) {
    let mut attempt = 0;
    while !stop.load(Ordering::Relaxed) {
        attempt += 1;
        let started = Instant::now();
        log::info!("reconnect attempt {attempt} to {addr}");
        match connection::connect_timeout(addr, interval) {
            Ok(conn) => {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let _ = tx.send(Event::Incoming(conn));
                return;
            }
            Err(e) => log::info!("reconnect attempt {attempt} failed: {e}"),
        }
        thread::sleep(interval.saturating_sub(started.elapsed()));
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
    use battleship_core::{CloseReason, Orientation, Role, Ship, ShipKind};
    use std::io::{BufRead, BufReader};
    use std::net::{Ipv4Addr, SocketAddr, TcpStream};

    const WAIT: Duration = Duration::from_secs(5);

    fn fast() -> SessionConfig {
        SessionConfig {
            result_timeout: Duration::from_millis(100),
            close_linger: Duration::from_millis(500),
            reconnect_window: Duration::from_secs(2),
            retry_interval: Duration::from_millis(100),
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
        let (handle, peer, _) = host_session_with(fast());
        (handle, peer)
    }

    /// A host session; also returns its listening address for reconnects.
    fn host_session_with(config: SessionConfig) -> (SessionHandle, Peer, SocketAddr) {
        let host = Host::bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
        let addr = host.local_addr().unwrap();
        let stream = TcpStream::connect(addr).unwrap();
        let conn = host.accept_timeout(WAIT).unwrap().unwrap();
        let game = Game::new(Role::Host, "ana");
        let handle = spawn(game, conn, Reconnect::Listen(host), config).unwrap();
        (handle, Peer::from_stream(stream), addr)
    }

    impl Peer {
        fn from_stream(stream: TcpStream) -> Self {
            stream.set_read_timeout(Some(WAIT)).unwrap();
            Peer {
                reader: BufReader::new(stream.try_clone().unwrap()),
                writer: stream,
            }
        }

        fn connect(addr: SocketAddr) -> Self {
            Self::from_stream(TcpStream::connect(addr).unwrap())
        }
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

    /// The last view sent before the session goes quiet. The view for the
    /// latest input may still be on its way, so wait until nothing new
    /// arrives for a moment.
    fn latest_view(handle: &SessionHandle) -> GameView {
        let mut view = None;
        while let Ok(event) = handle.events.recv_timeout(Duration::from_millis(200)) {
            if let SessionEvent::View(v) = event {
                view = Some(*v);
            }
        }
        view.expect("a view")
    }

    /// Handshake and placement until the host's turn.
    fn started() -> (SessionHandle, Peer) {
        let (handle, peer, _) = started_with(fast());
        (handle, peer)
    }

    fn started_with(config: SessionConfig) -> (SessionHandle, Peer, SocketAddr) {
        let (handle, mut peer, addr) = host_session_with(config);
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
        (handle, peer, addr)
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
        assert_eq!(event, UiEvent::Closed { reason: CloseReason::ConnectionLostBeforeStart });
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
        // The next event the session tries to deliver fails and it quits.
        // That may be the view still queued after GameStarted (then the shot
        // is never fired) or the ShotFired event after the TIRO went out.
        let _ = commands.send(UiCommand::Shoot(c("B7")));
        let mut lines = Vec::new();
        loop {
            let mut line = String::new();
            peer.reader.read_line(&mut line).unwrap();
            if line.is_empty() {
                break;
            }
            lines.push(line.trim_end().to_owned());
        }
        assert!(
            lines == ["TCHAU"] || lines == ["TIRO 1 B7", "TCHAU"],
            "{lines:?}"
        );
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
        let addr = host.local_addr().unwrap();
        let game = Game::new(Role::Guest, "beto");
        let _handle = spawn(game, conn, Reconnect::Dial(addr), fast()).unwrap();
        let accepted = host.accept_timeout(WAIT).unwrap().unwrap();
        let (reader, _writer) = accepted.split().unwrap();
        let mut line = String::new();
        BufReader::new(reader).read_line(&mut line).unwrap();
        assert_eq!(line, "OLA 1 beto\n");
    }

    // ── Reconnection ───────────────────────────────────────────────────────

    fn expect_reconnecting(handle: &SessionHandle) {
        let deadline = Instant::now() + WAIT;
        loop {
            match handle
                .events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(SessionEvent::Reconnecting { .. }) => return,
                Ok(_) => {}
                Err(e) => panic!("no Reconnecting event: {e}"),
            }
        }
    }

    #[test]
    fn host_resumes_when_the_guest_reconnects() {
        let (handle, peer, addr) = started_with(fast());
        handle.commands.send(UiCommand::Shoot(c("B7"))).unwrap();
        let mut peer = peer;
        peer.expect("TIRO 1 B7");
        drop(peer); // the TIRO is "lost" with the connection
        expect_game_event(&handle, |e| *e == UiEvent::Paused);
        expect_reconnecting(&handle);

        // The guest comes back on the same port; the host speaks first.
        let mut peer = Peer::connect(addr);
        peer.expect("RETOMAR 1 0");
        peer.send("RETOMAR 0 0");
        // The guest never got seq 1, so it is resent.
        peer.expect("TIRO 1 B7");
        expect_game_event(&handle, |e| *e == UiEvent::Resumed);
        peer.send("RESULTADO 1 AGUA");
        expect_game_event(&handle, |e| matches!(e, UiEvent::ShotAnswered { .. }));
        peer.send("TIRO 1 C4");
        peer.expect("RESULTADO 1 ACERTOU");
    }

    #[test]
    fn host_abandons_the_game_when_nobody_comes_back() {
        let config = SessionConfig {
            reconnect_window: Duration::from_millis(300),
            ..fast()
        };
        let (handle, peer, _) = started_with(config);
        let lost_at = Instant::now();
        drop(peer);
        let event = expect_game_event(&handle, |e| matches!(e, UiEvent::Closed { .. }));
        assert_eq!(event, UiEvent::Closed { reason: CloseReason::ReconnectFailed });
        assert!(lost_at.elapsed() >= Duration::from_millis(300));
        handle.join().unwrap();
    }

    #[test]
    fn host_replaces_a_half_open_connection() {
        // The guest noticed the drop first and reconnects while the host's
        // old connection still looks alive.
        let (handle, mut old, addr) = started_with(fast());
        let mut new = Peer::connect(addr);
        expect_game_event(&handle, |e| *e == UiEvent::Paused);
        new.expect("RETOMAR 0 0");
        old.expect_eof();
        new.send("RETOMAR 0 0");
        expect_game_event(&handle, |e| *e == UiEvent::Resumed);
        handle.commands.send(UiCommand::Shoot(c("B7"))).unwrap();
        new.expect("TIRO 1 B7");
    }

    #[test]
    fn host_turns_away_connections_before_the_game() {
        let (_handle, mut peer, addr) = host_session_with(fast());
        peer.expect("OLA 1 ana");
        let mut intruder = Peer::connect(addr);
        intruder.expect_eof();
        // The real peer is unaffected.
        peer.send("OLA 1 beto");
        peer.send("PRONTO");
        peer.send("PRONTO");
        peer.expect("ERRO turno");
    }

    #[test]
    fn guest_retries_until_the_host_listens_again() {
        let host = Host::bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
        let addr = host.local_addr().unwrap();
        let conn = connection::connect(addr).unwrap();
        let handle = spawn(
            Game::new(Role::Guest, "beto"),
            conn,
            Reconnect::Dial(addr),
            fast(),
        )
        .unwrap();
        let mut peer = accept_peer(&host);
        peer.expect("OLA 1 beto");
        peer.send("OLA 1 ana");
        handle
            .commands
            .send(UiCommand::PlaceFleet(fleet()))
            .unwrap();
        peer.expect("PRONTO");
        peer.send("PRONTO");
        expect_game_event(&handle, |e| *e == UiEvent::GameStarted { my_turn: false });

        // The host goes away entirely: the guest's attempts are refused.
        drop(peer);
        drop(host);
        expect_game_event(&handle, |e| *e == UiEvent::Paused);
        thread::sleep(Duration::from_millis(350)); // a few failed attempts
        // The host is back on the same port.
        let host = Host::bind_addr(addr).unwrap();
        let mut peer = accept_peer(&host);
        // The guest waits for the host's RETOMAR, then answers.
        peer.send("RETOMAR 0 0");
        peer.expect("RETOMAR 0 0");
        expect_game_event(&handle, |e| *e == UiEvent::Resumed);
        peer.send("TIRO 1 C4");
        peer.expect("RESULTADO 1 ACERTOU");
    }

    #[test]
    fn guest_abandons_the_game_when_the_host_stays_away() {
        let config = SessionConfig {
            reconnect_window: Duration::from_millis(400),
            ..fast()
        };
        let host = Host::bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
        let addr = host.local_addr().unwrap();
        let conn = connection::connect(addr).unwrap();
        let handle = spawn(
            Game::new(Role::Guest, "beto"),
            conn,
            Reconnect::Dial(addr),
            config,
        )
        .unwrap();
        let mut peer = accept_peer(&host);
        peer.expect("OLA 1 beto");
        peer.send("OLA 1 ana");
        handle
            .commands
            .send(UiCommand::PlaceFleet(fleet()))
            .unwrap();
        peer.expect("PRONTO");
        peer.send("PRONTO");
        expect_game_event(&handle, |e| *e == UiEvent::GameStarted { my_turn: false });
        drop(peer);
        drop(host);
        let event = expect_game_event(&handle, |e| matches!(e, UiEvent::Closed { .. }));
        assert_eq!(event, UiEvent::Closed { reason: CloseReason::ReconnectFailed });
        handle.join().unwrap();
    }

    #[test]
    fn quit_while_reconnecting_ends_the_session() {
        let (handle, peer, _) = started_with(SessionConfig::default());
        drop(peer);
        expect_reconnecting(&handle);
        let asked = Instant::now();
        handle.commands.send(UiCommand::Quit).unwrap();
        expect_game_event(&handle, |e| matches!(e, UiEvent::Closed { .. }));
        handle.join().unwrap();
        assert!(
            asked.elapsed() < Duration::from_secs(3),
            "did not wait out the window"
        );
    }

    fn accept_peer(host: &Host) -> Peer {
        let conn = host.accept_timeout(WAIT).unwrap().expect("a connection");
        Peer::from_stream(conn.into_stream())
    }
}
