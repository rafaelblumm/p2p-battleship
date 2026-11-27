//! Manual fleet placement: the state behind the placement screen.
//!
//! Ships are placed one at a time in the fixed order of
//! `FLEET_COMPOSITION` (PA, EN, CR, CR, DE, DE). The player moves the next
//! ship with a cursor and rotates it; every position is checked with core's
//! [`FleetBuilder`], both for the live preview and when placing.

use battleship_core::{
    BOARD_SIZE, Coord, CoordError, Fleet, FleetBuilder, FleetError, Orientation, PlacementError,
    Ship, ShipKind,
};

#[derive(Debug, Clone, Default)]
pub struct Placement {
    builder: FleetBuilder,
    vertical: bool,
    /// Start square of the next ship (row, column).
    cursor: (usize, usize),
    /// The fleet was confirmed and sent to the session.
    sent: bool,
}

/// Where the next ship would go, and whether it may.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub kind: ShipKind,
    /// The squares it would cover that are on the board.
    pub cells: Vec<Coord>,
    pub result: Result<Ship, PlacementError>,
}

impl Placement {
    pub fn orientation(&self) -> Orientation {
        if self.vertical {
            Orientation::Vertical
        } else {
            Orientation::Horizontal
        }
    }

    pub fn cursor(&self) -> Coord {
        Coord::new(self.cursor.0, self.cursor.1).expect("the cursor stays on the board")
    }

    pub fn move_cursor(&mut self, rows: isize, cols: isize) {
        let step = |at: usize, by: isize| at.saturating_add_signed(by).min(BOARD_SIZE - 1);
        self.cursor = (step(self.cursor.0, rows), step(self.cursor.1, cols));
    }

    pub fn rotate(&mut self) {
        self.vertical = !self.vertical;
    }

    pub fn placed(&self) -> &[Ship] {
        self.builder.ships()
    }

    pub fn next_kind(&self) -> Option<ShipKind> {
        self.builder.next_kind()
    }

    pub fn is_complete(&self) -> bool {
        self.builder.is_complete()
    }

    pub fn is_sent(&self) -> bool {
        self.sent
    }

    /// The next ship at the cursor, with the current orientation.
    pub fn preview(&self) -> Option<Preview> {
        let kind = self.next_kind()?;
        let start = self.cursor();
        let cells = (0..kind.size())
            .filter_map(|i| match self.orientation() {
                Orientation::Horizontal => Coord::new(start.row(), start.col() + i),
                Orientation::Vertical => Coord::new(start.row() + i, start.col()),
            })
            .collect();
        Some(Preview {
            kind,
            cells,
            result: self.check(start, self.orientation(), kind),
        })
    }

    fn check(
        &self,
        start: Coord,
        orientation: Orientation,
        kind: ShipKind,
    ) -> Result<Ship, PlacementError> {
        let ship = Ship::new(kind, start, orientation)?;
        self.builder.check(&ship)?;
        Ok(ship)
    }

    /// Places the next ship at `start`. The cursor and orientation follow,
    /// so a typed position also moves the preview.
    pub fn place(
        &mut self,
        start: Coord,
        orientation: Orientation,
    ) -> Option<Result<Ship, PlacementError>> {
        let kind = self.next_kind()?;
        self.cursor = (start.row(), start.col());
        self.vertical = orientation == Orientation::Vertical;
        let result = self.check(start, orientation, kind);
        if let Ok(ship) = result {
            self.builder.add(ship).expect("just checked");
        }
        Some(result)
    }

    /// Takes back the last ship; the cursor returns to where it was.
    pub fn undo(&mut self) -> Option<Ship> {
        let ship = self.builder.undo()?;
        self.cursor = (ship.start().row(), ship.start().col());
        self.vertical = ship.orientation() == Orientation::Vertical;
        Some(ship)
    }

    /// The finished fleet, once all six ships are placed; afterwards the
    /// placement is over.
    pub fn confirm(&mut self) -> Result<Fleet, FleetError> {
        let fleet = self.builder.clone().build()?;
        self.sent = true;
        Ok(fleet)
    }
}

