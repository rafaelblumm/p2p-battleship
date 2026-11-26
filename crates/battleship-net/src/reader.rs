//! The per-connection reader thread.
//!
//! The thread owns the read half of the socket. It blocks in `read`, runs the
//! bytes through a fresh [`LineFramer`], logs every received line and sends
//! one [`NetEvent`] per frame on an `mpsc` channel. It ends after sending
//! exactly one [`NetEvent::Closed`] (on EOF or a read error), or silently if
//! the receiving side of the channel has gone away.
//!
//! To stop a reader early, shut the socket down from the writer half
//! ([`ConnWriter::shutdown`](crate::connection::ConnWriter::shutdown)): the
//! blocked `read` returns EOF and the thread exits.

use std::fmt;
use std::io::{self, Read};
use std::sync::mpsc::Sender;
use std::thread::{self, JoinHandle};

use crate::connection::ConnReader;
use crate::framing::{Frame, LineFramer, Malformed};
use crate::wire;

const READ_BUF_LEN: usize = 4096;

/// What the reader thread reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetEvent {
    /// A complete line, without its terminator.
    Line(String),
    /// A line that cannot be a protocol message (too long or not UTF-8).
    Malformed(Malformed),
    /// The connection is gone. Always the last event from a reader.
    Closed(CloseReason),
}

/// Why the reader stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseReason {
    /// The peer closed the connection, or it was shut down locally.
    Eof,
    /// A read failed, e.g. a reset or a keepalive timeout.
    Error { kind: io::ErrorKind, message: String },
}

impl fmt::Display for CloseReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CloseReason::Eof => f.write_str("connection closed by peer"),
            CloseReason::Error { message, .. } => write!(f, "read error: {message}"),
        }
    }
}

impl From<io::Error> for CloseReason {
    fn from(e: io::Error) -> Self {
        CloseReason::Error {
            kind: e.kind(),
            message: e.to_string(),
        }
    }
}

/// Spawns the reader thread for a connection, sending plain [`NetEvent`]s.
pub fn spawn(reader: ConnReader, events: Sender<NetEvent>) -> io::Result<JoinHandle<()>> {
    let name = format!("reader {}", reader.peer_addr());
    spawn_with(name, reader, events, |event| event)
}

/// Spawns a reader thread that wraps each event with `wrap` before sending
/// it, so the events can share one channel with other sources (UI commands,
/// timers) and carry e.g. a connection number.
pub fn spawn_with<R, T, F>(
    name: String,
    reader: R,
    events: Sender<T>,
    wrap: F,
) -> io::Result<JoinHandle<()>>
where
    R: Read + Send + 'static,
    T: Send + 'static,
    F: Fn(NetEvent) -> T + Send + 'static,
{
    thread::Builder::new()
        .name(name)
        .spawn(move || run(reader, |event| events.send(wrap(event)).is_ok()))
}

