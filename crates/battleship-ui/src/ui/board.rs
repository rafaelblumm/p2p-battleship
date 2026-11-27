//! The two boards, drawn from core's read-only views.
//!
//! ```text
//!      1  2  3  4  5  6  7  8  9 10
//!  A   ■  ■  ✕  ■  ■  ·  ·  ·  ·  ·
//!  B   ·  ○  ·  ·  ·  ·  ·  ·  ·  ·
//!  ...
//! ```
//!
//! Each square is three columns wide, so a board is 33 columns by 11 rows
//! (one row of column numbers, ten rows A to J). The lines are drawn with a
//! `Paragraph`, which clips on small terminals instead of panicking.

use battleship_core::{
    BOARD_SIZE, Coord, OwnBoardView, OwnCell, Ship, TargetBoardView, TargetCell,
};
use ratatui::style::{Color, Modifier, Style};

use super::placement::Preview;
use ratatui::text::{Line, Span};

/// Width of a drawn board: the row label plus ten 3-column squares.
pub const BOARD_WIDTH: u16 = 3 + 3 * BOARD_SIZE as u16;
/// Height of a drawn board: the column numbers plus ten rows.
pub const BOARD_ROWS: u16 = 1 + BOARD_SIZE as u16;

pub const WATER: &str = "·";
pub const MISS: &str = "○";
pub const SHIP: &str = "■";
pub const HIT: &str = "✕";
pub const SUNK: &str = "▓";
pub const PENDING: &str = "?";
pub const MISMATCH: &str = "!";

/// Legend for the own board while placing the fleet.
pub const PLACEMENT_LEGEND: &str = " setas movem · R gira · ⌫ desfaz ";
/// Legend for the own board (shown in its bottom border).
pub const OWN_LEGEND: &str = " ■ navio ✕ atingido ▓ afundado ○ água ";
/// Legend for the target board.
pub const TARGET_LEGEND: &str = " ○ água ✕ acertou CR afundou ? espera ";
/// Legend for the target board once the opponent's fleet is revealed.
pub const REVEALED_LEGEND: &str = " ○ água ✕ acerto ■ revelado ! diverge ";

fn water() -> Style {
    Style::default().fg(Color::DarkGray)
}

fn miss() -> Style {
    Style::default().fg(Color::Cyan)
}

fn hit() -> Style {
    Style::default()
        .fg(Color::Yellow)
        .add_modifier(Modifier::BOLD)
}

fn sunk() -> Style {
    Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
}

/// My board: my ships and the opponent's shots at them. `None` (fleet not
/// placed yet) draws open water.
pub fn own_lines(view: Option<&OwnBoardView>) -> Vec<Line<'static>> {
    grid(
        |coord| match view.map_or(OwnCell::Water, |v| v.cell(coord)) {
            OwnCell::Water => (WATER.into(), water()),
            OwnCell::Miss => (MISS.into(), miss()),
            OwnCell::Ship(_) => (SHIP.into(), Style::default().fg(Color::White)),
            OwnCell::Hit(_) => (HIT.into(), hit()),
            OwnCell::Sunk(_) => (SUNK.into(), sunk()),
        },
    )
}

/// My board while placing: the ships placed so far and the next one at the
/// cursor, green where it may go and red where it may not.
pub fn placement_lines(placed: &[Ship], preview: Option<&Preview>) -> Vec<Line<'static>> {
    let preview_style = match preview.map(|p| p.result.is_ok()) {
        Some(true) => Style::default()
            .fg(Color::Green)
            .add_modifier(Modifier::BOLD),
        _ => Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
    };
    grid(|coord| {
        if preview.is_some_and(|p| p.cells.contains(&coord)) {
            (SHIP.into(), preview_style)
        } else if placed.iter().any(|s| s.covers(coord)) {
            (SHIP.into(), Style::default().fg(Color::White))
        } else {
            (WATER.into(), water())
        }
    })
}

/// Extra marks on the target board, beyond the answers already received.
#[derive(Debug, Clone, Default)]
pub struct TargetMarks {
    /// My shot waiting for its `RESULTADO`.
    pub pending: Option<Coord>,
    /// The selected square (highlighted).
    pub cursor: Option<Coord>,
    /// The opponent's fleet, once revealed at the end: drawn on squares I
    /// never shot.
    pub revealed: Vec<Ship>,
    /// Squares whose answer did not match the revealed fleet.
    pub mismatched: Vec<Coord>,
}

