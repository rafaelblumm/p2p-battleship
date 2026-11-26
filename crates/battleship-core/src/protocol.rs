//! Protocol messages and their exact wire text (class spec, version 1).
//!
//! One message per line; fields are separated by exactly one space.
//! Keywords are uppercase and `AGUA` has no accent. This module works on a
//! single line *without* its `\n` (the framer removes it); use
//! [`Message::to_line`] to get the text to write, terminator included.
//!
//! Parsing is strict: anything the spec does not allow (lowercase keywords,
//! double or trailing spaces, leading zeros, extra fields) is a
//! [`ParseError`], which the session answers with `ERRO invalida`.
//!
//! | Message | Wire |
//! |---|---|
//! | [`Message::Ola`] | `OLA 1 <apelido>` |
//! | [`Message::Pronto`] | `PRONTO` |
//! | [`Message::Tiro`] | `TIRO <seq> <coord>` |
//! | [`Message::Resultado`] | `RESULTADO <seq> AGUA \| ACERTOU \| AFUNDOU <navio> [FIM]` |
//! | [`Message::Frota`] | `FROTA PA:B2:H EN:D1:V ...` |
//! | [`Message::Erro`] | `ERRO <motivo>` |
//! | [`Message::Retomar`] | `RETOMAR <last seq sent> <last seq received>` |
//! | [`Message::Tchau`] | `TCHAU` |

use std::fmt;
use std::str::FromStr;

use crate::coord::{Coord, CoordError};
use crate::fleet::{Ship, ShipKind, ShipParseError};

/// The protocol version this program speaks.
pub const PROTOCOL_VERSION: u32 = 1;

/// One protocol message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// `OLA <version> <nickname>`. Any version number parses, so that the
    /// game can answer a wrong one with `ERRO versao`. The nickname is the
    /// rest of the line and may contain single spaces.
    Ola { version: u32, nickname: String },
    /// `PRONTO`: the fleet is placed.
    Pronto,
    /// `TIRO <seq> <coord>`. `seq` starts at 1.
    Tiro { seq: u32, coord: Coord },
    /// `RESULTADO <seq> <result>`: the answer to the `TIRO` with the same seq.
    Resultado { seq: u32, result: ShotResult },
    /// `FROTA <ship> <ship> ...`: the fleet revealed at the end. Each entry
    /// is a ship that fits on the board; whether the list is a complete,
    /// non-overlapping fleet is left to the end-of-game check.
    Frota(Vec<Ship>),
    /// `ERRO <reason>`.
    Erro(ErrorReason),
    /// `RETOMAR <last_sent> <last_received>`: the first message after a
    /// reconnect. 0 means no `TIRO` sent or received yet.
    Retomar { last_sent: u32, last_received: u32 },
    /// `TCHAU`: goodbye before closing.
    Tchau,
}

impl Message {
    /// The `OLA` this program sends.
    pub fn ola(nickname: impl Into<String>) -> Self {
        Message::Ola {
            version: PROTOCOL_VERSION,
            nickname: nickname.into(),
        }
    }

    /// The wire text with its `\n` terminator, ready to write to the socket.
    pub fn to_line(&self) -> String {
        format!("{self}\n")
    }
}

/// What a shot hit, as reported in `RESULTADO`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShotResult {
    /// `AGUA`: water, a miss.
    Agua,
    /// `ACERTOU`: a hit that did not sink the ship.
    Acertou,
    /// `AFUNDOU <navio>`: the hit sank this ship. `fim` (`FIM`) means it was
    /// the last ship of the fleet, which ends the game. `FIM` is only valid
    /// here: the final shot of a game always sinks a ship.
    Afundou { ship: ShipKind, fim: bool },
}

impl ShotResult {
    /// True if this result ends the game.
    pub fn is_fim(self) -> bool {
        matches!(self, ShotResult::Afundou { fim: true, .. })
    }
}

impl fmt::Display for ShotResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShotResult::Agua => f.write_str("AGUA"),
            ShotResult::Acertou => f.write_str("ACERTOU"),
            ShotResult::Afundou { ship, fim: false } => write!(f, "AFUNDOU {ship}"),
            ShotResult::Afundou { ship, fim: true } => write!(f, "AFUNDOU {ship} FIM"),
        }
    }
}

/// The reason in an `ERRO`. The four this program sends are kept brief and
/// generic; anything else a peer sends is kept as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErrorReason {
    /// `versao`: `OLA` with a version other than 1.
    Versao,
    /// `invalida`: the line could not be parsed.
    Invalida,
    /// `turno`: the message is not allowed right now.
    Turno,
    /// `repetida`: a new `TIRO` at a coordinate already shot.
    Repetida,
    /// Any other reason a peer sent.
    Other(String),
}

