//! Splits the TCP byte stream into protocol lines.
//!
//! TCP delivers bytes, not messages: one `read` may hold two messages, half
//! of one, or end in the middle of a multi-byte UTF-8 character.
//! [`LineFramer`] buffers bytes and yields a line only once its `\n` has
//! arrived. Decoding happens per complete line, so a character split across
//! reads is reassembled for free.

use std::fmt;

/// Longest accepted line, in bytes, excluding the `\n` and an optional `\r`.
pub const MAX_LINE_LEN: usize = 1024;

/// How much of a bad line is kept for the log.
const PREVIEW_LEN: usize = 64;

/// One result of framing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// A complete line without its `\n` (and without a trailing `\r`).
    /// It may be empty; the protocol parser decides whether it is valid.
    Line(String),
    /// A line that cannot be a protocol message. The session answers it with
    /// `ERRO invalida`; the detail is only for the local log.
    Malformed(Malformed),
}

/// Why a line was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Malformed {
    /// Longer than [`MAX_LINE_LEN`]. `preview` is the start of the line.
    TooLong { preview: String },
    /// Not valid UTF-8. `lossy` is the line with bad bytes replaced.
    InvalidUtf8 { lossy: String },
}

impl fmt::Display for Malformed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Malformed::TooLong { preview } => {
                write!(f, "line longer than {MAX_LINE_LEN} bytes: {:?}...", preview)
            }
            Malformed::InvalidUtf8 { lossy } => write!(f, "invalid UTF-8: {lossy:?}"),
        }
    }
}

/// Collects bytes and yields complete lines. One framer per connection: a
/// new connection must start with a new framer, never with leftovers.
#[derive(Debug, Default)]
pub struct LineFramer {
    /// Bytes of the current, unfinished line.
    buf: Vec<u8>,
    /// The current line was already reported as too long; drop everything
    /// up to and including the next `\n`.
    discarding: bool,
}

impl LineFramer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds the bytes of one `read` and returns every frame they complete,
    /// in order.
    pub fn push(&mut self, mut chunk: &[u8]) -> Vec<Frame> {
        let mut frames = Vec::new();
        while let Some(nl) = chunk.iter().position(|&b| b == b'\n') {
            self.append(&chunk[..nl], &mut frames);
            if let Some(frame) = self.end_line() {
                frames.push(frame);
            }
            chunk = &chunk[nl + 1..];
        }
        self.append(chunk, &mut frames);
        frames
    }

    /// Bytes held for a line whose `\n` has not arrived yet. Useful for
    /// logging what was cut off when the connection closes.
    pub fn pending(&self) -> &[u8] {
        &self.buf
    }

    fn append(&mut self, bytes: &[u8], frames: &mut Vec<Frame>) {
        if self.discarding || bytes.is_empty() {
            return;
        }
        self.buf.extend_from_slice(bytes);
        // +1 leaves room for a trailing '\r', which is not counted.
        if self.buf.len() > MAX_LINE_LEN + 1 {
            frames.push(Frame::Malformed(too_long(&self.buf)));
            self.buf = Vec::new();
            self.discarding = true;
        }
    }

    /// Called at a `\n`: turns the buffered bytes into a frame.
    fn end_line(&mut self) -> Option<Frame> {
        if self.discarding {
            // Already reported; this '\n' is where we resync.
            self.discarding = false;
            return None;
        }
        let mut line = std::mem::take(&mut self.buf);
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        if line.len() > MAX_LINE_LEN {
            return Some(Frame::Malformed(too_long(&line)));
        }
        Some(match String::from_utf8(line) {
            Ok(text) => Frame::Line(text),
            Err(e) => Frame::Malformed(Malformed::InvalidUtf8 {
                lossy: String::from_utf8_lossy(e.as_bytes()).into_owned(),
            }),
        })
    }
}