/// The opponent's board as far as I know it: my shots and their answers.
/// The square of a sinking shot shows the ship's code.
pub fn target_lines(view: &TargetBoardView, marks: &TargetMarks) -> Vec<Line<'static>> {
    grid(|coord| {
        let (text, style) = target_square(view, marks, coord);
        if marks.cursor == Some(coord) {
            (text, style.add_modifier(Modifier::REVERSED))
        } else {
            (text, style)
        }
    })
}

fn target_square(view: &TargetBoardView, marks: &TargetMarks, coord: Coord) -> (String, Style) {
    if marks.pending == Some(coord) {
        let style = Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::SLOW_BLINK);
        return (PENDING.into(), style);
    }
    if marks.mismatched.contains(&coord) {
        let style = Style::default()
            .fg(Color::Magenta)
            .add_modifier(Modifier::BOLD);
        return (MISMATCH.into(), style);
    }
    match view.cell(coord) {
        TargetCell::Unknown if marks.revealed.iter().any(|s| s.covers(coord)) => {
            (SHIP.into(), Style::default().fg(Color::Blue))
        }
        TargetCell::Unknown => (WATER.into(), water()),
        TargetCell::Miss => (MISS.into(), miss()),
        TargetCell::Hit => (HIT.into(), hit()),
        TargetCell::Sunk(kind) => (kind.code().into(), sunk()),
    }
}

