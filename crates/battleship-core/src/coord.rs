//! Board coordinates: row `A`..`J`, column `1`..`10`.
//!
//! The wire form is the row letter followed by the column number with no
//! separator and no leading zero, exactly as in the class spec: `A1`, `B7`,
//! `J10`. Parsing is strict (uppercase only) so that every accepted string
//! formats back to itself.

use std::fmt;
use std::str::FromStr;

/// Rows and columns on the board.
pub const BOARD_SIZE: usize = 10;

const ROW_LETTERS: &[u8; BOARD_SIZE] = b"ABCDEFGHIJ";

/// A square on the 10×10 board. Stored as 0-based indices so it can index a
/// grid directly; ordered row by row (`A1 < A2 < … < A10 < B1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Coord {
    row: u8,
    col: u8,
}

impl Coord {
    /// From 0-based indices: `new(0, 0)` is `A1`, `new(9, 9)` is `J10`.
    /// `None` if either index is off the board.
    pub fn new(row: usize, col: usize) -> Option<Self> {
        (row < BOARD_SIZE && col < BOARD_SIZE).then_some(Self {
            row: row as u8,
            col: col as u8,
        })
    }

    /// 0-based row index (`A` is 0).
    pub fn row(self) -> usize {
        self.row.into()
    }

    /// 0-based column index (`1` is 0).
    pub fn col(self) -> usize {
        self.col.into()
    }

    /// Row as on the wire: `'A'`..=`'J'`.
    pub fn row_letter(self) -> char {
        ROW_LETTERS[self.row()].into()
    }

    /// Column as on the wire: 1..=10.
    pub fn col_number(self) -> usize {
        self.col() + 1
    }

    /// Every square, `A1` to `J10`, row by row.
    pub fn all() -> impl Iterator<Item = Coord> {
        (0..BOARD_SIZE).flat_map(|r| (0..BOARD_SIZE).map(move |c| Coord::new(r, c).unwrap()))
    }
}

impl fmt::Display for Coord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.row_letter(), self.col_number())
    }
}

/// Why a string is not a coordinate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoordError {
    /// The string is empty.
    Empty,
    /// The first character is not one of `A`..`J`.
    BadRow(char),
    /// The text after the row is not a plain decimal number (missing, not
    /// digits, or with a leading zero).
    BadColumn(String),
    /// The column is a number, but not 1..=10.
    ColumnOutOfRange(String),
}

impl fmt::Display for CoordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CoordError::Empty => f.write_str("empty coordinate"),
            CoordError::BadRow(c) => write!(f, "row {c:?} is not a letter from A to J"),
            CoordError::BadColumn(s) => write!(f, "column {s:?} is not a number"),
            CoordError::ColumnOutOfRange(s) => write!(f, "column {s} is not between 1 and 10"),
        }
    }
}

impl std::error::Error for CoordError {}

impl FromStr for Coord {
    type Err = CoordError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut chars = s.chars();
        let letter = chars.next().ok_or(CoordError::Empty)?;
        let row = ROW_LETTERS
            .iter()
            .position(|&b| char::from(b) == letter)
            .ok_or(CoordError::BadRow(letter))?;

        let digits = chars.as_str();
        let is_number = !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
            && !(digits.len() > 1 && digits.starts_with('0'));
        if !is_number {
            return Err(CoordError::BadColumn(digits.to_owned()));
        }
        let out_of_range = || CoordError::ColumnOutOfRange(digits.to_owned());
        // Anything longer than two digits is out of range (and might overflow).
        let number: usize = if digits.len() > 2 {
            return Err(out_of_range());
        } else {
            digits.parse().map_err(|_| out_of_range())?
        };
        if !(1..=BOARD_SIZE).contains(&number) {
            return Err(out_of_range());
        }
        Ok(Coord::new(row, number - 1).expect("row and column checked above"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<Coord, CoordError> {
        s.parse()
    }

    #[test]
    fn parses_corners_and_edges() {
        let cases = [
            ("A1", 0, 0),
            ("A10", 0, 9),
            ("J1", 9, 0),
            ("J10", 9, 9),
            ("B7", 1, 6),
            ("E5", 4, 4),
        ];
        for (text, row, col) in cases {
            assert_eq!(parse(text), Ok(Coord::new(row, col).unwrap()), "{text}");
        }
    }

    #[test]
    fn accessors_use_wire_values() {
        let c = parse("J10").unwrap();
        assert_eq!((c.row(), c.col()), (9, 9));
        assert_eq!((c.row_letter(), c.col_number()), ('J', 10));
    }

    #[test]
    fn every_square_round_trips() {
        let all: Vec<Coord> = Coord::all().collect();
        assert_eq!(all.len(), 100);
        assert_eq!(all.first().unwrap().to_string(), "A1");
        assert_eq!(all.last().unwrap().to_string(), "J10");
        for c in all {
            assert_eq!(parse(&c.to_string()), Ok(c));
        }
    }

    #[test]
    fn new_rejects_off_board_indices() {
        assert!(Coord::new(10, 0).is_none());
        assert!(Coord::new(0, 10).is_none());
        assert!(Coord::new(9, 9).is_some());
    }

    #[test]
    fn rejects_empty() {
        assert_eq!(parse(""), Err(CoordError::Empty));
    }

    #[test]
    fn rejects_bad_rows() {
        for (text, letter) in [
            ("K1", 'K'),
            ("b7", 'b'),
            ("@1", '@'),
            ("11", '1'),
            (" B7", ' '),
            ("Á1", 'Á'),
        ] {
            assert_eq!(parse(text), Err(CoordError::BadRow(letter)), "{text:?}");
        }
    }

    #[test]
    fn rejects_malformed_columns() {
        for text in [
            "B", "BB7", "B 7", "B7 ", "B07", "B00", "B+7", "B-1", "B7x", "B1.0", "B٧",
        ] {
            assert!(
                matches!(parse(text), Err(CoordError::BadColumn(_))),
                "{text:?} gave {:?}",
                parse(text)
            );
        }
    }

    #[test]
    fn rejects_out_of_range_columns() {
        for text in ["A0", "A11", "J99", "C100", "D99999999999999999999999"] {
            assert!(
                matches!(parse(text), Err(CoordError::ColumnOutOfRange(_))),
                "{text:?} gave {:?}",
                parse(text)
            );
        }
    }

    #[test]
    fn orders_row_by_row() {
        assert!(parse("A10").unwrap() < parse("B1").unwrap());
        assert!(parse("A2").unwrap() < parse("A10").unwrap());
    }

    #[test]
    fn error_messages_are_readable() {
        assert_eq!(
            parse("K1").unwrap_err().to_string(),
            "row 'K' is not a letter from A to J"
        );
        assert_eq!(
            parse("A11").unwrap_err().to_string(),
            "column 11 is not between 1 and 10"
        );
    }
}