fn too_long(bytes: &[u8]) -> Malformed {
    let head = &bytes[..bytes.len().min(PREVIEW_LEN)];
    Malformed::TooLong {
        preview: String::from_utf8_lossy(head).into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(s: &str) -> Frame {
        Frame::Line(s.to_owned())
    }

    fn is_too_long(frame: &Frame) -> bool {
        matches!(frame, Frame::Malformed(Malformed::TooLong { .. }))
    }

    #[test]
    fn two_messages_in_one_chunk() {
        let mut f = LineFramer::new();
        assert_eq!(
            f.push(b"TIRO 1 B7\nRESULTADO 1 AGUA\n"),
            vec![line("TIRO 1 B7"), line("RESULTADO 1 AGUA")]
        );
        assert!(f.pending().is_empty());
    }

    #[test]
    fn one_message_split_across_two_chunks() {
        let mut f = LineFramer::new();
        assert_eq!(f.push(b"RESULTA"), vec![]);
        assert_eq!(f.pending(), b"RESULTA");
        assert_eq!(f.push(b"DO 1 ACERTOU\n"), vec![line("RESULTADO 1 ACERTOU")]);
    }

    #[test]
    fn byte_by_byte() {
        let mut f = LineFramer::new();
        let mut frames = Vec::new();
        for b in b"OLA 1 ana\r\nPRONTO\n" {
            frames.extend(f.push(std::slice::from_ref(b)));
        }
        assert_eq!(frames, vec![line("OLA 1 ana"), line("PRONTO")]);
    }

    #[test]
    fn multibyte_character_split_across_chunks() {
        // "OLA 1 João\n": 'ã' is 0xC3 0xA3, split between the two reads.
        let bytes = "OLA 1 João\n".as_bytes();
        let split = bytes.iter().position(|&b| b == 0xC3).unwrap() + 1;
        let mut f = LineFramer::new();
        assert_eq!(f.push(&bytes[..split]), vec![]);
        assert_eq!(f.push(&bytes[split..]), vec![line("OLA 1 João")]);
    }

    #[test]
    fn completes_a_line_and_keeps_the_rest() {
        let mut f = LineFramer::new();
        assert_eq!(f.push(b"TIRO 2 C"), vec![]);
        assert_eq!(f.push(b"3\nTIRO"), vec![line("TIRO 2 C3")]);
        assert_eq!(f.push(b" 3 D4\n"), vec![line("TIRO 3 D4")]);
    }

    #[test]
    fn strips_only_one_trailing_cr() {
        let mut f = LineFramer::new();
        assert_eq!(
            f.push(b"PRONTO\r\nA\rB\n\r\r\n\n"),
            vec![line("PRONTO"), line("A\rB"), line("\r"), line("")]
        );
    }

    #[test]
    fn invalid_utf8_is_malformed_and_next_line_is_fine() {
        let mut f = LineFramer::new();
        let frames = f.push(b"TIRO \xFF\nPRONTO\n");
        assert_eq!(
            frames,
            vec![
                Frame::Malformed(Malformed::InvalidUtf8 {
                    lossy: "TIRO \u{FFFD}".into()
                }),
                line("PRONTO"),
            ]
        );
    }

    #[test]
    fn line_at_the_cap_is_accepted() {
        let mut f = LineFramer::new();
        let max = "x".repeat(MAX_LINE_LEN);
        assert_eq!(f.push(format!("{max}\n").as_bytes()), vec![line(&max)]);
        assert_eq!(f.push(format!("{max}\r\n").as_bytes()), vec![line(&max)]);
    }

    #[test]
    fn line_one_byte_over_the_cap_is_malformed() {
        let mut f = LineFramer::new();
        let over = "x".repeat(MAX_LINE_LEN + 1);
        let frames = f.push(format!("{over}\nPRONTO\n").as_bytes());
        assert_eq!(frames.len(), 2, "{frames:?}");
        assert!(is_too_long(&frames[0]));
        assert_eq!(frames[1], line("PRONTO"));
    }

    #[test]
    fn oversized_line_is_reported_once_then_resyncs_at_next_newline() {
        let mut f = LineFramer::new();
        // Reported as soon as it passes the cap, before any '\n' arrives.
        let frames = f.push(&[b'x'; MAX_LINE_LEN + 2]);
        assert_eq!(frames.len(), 1);
        assert!(is_too_long(&frames[0]));
        assert!(f.pending().is_empty(), "discarded bytes are not kept");

        // More of the same line: dropped silently, nothing buffered.
        assert_eq!(f.push(&[b'y'; 4096]), vec![]);
        assert!(f.pending().is_empty());

        // The '\n' ends the bad line; framing continues normally.
        assert_eq!(f.push(b"zz\nTIRO 1 A1\n"), vec![line("TIRO 1 A1")]);
    }

    #[test]
    fn too_long_preview_is_truncated() {
        let mut f = LineFramer::new();
        let frames = f.push(&[b'x'; 2 * MAX_LINE_LEN]);
        match &frames[..] {
            [Frame::Malformed(Malformed::TooLong { preview })] => {
                assert_eq!(preview.len(), PREVIEW_LEN)
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}
