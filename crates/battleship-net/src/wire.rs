//! Logging of every protocol line that crosses the socket.
//!
//! Each line is logged under the [`TARGET`] target with a `SEND` or `RECV`
//! direction tag, so the log can be lined up with a Wireshark capture.
//! The installed logger adds the timestamp.

use std::fmt;

use log::info;

/// The `log` target used for wire traffic.
pub const TARGET: &str = "wire";

/// Which way a line travelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Sent,
    Received,
}

impl Direction {
    pub fn tag(self) -> &'static str {
        match self {
            Direction::Sent => "SEND",
            Direction::Received => "RECV",
        }
    }
}

/// Logs a line written to the socket. A trailing `\n` is dropped.
pub fn sent(line: &str) {
    log_line(Direction::Sent, line);
}

/// Logs a line read from the socket. A trailing `\n` is dropped.
pub fn received(line: &str) {
    log_line(Direction::Received, line);
}

pub fn log_line(direction: Direction, line: &str) {
    info!(target: TARGET, "{}", WireLine { direction, line });
}

/// `SEND TIRO 1 B7`. The line has its `\n` terminator removed, and any other
/// control characters (a stray `\r`, say) are escaped so that one wire line
/// always stays on one log line.
struct WireLine<'a> {
    direction: Direction,
    line: &'a str,
}

impl fmt::Display for WireLine<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let line = self.line.strip_suffix('\n').unwrap_or(self.line);
        write!(f, "{} {}", self.direction.tag(), line.escape_debug())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(direction: Direction, line: &str) -> String {
        WireLine { direction, line }.to_string()
    }

    #[test]
    fn tags_direction() {
        assert_eq!(fmt(Direction::Sent, "TIRO 1 B7"), "SEND TIRO 1 B7");
        assert_eq!(fmt(Direction::Received, "RESULTADO 1 AGUA"), "RECV RESULTADO 1 AGUA");
    }

    #[test]
    fn drops_terminator_and_escapes_control_chars() {
        assert_eq!(fmt(Direction::Sent, "PRONTO\n"), "SEND PRONTO");
        assert_eq!(fmt(Direction::Received, "OLA 1 ana\r"), "RECV OLA 1 ana\\r");
        assert_eq!(fmt(Direction::Received, "a\nb\n"), "RECV a\\nb");
    }
}