/// The labelled grid; `square` gives each square's text (1 or 2 columns)
/// and style.
fn grid(square: impl Fn(Coord) -> (String, Style)) -> Vec<Line<'static>> {
    let label = Style::default()
        .fg(Color::Gray)
        .add_modifier(Modifier::BOLD);
    let mut header = vec![Span::raw("   ")];
    header.extend((1..=BOARD_SIZE).map(|n| Span::styled(format!("{n:>3}"), label)));
    let mut lines = vec![Line::from(header)];
    for row in 0..BOARD_SIZE {
        let first = Coord::new(row, 0).expect("on the board");
        let mut spans = vec![Span::styled(format!(" {} ", first.row_letter()), label)];
        for col in 0..BOARD_SIZE {
            let (text, style) = square(Coord::new(row, col).expect("on the board"));
            // Right-aligned in three columns, like the numbers above.
            spans.push(Span::styled(format!("{text:>3}"), style));
        }
        lines.push(Line::from(spans));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use battleship_core::{Fleet, Orientation, OwnBoard, Ship, ShipKind, ShotResult, TargetBoard};

    fn c(s: &str) -> Coord {
        s.parse().unwrap()
    }

    fn text(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|l| l.to_string()).collect()
    }

    /// The symbol drawn at `coord` (row label is 3 columns, squares 3 each).
    fn at(lines: &[Line], coord: Coord) -> String {
        let row = lines[1 + coord.row()].to_string();
        let start = 3 + 3 * coord.col();
        row.chars()
            .skip(start)
            .take(3)
            .collect::<String>()
            .trim()
            .to_owned()
    }

    fn board() -> OwnBoard {
        use Orientation::{Horizontal as H, Vertical as V};
        use ShipKind::*;
        let ship = |k, s: &str, o| Ship::new(k, c(s), o).unwrap();
        OwnBoard::new(
            Fleet::new([
                ship(PA, "A1", H),
                ship(EN, "B1", H),
                ship(CR, "J8", H),
                ship(CR, "C4", V),
                ship(DE, "I1", V),
                ship(DE, "E6", V),
            ])
            .unwrap(),
        )
    }

    #[test]
    fn labels_and_size() {
        let lines = own_lines(None);
        let rows = text(&lines);
        assert_eq!(rows.len(), BOARD_ROWS as usize);
        assert_eq!(rows[0], "     1  2  3  4  5  6  7  8  9 10");
        for (i, letter) in "ABCDEFGHIJ".chars().enumerate() {
            assert!(
                rows[1 + i].starts_with(&format!(" {letter} ")),
                "{}",
                rows[1 + i]
            );
            assert_eq!(rows[1 + i].chars().count(), BOARD_WIDTH as usize);
        }
        assert_eq!(rows[0].chars().count(), BOARD_WIDTH as usize);
    }

    #[test]
    fn unplaced_fleet_is_open_water() {
        let lines = own_lines(None);
        assert!(Coord::all().all(|sq| at(&lines, sq) == WATER));
    }

    #[test]
    fn own_board_shows_ships_hits_sinks_and_misses() {
        let mut own = board();
        own.receive_shot(1, c("A1")).unwrap(); // hit on the PA
        own.receive_shot(2, c("I1")).unwrap(); // DE I1-J1...
        own.receive_shot(3, c("J1")).unwrap(); // ...sunk
        own.receive_shot(4, c("G7")).unwrap(); // miss
        let lines = own_lines(Some(&own.view()));
        assert_eq!(at(&lines, c("A1")), HIT);
        assert_eq!(at(&lines, c("A2")), SHIP);
        assert_eq!(at(&lines, c("I1")), SUNK);
        assert_eq!(at(&lines, c("J1")), SUNK);
        assert_eq!(at(&lines, c("G7")), MISS);
        assert_eq!(at(&lines, c("G8")), WATER);
        assert_eq!(at(&lines, c("J10")), SHIP);
        assert_eq!(text(&lines)[1], " A   ✕  ■  ■  ■  ■  ·  ·  ·  ·  ·");
    }

    #[test]
    fn target_board_shows_answers_and_the_pending_shot() {
        let mut target = TargetBoard::new();
        target.record(1, c("B7"), ShotResult::Agua).unwrap();
        target.record(2, c("C3"), ShotResult::Acertou).unwrap();
        let sank = ShotResult::Afundou {
            ship: ShipKind::CR,
            fim: false,
        };
        target.record(3, c("C4"), sank).unwrap();
        let marks = TargetMarks {
            pending: Some(c("J10")),
            ..TargetMarks::default()
        };
        let lines = target_lines(&target.view(), &marks);
        assert_eq!(at(&lines, c("B7")), MISS);
        assert_eq!(at(&lines, c("C3")), HIT);
        assert_eq!(at(&lines, c("C4")), "CR");
        assert_eq!(at(&lines, c("J10")), PENDING);
        assert_eq!(at(&lines, c("A1")), WATER);
        assert_eq!(text(&lines)[3], " C   ·  ·  ✕ CR  ·  ·  ·  ·  ·  ·");
    }

    #[test]
    fn legends_fit_inside_a_pane() {
        // Half of an 80-column terminal, minus the borders.
        for legend in [OWN_LEGEND, TARGET_LEGEND, REVEALED_LEGEND, PLACEMENT_LEGEND] {
            assert!(legend.chars().count() <= 38, "{legend}");
        }
    }

    #[test]
    fn cursor_square_is_highlighted() {
        let target = TargetBoard::new();
        let marks = TargetMarks {
            cursor: Some(c("C5")),
            ..TargetMarks::default()
        };
        let lines = target_lines(&target.view(), &marks);
        // Row C, square 5 (after the row label span).
        let span = &lines[1 + 2].spans[1 + 4];
        assert!(span.style.add_modifier.contains(Modifier::REVERSED));
        let other = &lines[1 + 2].spans[1 + 3];
        assert!(!other.style.add_modifier.contains(Modifier::REVERSED));
    }

    #[test]
    fn revealed_fleet_and_mismatches_are_drawn() {
        let mut target = TargetBoard::new();
        target.record(1, c("C4"), ShotResult::Acertou).unwrap();
        target.record(2, c("G7"), ShotResult::Acertou).unwrap();
        let marks = TargetMarks {
            revealed: vec![Ship::new(ShipKind::CR, c("C4"), Orientation::Vertical).unwrap()],
            mismatched: vec![c("G7")],
            ..TargetMarks::default()
        };
        let lines = target_lines(&target.view(), &marks);
        assert_eq!(at(&lines, c("C4")), HIT, "a shot square keeps its answer");
        assert_eq!(at(&lines, c("D4")), SHIP, "never shot: the revealed ship");
        assert_eq!(at(&lines, c("E4")), SHIP);
        assert_eq!(at(&lines, c("F4")), WATER);
        assert_eq!(at(&lines, c("G7")), MISMATCH);
    }
}