/// A typed position: `B2 H`, `b2v`, `B2` (orientation left as it is).
pub fn parse_position(text: &str) -> Result<(Coord, Option<Orientation>), CoordError> {
    let typed: String = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase();
    let orientation = match typed.chars().last() {
        Some('H') => Some(Orientation::Horizontal),
        Some('V') => Some(Orientation::Vertical),
        _ => None,
    };
    if let Some(orientation) = orientation
        && let Ok(coord) = typed[..typed.len() - 1].parse::<Coord>()
    {
        return Ok((coord, Some(orientation)));
    }
    typed.parse().map(|coord| (coord, None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Orientation::{Horizontal as H, Vertical as V};
    use battleship_core::fleet::FLEET_COMPOSITION;

    fn c(s: &str) -> Coord {
        s.parse().unwrap()
    }

    #[test]
    fn ships_come_in_the_fixed_order() {
        let mut p = Placement::default();
        let spots = [
            ("A1", H),
            ("B1", H),
            ("C1", H),
            ("D1", H),
            ("E1", H),
            ("F1", H),
        ];
        let mut order = Vec::new();
        for (sq, o) in spots {
            order.push(p.next_kind().unwrap());
            p.place(c(sq), o).unwrap().unwrap();
        }
        assert_eq!(order, FLEET_COMPOSITION);
        assert!(p.is_complete());
        assert_eq!(p.next_kind(), None);
        assert_eq!(p.preview(), None);
        let fleet = p.confirm().unwrap();
        assert_eq!(fleet.ships().len(), FLEET_COMPOSITION.len());
        assert!(p.is_sent());
    }

    #[test]
    fn preview_follows_the_cursor_and_rotation() {
        let mut p = Placement::default();
        p.move_cursor(1, 2); // B3
        let preview = p.preview().unwrap();
        assert_eq!(preview.kind, ShipKind::PA);
        assert_eq!(preview.cells, ["B3", "B4", "B5", "B6", "B7"].map(c));
        assert!(preview.result.is_ok());
        p.rotate();
        assert_eq!(
            p.preview().unwrap().cells,
            ["B3", "C3", "D3", "E3", "F3"].map(c)
        );
    }

    #[test]
    fn preview_is_invalid_off_the_board_and_on_overlap() {
        let mut p = Placement::default();
        p.move_cursor(0, 7); // A8: a PA would run to A12
        let preview = p.preview().unwrap();
        assert_eq!(
            preview.cells,
            ["A8", "A9", "A10"].map(c),
            "only squares on the board"
        );
        assert!(matches!(
            preview.result,
            Err(PlacementError::OutOfBounds { .. })
        ));

        p.place(c("A1"), H).unwrap().unwrap(); // PA A1-A5
        p.move_cursor(0, -7); // back to A1 for the EN
        assert!(matches!(
            p.preview().unwrap().result,
            Err(PlacementError::Overlap { .. })
        ));
    }

    #[test]
    fn invalid_place_changes_nothing_but_the_cursor() {
        let mut p = Placement::default();
        p.place(c("A1"), H).unwrap().unwrap();
        let err = p.place(c("A3"), V).unwrap().unwrap_err();
        assert!(matches!(err, PlacementError::Overlap { at, .. } if at == c("A3")));
        assert_eq!(p.placed().len(), 1);
        assert_eq!(p.next_kind(), Some(ShipKind::EN));
        assert_eq!((p.cursor(), p.orientation()), (c("A3"), V));
    }

    #[test]
    fn undo_takes_back_the_last_ship() {
        let mut p = Placement::default();
        assert_eq!(p.undo(), None);
        p.place(c("A1"), H).unwrap().unwrap();
        p.place(c("C5"), V).unwrap().unwrap();
        p.move_cursor(5, 5);
        let ship = p.undo().unwrap();
        assert_eq!(ship.kind(), ShipKind::EN);
        assert_eq!((p.cursor(), p.orientation()), (c("C5"), V));
        assert_eq!(p.next_kind(), Some(ShipKind::EN));
    }

    #[test]
    fn confirm_needs_a_complete_fleet() {
        let mut p = Placement::default();
        p.place(c("A1"), H).unwrap().unwrap();
        assert!(matches!(p.confirm(), Err(FleetError::Missing(_))));
        assert!(!p.is_sent());
    }

    #[test]
    fn typed_positions() {
        assert_eq!(parse_position("B2 H"), Ok((c("B2"), Some(H))));
        assert_eq!(parse_position("b2v"), Ok((c("B2"), Some(V))));
        assert_eq!(parse_position(" j10 V "), Ok((c("J10"), Some(V))));
        assert_eq!(parse_position("B2"), Ok((c("B2"), None)));
        assert_eq!(
            parse_position("H1"),
            Ok((c("H1"), None)),
            "row H, no orientation"
        );
        assert_eq!(parse_position("H1 H"), Ok((c("H1"), Some(H))));
        assert!(parse_position("K2 H").is_err());
        assert!(parse_position("B2 X").is_err());
        assert!(parse_position("H").is_err());
        assert!(parse_position("").is_err());
    }
}