impl ErrorReason {
    pub fn as_str(&self) -> &str {
        match self {
            ErrorReason::Versao => "versao",
            ErrorReason::Invalida => "invalida",
            ErrorReason::Turno => "turno",
            ErrorReason::Repetida => "repetida",
            ErrorReason::Other(text) => text,
        }
    }

    fn from_text(text: String) -> Self {
        match text.as_str() {
            "versao" => ErrorReason::Versao,
            "invalida" => ErrorReason::Invalida,
            "turno" => ErrorReason::Turno,
            "repetida" => ErrorReason::Repetida,
            _ => ErrorReason::Other(text),
        }
    }
}

impl fmt::Display for ErrorReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Display for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Message::Ola { version, nickname } => write!(f, "OLA {version} {nickname}"),
            Message::Pronto => f.write_str("PRONTO"),
            Message::Tiro { seq, coord } => write!(f, "TIRO {seq} {coord}"),
            Message::Resultado { seq, result } => write!(f, "RESULTADO {seq} {result}"),
            Message::Frota(ships) => {
                f.write_str("FROTA")?;
                for ship in ships {
                    write!(f, " {ship}")?;
                }
                Ok(())
            }
            Message::Erro(reason) => write!(f, "ERRO {reason}"),
            Message::Retomar {
                last_sent,
                last_received,
            } => write!(f, "RETOMAR {last_sent} {last_received}"),
            Message::Tchau => f.write_str("TCHAU"),
        }
    }
}

/// True if `text` can be sent as a nickname or an `ERRO` reason and parsed
/// back unchanged: not empty, no control characters, no leading, trailing or
/// double spaces.
pub fn is_valid_text_field(text: &str) -> bool {
    !text.is_empty()
        && !text.chars().any(char::is_control)
        && text.split(' ').all(|word| !word.is_empty())
}

/// Why a line is not a valid message. Only for the local log: the peer
/// just gets `ERRO invalida`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// The line is empty.
    Empty,
    /// Two spaces in a row, or a leading or trailing space.
    EmptyField,
    /// The first field is not a known keyword (keywords are uppercase).
    UnknownCommand(String),
    /// The keyword is known but has the wrong number of fields after it.
    FieldCount {
        command: &'static str,
        expected: &'static str,
        found: usize,
    },
    /// A number field (seq or version) is not a plain decimal number in
    /// range. `field` names it.
    BadNumber {
        field: &'static str,
        text: String,
    },
    BadCoord(CoordError),
    /// Not `AGUA`, `ACERTOU` or `AFUNDOU <navio> [FIM]`.
    BadResult(String),
    /// A ship (in `AFUNDOU` or `FROTA`) is malformed or off the board.
    BadShip(ShipParseError),
    /// A control character inside the line.
    ControlChar,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::Empty => f.write_str("empty line"),
            ParseError::EmptyField => {
                f.write_str("empty field (double, leading or trailing space)")
            }
            ParseError::UnknownCommand(c) => write!(f, "unknown command {c:?}"),
            ParseError::FieldCount {
                command,
                expected,
                found,
            } => write!(f, "{command} takes {expected} field(s), got {found}"),
            ParseError::BadNumber { field, text } => write!(f, "bad {field} {text:?}"),
            ParseError::BadCoord(e) => write!(f, "bad coordinate: {e}"),
            ParseError::BadResult(s) => write!(f, "bad result {s:?}"),
            ParseError::BadShip(e) => write!(f, "bad ship: {e}"),
            ParseError::ControlChar => f.write_str("control character in line"),
        }
    }
}

impl std::error::Error for ParseError {}