/// The thread body. `send` returns false once nobody is listening.
fn run<R: Read>(mut reader: R, mut send: impl FnMut(NetEvent) -> bool) {
    let mut framer = LineFramer::new();
    let mut buf = [0u8; READ_BUF_LEN];
    let reason = loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break CloseReason::Eof,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => break CloseReason::from(e),
        };
        for frame in framer.push(&buf[..n]) {
            let event = match frame {
                Frame::Line(line) => {
                    wire::received(&line);
                    NetEvent::Line(line)
                }
                Frame::Malformed(bad) => {
                    log::warn!(target: wire::TARGET, "RECV malformed: {bad}");
                    NetEvent::Malformed(bad)
                }
            };
            if !send(event) {
                log::debug!("reader: event channel closed, stopping");
                return;
            }
        }
    };
    let pending = framer.pending();
    if !pending.is_empty() {
        log::warn!(
            target: wire::TARGET,
            "RECV incomplete line dropped at close: {:?}",
            String::from_utf8_lossy(pending)
        );
    }
    log::info!("reader stopped: {reason}");
    send(NetEvent::Closed(reason));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::{self, Host};
    use std::collections::VecDeque;
    use std::io::Write;
    use std::net::{Ipv4Addr, SocketAddr};
    use std::sync::mpsc;
    use std::time::Duration;

    /// Returns scripted results, one per `read` call.
    struct Scripted(VecDeque<io::Result<Vec<u8>>>);

    impl Scripted {
        fn new(steps: Vec<io::Result<&[u8]>>) -> Self {
            Self(steps.into_iter().map(|s| s.map(<[u8]>::to_vec)).collect())
        }
    }

    impl Read for Scripted {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.0.pop_front() {
                None => Ok(0),
                Some(Ok(bytes)) => {
                    buf[..bytes.len()].copy_from_slice(&bytes);
                    Ok(bytes.len())
                }
                Some(Err(e)) => Err(e),
            }
        }
    }

    fn collect(reader: impl Read + Send + 'static) -> Vec<NetEvent> {
        let (tx, rx) = mpsc::channel();
        let handle = spawn_with("test reader".into(), reader, tx, |e| e).unwrap();
        handle.join().unwrap();
        rx.into_iter().collect()
    }

    fn line(s: &str) -> NetEvent {
        NetEvent::Line(s.into())
    }

    #[test]
    fn frames_chunks_into_lines_then_reports_eof() {
        let events = collect(Scripted::new(vec![
            Ok(b"OLA 1 ana\nPRO"),
            Ok(b"NTO\r\n"),
            Ok(b"TIRO 1 B7\n"),
        ]));
        assert_eq!(
            events,
            vec![
                line("OLA 1 ana"),
                line("PRONTO"),
                line("TIRO 1 B7"),
                NetEvent::Closed(CloseReason::Eof),
            ]
        );
    }

    #[test]
    fn forwards_malformed_lines_and_keeps_going() {
        let events = collect(Scripted::new(vec![Ok(b"\xFF\nPRONTO\n")]));
        assert!(matches!(events[0], NetEvent::Malformed(Malformed::InvalidUtf8 { .. })));
        assert_eq!(events[1..], [line("PRONTO"), NetEvent::Closed(CloseReason::Eof)]);
    }

    #[test]
    fn retries_interrupted_reads_and_reports_errors() {
        let events = collect(Scripted::new(vec![
            Err(io::ErrorKind::Interrupted.into()),
            Ok(b"PRONTO\nTIRO 2"),
            Err(io::Error::new(io::ErrorKind::ConnectionReset, "reset")),
            Ok(b"never read\n"),
        ]));
        assert_eq!(events[0], line("PRONTO"));
        assert!(matches!(
            &events[1],
            NetEvent::Closed(CloseReason::Error { kind: io::ErrorKind::ConnectionReset, .. })
        ));
        assert_eq!(events.len(), 2, "the partial line is dropped, nothing after Closed");
    }

    #[test]
    fn stops_when_the_receiver_is_dropped() {
        let (tx, rx) = mpsc::channel();
        drop(rx);
        // Endless input: the thread can only end because sending fails.
        let endless = io::repeat(b'\n');
        let handle = spawn_with("test reader".into(), endless, tx, |e| e).unwrap();
        handle.join().unwrap();
    }

    #[test]
    fn wraps_events_for_a_shared_channel() {
        let (tx, rx) = mpsc::channel();
        let reader = Scripted::new(vec![Ok(b"PRONTO\n")]);
        spawn_with("test reader".into(), reader, tx, |e| (7u32, e))
            .unwrap()
            .join()
            .unwrap();
        let got: Vec<_> = rx.into_iter().collect();
        assert_eq!(got, vec![(7, line("PRONTO")), (7, NetEvent::Closed(CloseReason::Eof))]);
    }

    #[test]
    fn over_tcp_lines_arrive_and_writer_shutdown_ends_the_thread() {
        let host = Host::bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
        let guest = connection::connect(host.local_addr().unwrap()).unwrap();
        let conn = host.accept_timeout(Duration::from_secs(5)).unwrap().unwrap();
        let (_, mut guest_w) = guest.split().unwrap();
        let (host_r, host_w) = conn.split().unwrap();

        let (tx, rx) = mpsc::channel();
        let handle = spawn(host_r, tx).unwrap();
        let recv = || rx.recv_timeout(Duration::from_secs(5)).unwrap();

        guest_w.write_all(b"OLA 1 gu").unwrap();
        guest_w.write_all(b"est\nPRONTO\n").unwrap();
        assert_eq!(recv(), line("OLA 1 guest"));
        assert_eq!(recv(), line("PRONTO"));

        host_w.shutdown().unwrap();
        assert_eq!(recv(), NetEvent::Closed(CloseReason::Eof));
        handle.join().unwrap();
    }

    #[test]
    fn over_tcp_peer_close_is_reported() {
        let host = Host::bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
        let guest = connection::connect(host.local_addr().unwrap()).unwrap();
        let conn = host.accept_timeout(Duration::from_secs(5)).unwrap().unwrap();
        let (host_r, _host_w) = conn.split().unwrap();

        let (tx, rx) = mpsc::channel();
        let handle = spawn(host_r, tx).unwrap();
        drop(guest);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            NetEvent::Closed(CloseReason::Eof)
        );
        handle.join().unwrap();
    }
}
