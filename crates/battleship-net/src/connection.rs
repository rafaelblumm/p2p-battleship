//! TCP connection setup for both roles.
//!
//! * The host binds a [`Host`] listener once and keeps it for the whole game,
//!   so a guest that lost its connection can reconnect to the same port.
//! * The guest calls [`connect`] (or [`connect_timeout`]) with `IP:PORT`.
//!
//! Every stream gets `TCP_NODELAY` (each protocol line goes out at once) and
//! `SO_KEEPALIVE` with short timings, so a silently dead peer is noticed in
//! seconds rather than hours: the reader then sees an error and the game
//! pauses. A [`Connection`] splits into a reader half (for the reader thread)
//! and a writer half (for the session driver).

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol, SockRef, Socket, TcpKeepalive, Type};

/// Idle time before the first keepalive probe.
pub const KEEPALIVE_IDLE: Duration = Duration::from_secs(5);
/// Time between unanswered keepalive probes.
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(1);
/// Unanswered probes before the connection is declared dead.
pub const KEEPALIVE_RETRIES: u32 = 3;
/// Default timeout for [`connect`].
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// How often [`Host::accept_timeout`] polls the non-blocking listener.
const ACCEPT_POLL: Duration = Duration::from_millis(50);
const LISTEN_BACKLOG: i32 = 8;

/// The host's listening socket. Keep it alive for the whole game.
#[derive(Debug)]
pub struct Host {
    listener: TcpListener,
}

impl Host {
    /// Binds `0.0.0.0:port` and starts listening. Port 0 picks a free port
    /// (see [`Host::local_addr`]).
    pub fn bind(port: u16) -> io::Result<Self> {
        Self::bind_addr(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)))
    }

    /// Binds the given address and starts listening.
    pub fn bind_addr(addr: SocketAddr) -> io::Result<Self> {
        let socket = Socket::new(Domain::for_address(addr), Type::STREAM, Some(Protocol::TCP))?;
        // Restarting the host must not fail because the port is in TIME_WAIT.
        socket.set_reuse_address(true)?;
        socket.bind(&addr.into())?;
        socket.listen(LISTEN_BACKLOG)?;
        // Non-blocking so that accept_timeout can give up; accept() polls.
        socket.set_nonblocking(true)?;
        let listener: TcpListener = socket.into();
        log::info!("listening on {}", listener.local_addr()?);
        Ok(Self { listener })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Waits as long as it takes for a guest to connect.
    pub fn accept(&self) -> io::Result<Connection> {
        loop {
            if let Some(conn) = self.accept_timeout(Duration::from_secs(3600))? {
                return Ok(conn);
            }
        }
    }

    /// Waits up to `timeout` for a guest to connect. Returns `Ok(None)` if
    /// nobody connected in time. The listener stays open either way, so this
    /// can be called again, e.g. for a reconnect, or in short slices so the
    /// caller can check for cancellation in between.
    pub fn accept_timeout(&self, timeout: Duration) -> io::Result<Option<Connection>> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.listener.accept() {
                Ok((stream, peer)) => {
                    // Some platforms let accepted sockets inherit O_NONBLOCK.
                    stream.set_nonblocking(false)?;
                    let conn = Connection::new(stream, peer)?;
                    log::info!("accepted connection from {peer}");
                    return Ok(Some(conn));
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                // The peer gave up between SYN and accept: not a listener failure.
                Err(e) if e.kind() == io::ErrorKind::ConnectionAborted => {
                    log::debug!("accept: {e}");
                }
                Err(e) => return Err(e),
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            thread::sleep(ACCEPT_POLL.min(deadline - now));
        }
    }
}

/// Connects to the host with the default [`CONNECT_TIMEOUT`].
pub fn connect(addr: SocketAddr) -> io::Result<Connection> {
    connect_timeout(addr, CONNECT_TIMEOUT)
}

/// Connects to the host, giving up after `timeout`.
pub fn connect_timeout(addr: SocketAddr, timeout: Duration) -> io::Result<Connection> {
    let stream = TcpStream::connect_timeout(&addr, timeout)?;
    let conn = Connection::new(stream, addr)?;
    log::info!("connected to {addr}");
    Ok(conn)
}

/// The socket options every game connection gets.
fn configure(stream: &TcpStream) -> io::Result<()> {
    stream.set_nodelay(true)?;
    let keepalive = TcpKeepalive::new()
        .with_time(KEEPALIVE_IDLE)
        .with_interval(KEEPALIVE_INTERVAL)
        .with_retries(KEEPALIVE_RETRIES);
    SockRef::from(stream).set_tcp_keepalive(&keepalive)
}

/// An established, configured connection to the peer.
#[derive(Debug)]
pub struct Connection {
    stream: TcpStream,
    peer: SocketAddr,
}

impl Connection {
    fn new(stream: TcpStream, peer: SocketAddr) -> io::Result<Self> {
        configure(&stream)?;
        Ok(Self { stream, peer })
    }

    pub fn peer_addr(&self) -> SocketAddr {
        self.peer
    }

    /// The configured socket itself (for tests that script a peer by hand).
    #[cfg(test)]
    pub(crate) fn into_stream(self) -> TcpStream {
        self.stream
    }