/// Parses one line (without its `\n`).
pub fn parse(line: &str) -> Result<Message, ParseError> {
    if line.is_empty() {
        return Err(ParseError::Empty);
    }
    if line.chars().any(char::is_control) {
        return Err(ParseError::ControlChar);
    }
    let fields: Vec<&str> = line.split(' ').collect();
    if fields.iter().any(|f| f.is_empty()) {
        return Err(ParseError::EmptyField);
    }
    let (command, args) = (fields[0], &fields[1..]);

    let count = |command: &'static str, expected: &'static str| ParseError::FieldCount {
        command,
        expected,
        found: args.len(),
    };

    match command {
        "OLA" => {
            let [version, nickname @ ..] = args else {
                return Err(count("OLA", "2"));
            };
            if nickname.is_empty() {
                return Err(count("OLA", "2"));
            }
            Ok(Message::Ola {
                version: number("version", version)?,
                nickname: nickname.join(" "),
            })
        }
        "PRONTO" => match args {
            [] => Ok(Message::Pronto),
            _ => Err(count("PRONTO", "0")),
        },
        "TIRO" => {
            let [seq, coord] = args else {
                return Err(count("TIRO", "2"));
            };
            Ok(Message::Tiro {
                seq: shot_seq(seq)?,
                coord: coord.parse().map_err(ParseError::BadCoord)?,
            })
        }
        "RESULTADO" => {
            let [seq, result @ ..] = args else {
                return Err(count("RESULTADO", "2 to 4"));
            };
            if result.is_empty() {
                return Err(count("RESULTADO", "2 to 4"));
            }
            Ok(Message::Resultado {
                seq: shot_seq(seq)?,
                result: shot_result(result)?,
            })
        }
        "FROTA" => {
            if args.is_empty() {
                return Err(count("FROTA", "at least 1"));
            }
            let ships = args
                .iter()
                .map(|s| s.parse().map_err(ParseError::BadShip))
                .collect::<Result<_, _>>()?;
            Ok(Message::Frota(ships))
        }
        "ERRO" => {
            if args.is_empty() {
                return Err(count("ERRO", "at least 1"));
            }
            Ok(Message::Erro(ErrorReason::from_text(args.join(" "))))
        }
        "RETOMAR" => {
            let [last_sent, last_received] = args else {
                return Err(count("RETOMAR", "2"));
            };
            Ok(Message::Retomar {
                last_sent: number("last sent seq", last_sent)?,
                last_received: number("last received seq", last_received)?,
            })
        }
        "TCHAU" => match args {
            [] => Ok(Message::Tchau),
            _ => Err(count("TCHAU", "0")),
        },
        other => Err(ParseError::UnknownCommand(other.to_owned())),
    }
}

impl FromStr for Message {
    type Err = ParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        parse(s)
    }
}

/// A plain decimal `u32`: digits only, no sign, no leading zero.
fn number(field: &'static str, text: &str) -> Result<u32, ParseError> {
    let bad = || ParseError::BadNumber {
        field,
        text: text.to_owned(),
    };
    let plain = text.bytes().all(|b| b.is_ascii_digit()) && (text == "0" || !text.starts_with('0'));
    if !plain {
        return Err(bad());
    }
    text.parse().map_err(|_| bad())
}

/// The seq of a `TIRO` or `RESULTADO`: starts at 1, so 0 is invalid.
fn shot_seq(text: &str) -> Result<u32, ParseError> {
    match number("seq", text)? {
        0 => Err(ParseError::BadNumber {
            field: "seq",
            text: text.to_owned(),
        }),
        seq => Ok(seq),
    }
}