    /// Splits into a reader half and a writer half that share the socket and
    /// can be used from different threads.
    pub fn split(self) -> io::Result<(ConnReader, ConnWriter)> {
        let reader = self.stream.try_clone()?;
        Ok((
            ConnReader {
                stream: reader,
                peer: self.peer,
            },
            ConnWriter {
                stream: self.stream,
                peer: self.peer,
            },
        ))
    }
}

/// The read side, owned by the reader thread.
#[derive(Debug)]
pub struct ConnReader {
    stream: TcpStream,
    peer: SocketAddr,
}

impl ConnReader {
    pub fn peer_addr(&self) -> SocketAddr {
        self.peer
    }
}

impl Read for ConnReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.stream.read(buf)
    }
}

/// The write side, owned by the session driver.
#[derive(Debug)]
pub struct ConnWriter {
    stream: TcpStream,
    peer: SocketAddr,
}

impl ConnWriter {
    pub fn peer_addr(&self) -> SocketAddr {
        self.peer
    }

    /// Closes the connection in both directions. A reader thread blocked on
    /// this socket wakes up with EOF, so this is how the session stops it.
    pub fn shutdown(&self) -> io::Result<()> {
        self.shutdown_how(Shutdown::Both)
    }

    /// Stops sending (the peer reads EOF after the data already written)
    /// but keeps receiving: a graceful close, so the last lines are not lost
    /// to a reset.
    pub fn shutdown_write(&self) -> io::Result<()> {
        self.shutdown_how(Shutdown::Write)
    }

    fn shutdown_how(&self, how: Shutdown) -> io::Result<()> {
        match self.stream.shutdown(how) {
            // Already closed by the peer: nothing left to do.
            Err(e) if e.kind() == io::ErrorKind::NotConnected => Ok(()),
            other => other,
        }
    }
}

impl Write for ConnWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};

    fn loopback_host() -> (Host, SocketAddr) {
        let host = Host::bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
        let addr = host.local_addr().unwrap();
        (host, addr)
    }

    fn read_line(reader: ConnReader) -> String {
        let mut line = String::new();
        BufReader::new(reader).read_line(&mut line).unwrap();
        line
    }

    #[test]
    fn host_and_guest_exchange_lines_both_ways() {
        let (host, addr) = loopback_host();
        let guest = thread::spawn(move || connect(addr).unwrap());
        let host_conn = host
            .accept_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let guest_conn = guest.join().unwrap();

        let (host_r, mut host_w) = host_conn.split().unwrap();
        let (guest_r, mut guest_w) = guest_conn.split().unwrap();

        host_w.write_all(b"OLA 1 host\n").unwrap();
        guest_w.write_all(b"OLA 1 guest\n").unwrap();
        assert_eq!(read_line(guest_r), "OLA 1 host\n");
        assert_eq!(read_line(host_r), "OLA 1 guest\n");
        assert_eq!(guest_w.peer_addr(), addr);
    }

    #[test]
    fn streams_have_keepalive_and_nodelay() {
        let (host, addr) = loopback_host();
        let guest_conn = connect(addr).unwrap();
        let host_conn = host
            .accept_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();

        for conn in [&host_conn, &guest_conn] {
            let sock = SockRef::from(&conn.stream);
            assert!(sock.keepalive().unwrap());
            assert!(sock.tcp_nodelay().unwrap());
            #[cfg(any(target_os = "linux", target_os = "android"))]
            {
                assert_eq!(sock.tcp_keepalive_time().unwrap(), KEEPALIVE_IDLE);
                assert_eq!(sock.tcp_keepalive_interval().unwrap(), KEEPALIVE_INTERVAL);
                assert_eq!(sock.tcp_keepalive_retries().unwrap(), KEEPALIVE_RETRIES);
            }
            // Accepted sockets must be blocking for the reader thread.
            assert!(!sock.nonblocking().unwrap());
        }
    }

    #[test]
    fn accept_timeout_returns_none_when_nobody_connects() {
        let (host, _) = loopback_host();
        let start = Instant::now();
        assert!(
            host.accept_timeout(Duration::from_millis(150))
                .unwrap()
                .is_none()
        );
        assert!(start.elapsed() >= Duration::from_millis(150));
    }

    #[test]
    fn same_listener_accepts_a_reconnect() {
        let (host, addr) = loopback_host();

        let first = connect(addr).unwrap();
        let host_first = host
            .accept_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        drop(first);
        let (host_r, _host_w) = host_first.split().unwrap();
        assert_eq!(read_line(host_r), "", "host sees EOF when the guest drops");

        let second = connect(addr).unwrap();
        let host_second = host
            .accept_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let (_, mut guest_w) = second.split().unwrap();
        guest_w.write_all(b"RETOMAR 3 2\n").unwrap();
        let (host_r, _) = host_second.split().unwrap();
        assert_eq!(read_line(host_r), "RETOMAR 3 2\n");
    }

    #[test]
    fn writer_shutdown_wakes_blocked_reader() {
        let (host, addr) = loopback_host();
        let _guest = connect(addr).unwrap();
        let conn = host
            .accept_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let (reader, writer) = conn.split().unwrap();

        let blocked = thread::spawn(move || read_line(reader));
        thread::sleep(Duration::from_millis(50));
        writer.shutdown().unwrap();
        assert_eq!(blocked.join().unwrap(), "");
    }

    #[test]
    fn connect_to_closed_port_fails() {
        let (host, addr) = loopback_host();
        drop(host);
        assert!(connect_timeout(addr, Duration::from_secs(1)).is_err());
    }
}