fn shot_result(fields: &[&str]) -> Result<ShotResult, ParseError> {
    match fields {
        ["AGUA"] => Ok(ShotResult::Agua),
        ["ACERTOU"] => Ok(ShotResult::Acertou),
        ["AFUNDOU", ship] => Ok(ShotResult::Afundou {
            ship: ship.parse().map_err(ParseError::BadShip)?,
            fim: false,
        }),
        ["AFUNDOU", ship, "FIM"] => Ok(ShotResult::Afundou {
            ship: ship.parse().map_err(ParseError::BadShip)?,
            fim: true,
        }),
        _ => Err(ParseError::BadResult(fields.join(" "))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet::Orientation;

    fn c(s: &str) -> Coord {
        s.parse().unwrap()
    }

    fn ship(s: &str) -> Ship {
        s.parse().unwrap()
    }

    /// Every message variant, with the exact text the spec shows for it.
    fn examples() -> Vec<(&'static str, Message)> {
        use ShipKind::*;
        vec![
            ("OLA 1 ana", Message::ola("ana")),
            (
                "OLA 1 Ana Paula",
                Message::Ola {
                    version: 1,
                    nickname: "Ana Paula".into(),
                },
            ),
            (
                "OLA 2 beto",
                Message::Ola {
                    version: 2,
                    nickname: "beto".into(),
                },
            ),
            ("OLA 1 João", Message::ola("João")),
            ("PRONTO", Message::Pronto),
            (
                "TIRO 1 B7",
                Message::Tiro {
                    seq: 1,
                    coord: c("B7"),
                },
            ),
            (
                "TIRO 42 J10",
                Message::Tiro {
                    seq: 42,
                    coord: c("J10"),
                },
            ),
            (
                "RESULTADO 1 AGUA",
                Message::Resultado {
                    seq: 1,
                    result: ShotResult::Agua,
                },
            ),
            (
                "RESULTADO 2 ACERTOU",
                Message::Resultado {
                    seq: 2,
                    result: ShotResult::Acertou,
                },
            ),
            (
                "RESULTADO 3 AFUNDOU CR",
                Message::Resultado {
                    seq: 3,
                    result: ShotResult::Afundou {
                        ship: CR,
                        fim: false,
                    },
                },
            ),
            (
                "RESULTADO 17 AFUNDOU DE FIM",
                Message::Resultado {
                    seq: 17,
                    result: ShotResult::Afundou {
                        ship: DE,
                        fim: true,
                    },
                },
            ),
            (
                "FROTA PA:B2:H EN:D1:V",
                Message::Frota(vec![ship("PA:B2:H"), ship("EN:D1:V")]),
            ),
            (
                "FROTA PA:A1:H EN:B1:H CR:J8:H CR:D10:V DE:I1:V DE:E5:V",
                Message::Frota(vec![
                    Ship::new(PA, c("A1"), Orientation::Horizontal).unwrap(),
                    Ship::new(EN, c("B1"), Orientation::Horizontal).unwrap(),
                    Ship::new(CR, c("J8"), Orientation::Horizontal).unwrap(),
                    Ship::new(CR, c("D10"), Orientation::Vertical).unwrap(),
                    Ship::new(DE, c("I1"), Orientation::Vertical).unwrap(),
                    Ship::new(DE, c("E5"), Orientation::Vertical).unwrap(),
                ]),
            ),
            ("ERRO versao", Message::Erro(ErrorReason::Versao)),
            ("ERRO invalida", Message::Erro(ErrorReason::Invalida)),
            ("ERRO turno", Message::Erro(ErrorReason::Turno)),
            ("ERRO repetida", Message::Erro(ErrorReason::Repetida)),
            (
                "ERRO fora de turno",
                Message::Erro(ErrorReason::Other("fora de turno".into())),
            ),
            (
                "RETOMAR 3 2",
                Message::Retomar {
                    last_sent: 3,
                    last_received: 2,
                },
            ),
            (
                "RETOMAR 0 0",
                Message::Retomar {
                    last_sent: 0,
                    last_received: 0,
                },
            ),
            ("TCHAU", Message::Tchau),
        ]
    }

    #[test]
    fn parses_every_message() {
        for (text, message) in examples() {
            assert_eq!(parse(text), Ok(message), "{text:?}");
        }
    }

    #[test]
    fn formats_every_message_exactly() {
        for (text, message) in examples() {
            assert_eq!(message.to_string(), text);
        }
    }

    #[test]
    fn round_trips_every_message() {
        for (text, _) in examples() {
            assert_eq!(parse(text).unwrap().to_string(), text);
        }
    }

    #[test]
    fn to_line_adds_the_terminator() {
        assert_eq!(Message::Pronto.to_line(), "PRONTO\n");
        assert_eq!(Message::ola("ana").to_line(), "OLA 1 ana\n");
    }

    #[test]
    fn spec_example_conversation_parses() {
        for line in [
            "OLA 1 ana",
            "OLA 1 beto",
            "PRONTO",
            "TIRO 1 B7",
            "RESULTADO 1 AGUA",
            "TIRO 1 C3",
            "RESULTADO 1 ACERTOU",
        ] {
            assert!(parse(line).is_ok(), "{line}");
        }
    }

    #[test]
    fn fim_is_only_detected_on_afundou_fim() {
        let result = |s: &str| match parse(s).unwrap() {
            Message::Resultado { result, .. } => result,
            other => panic!("{other:?}"),
        };
        assert!(result("RESULTADO 1 AFUNDOU PA FIM").is_fim());
        assert!(!result("RESULTADO 1 AFUNDOU PA").is_fim());
        assert!(!result("RESULTADO 1 ACERTOU").is_fim());
    }

    fn err(line: &str) -> ParseError {
        match parse(line) {
            Err(e) => e,
            Ok(m) => panic!("{line:?} parsed as {m:?}"),
        }
    }

    #[test]
    fn rejects_empty_and_spacing_errors() {
        assert_eq!(err(""), ParseError::Empty);
        for line in [
            " PRONTO",
            "PRONTO ",
            "TIRO  1 B7",
            "TIRO 1 B7 ",
            "OLA 1 ana  paula",
            " ",
        ] {
            assert_eq!(err(line), ParseError::EmptyField, "{line:?}");
        }
    }

    #[test]
    fn rejects_control_characters() {
        for line in ["PRONTO\n", "PRONTO\r", "TIRO\t1 B7", "OLA 1 a\u{7}na"] {
            assert_eq!(err(line), ParseError::ControlChar, "{line:?}");
        }
    }

    #[test]
    fn rejects_unknown_and_lowercase_commands() {
        for line in [
            "pronto",
            "Pronto",
            "OLÁ 1 ana",
            "HELLO",
            "TIROS 1 B7",
            "RESULTADOS 1 AGUA",
        ] {
            assert!(
                matches!(err(line), ParseError::UnknownCommand(_)),
                "{line:?}"
            );
        }
    }

    #[test]
    fn rejects_wrong_field_counts() {
        for line in [
            "OLA",
            "OLA 1",
            "PRONTO JA",
            "TIRO",
            "TIRO 1",
            "TIRO 1 B7 C3",
            "RESULTADO",
            "RESULTADO 1",
            "FROTA",
            "ERRO",
            "RETOMAR",
            "RETOMAR 1",
            "RETOMAR 1 2 3",
            "TCHAU AGORA",
        ] {
            assert!(
                matches!(err(line), ParseError::FieldCount { .. }),
                "{line:?}"
            );
        }
    }

    #[test]
    fn rejects_bad_numbers() {
        for line in [
            "OLA um ana",
            "OLA -1 ana",
            "OLA 01 ana",
            "TIRO 0 B7",
            "TIRO 01 B7",
            "TIRO +1 B7",
            "TIRO x B7",
            "TIRO 4294967296 B7",
            "RESULTADO 0 AGUA",
            "RETOMAR -1 0",
            "RETOMAR 1 02",
        ] {
            assert!(
                matches!(err(line), ParseError::BadNumber { .. }),
                "{line:?}"
            );
        }
        // The largest seq still parses.
        assert!(parse("TIRO 4294967295 B7").is_ok());
    }

    #[test]
    fn rejects_bad_coordinates() {
        for line in [
            "TIRO 1 K1",
            "TIRO 1 b7",
            "TIRO 1 A11",
            "TIRO 1 B07",
            "TIRO 1 7B",
        ] {
            assert!(matches!(err(line), ParseError::BadCoord(_)), "{line:?}");
        }
    }

    #[test]
    fn rejects_bad_results() {
        for line in [
            "RESULTADO 1 ÁGUA",
            "RESULTADO 1 agua",
            "RESULTADO 1 AGUA FIM",
            "RESULTADO 1 ACERTOU FIM",
            "RESULTADO 1 AFUNDOU",
            "RESULTADO 1 AFUNDOU PA FIM X",
            "RESULTADO 1 AFUNDOU PA fim",
            "RESULTADO 1 ERROU",
        ] {
            assert!(matches!(err(line), ParseError::BadResult(_)), "{line:?}");
        }
        assert!(matches!(
            err("RESULTADO 1 AFUNDOU SU"),
            ParseError::BadShip(_)
        ));
        assert!(matches!(
            err("RESULTADO 1 AFUNDOU cr"),
            ParseError::BadShip(_)
        ));
    }

    #[test]
    fn rejects_bad_frota_entries() {
        for line in [
            "FROTA PA:B2",
            "FROTA PA-B2-H",
            "FROTA PA:B2:H EN:D1",
            "FROTA XX:B2:H",
            "FROTA PA:Z2:H",
            "FROTA PA:B2:X",
            "FROTA PA:B7:H",
        ] {
            assert!(matches!(err(line), ParseError::BadShip(_)), "{line:?}");
        }
    }

    #[test]
    fn frota_with_an_incomplete_fleet_still_parses() {
        // Composition and overlaps are checked at the end of the game, where a
        // bad fleet is reported as a discrepancy rather than an ERRO.
        assert!(parse("FROTA PA:A1:H PA:A1:H").is_ok());
    }

    #[test]
    fn text_field_validation() {
        assert!(is_valid_text_field("ana"));
        assert!(is_valid_text_field("Ana Paula"));
        for bad in ["", " ana", "ana ", "ana  paula", "ana\n", "a\tb"] {
            assert!(!is_valid_text_field(bad), "{bad:?}");
        }
    }

    #[test]
    fn error_messages_are_readable() {
        assert_eq!(err("TIRO 1").to_string(), "TIRO takes 2 field(s), got 1");
        assert_eq!(err("tiro 1 B7").to_string(), "unknown command \"tiro\"");
        assert_eq!(err("TIRO 0 B7").to_string(), "bad seq \"0\"");
    }
}
