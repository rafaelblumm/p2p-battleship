//! Ships, fleets and placement rules.
//!
//! Rules (from the assignment): every ship is horizontal or vertical, lies
//! fully inside the 10×10 grid and does not overlap another ship (touching is
//! allowed). A fleet is exactly 1 PA, 1 EN, 2 CR and 2 DE.
//!
//! * A [`Ship`] is always inside the grid: [`Ship::new`] refuses anything else.
//! * A [`FleetBuilder`] places ships one at a time and rejects a bad one
//!   right away, so the placement screen can show it as invalid.
//! * A [`Fleet`] is a complete, valid fleet.
//!
//! Text form, used in `FROTA`: `CODE:COORD:H|V`, e.g. `PA:B2:H`. `H` runs
//! towards higher columns from the start square, `V` towards later rows.

use std::fmt;
use std::str::FromStr;

use crate::coord::{BOARD_SIZE, Coord, CoordError};

/// The four kinds of ship.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ShipKind {
    /// Porta-aviões, 5 squares.
    PA,
    /// Encouraçado, 4 squares.
    EN,
    /// Cruzador, 3 squares.
    CR,
    /// Destróier, 2 squares.
    DE,
}

impl ShipKind {
    pub const ALL: [ShipKind; 4] = [ShipKind::PA, ShipKind::EN, ShipKind::CR, ShipKind::DE];

    /// Number of squares the ship covers.
    pub fn size(self) -> usize {
        match self {
            ShipKind::PA => 5,
            ShipKind::EN => 4,
            ShipKind::CR => 3,
            ShipKind::DE => 2,
        }
    }

    /// How many ships of this kind a fleet has.
    pub fn count_in_fleet(self) -> usize {
        match self {
            ShipKind::PA | ShipKind::EN => 1,
            ShipKind::CR | ShipKind::DE => 2,
        }
    }

    /// The protocol code: `PA`, `EN`, `CR` or `DE`.
    pub fn code(self) -> &'static str {
        match self {
            ShipKind::PA => "PA",
            ShipKind::EN => "EN",
            ShipKind::CR => "CR",
            ShipKind::DE => "DE",
        }
    }

    /// Name for the UI.
    pub fn name(self) -> &'static str {
        match self {
            ShipKind::PA => "porta-aviões",
            ShipKind::EN => "encouraçado",
            ShipKind::CR => "cruzador",
            ShipKind::DE => "destróier",
        }
    }
}

impl fmt::Display for ShipKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl FromStr for ShipKind {
    type Err = ShipParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ShipKind::ALL
            .into_iter()
            .find(|k| k.code() == s)
            .ok_or_else(|| ShipParseError::BadKind(s.to_owned()))
    }
}

/// The whole fleet, in the order the placement screen asks for it.
pub const FLEET_COMPOSITION: [ShipKind; 6] = [
    ShipKind::PA,
    ShipKind::EN,
    ShipKind::CR,
    ShipKind::CR,
    ShipKind::DE,
    ShipKind::DE,
];

/// Direction a ship extends from its start square.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Orientation {
    /// `H`: towards higher column numbers (B2, B3, B4…).
    Horizontal,
    /// `V`: towards later rows (B2, C2, D2…).
    Vertical,
}

impl Orientation {
    pub fn code(self) -> &'static str {
        match self {
            Orientation::Horizontal => "H",
            Orientation::Vertical => "V",
        }
    }

    /// The other orientation (the placement screen's rotate key).
    pub fn rotated(self) -> Self {
        match self {
            Orientation::Horizontal => Orientation::Vertical,
            Orientation::Vertical => Orientation::Horizontal,
        }
    }
}

impl fmt::Display for Orientation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl FromStr for Orientation {
    type Err = ShipParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "H" => Ok(Orientation::Horizontal),
            "V" => Ok(Orientation::Vertical),
            _ => Err(ShipParseError::BadOrientation(s.to_owned())),
        }
    }
}

/// A ship placed on the board. Always fully inside the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ship {
    kind: ShipKind,
    start: Coord,
    orientation: Orientation,
}

impl Ship {
    /// Fails with [`PlacementError::OutOfBounds`] if the ship would leave the grid.
    pub fn new(
        kind: ShipKind,
        start: Coord,
        orientation: Orientation,
    ) -> Result<Self, PlacementError> {
        let end = match orientation {
            Orientation::Horizontal => start.col(),
            Orientation::Vertical => start.row(),
        } + kind.size()
            - 1;
        if end >= BOARD_SIZE {
            return Err(PlacementError::OutOfBounds {
                kind,
                start,
                orientation,
            });
        }
        Ok(Self {
            kind,
            start,
            orientation,
        })
    }

    pub fn kind(&self) -> ShipKind {
        self.kind
    }

    pub fn start(&self) -> Coord {
        self.start
    }

    pub fn orientation(&self) -> Orientation {
        self.orientation
    }

    /// The squares the ship covers, from the start square outwards.
    pub fn cells(&self) -> impl Iterator<Item = Coord> + use<> {
        let (row, col, orientation) = (self.start.row(), self.start.col(), self.orientation);
        (0..self.kind.size()).map(move |i| {
            let cell = match orientation {
                Orientation::Horizontal => Coord::new(row, col + i),
                Orientation::Vertical => Coord::new(row + i, col),
            };
            cell.expect("Ship::new checked that the ship fits")
        })
    }

    pub fn covers(&self, coord: Coord) -> bool {
        self.cells().any(|c| c == coord)
    }

    /// The first square both ships cover, if any.
    pub fn overlap(&self, other: &Ship) -> Option<Coord> {
        self.cells().find(|&c| other.covers(c))
    }
}

/// `PA:B2:H`
impl fmt::Display for Ship {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.kind, self.start, self.orientation)
    }
}

impl FromStr for Ship {
    type Err = ShipParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut parts = s.split(':');
        let (Some(kind), Some(start), Some(orientation), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(ShipParseError::Format(s.to_owned()));
        };
        let kind = kind.parse()?;
        let start = start.parse().map_err(ShipParseError::BadCoord)?;
        let orientation = orientation.parse()?;
        Ship::new(kind, start, orientation).map_err(ShipParseError::Placement)
    }
}

/// Why `CODE:COORD:H|V` text is not a ship.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShipParseError {
    /// Not three `:`-separated fields.
    Format(String),
    BadKind(String),
    BadCoord(CoordError),
    BadOrientation(String),
    /// Well-formed but does not fit on the board.
    Placement(PlacementError),
}

impl fmt::Display for ShipParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShipParseError::Format(s) => write!(f, "{s:?} is not CODE:COORD:H|V"),
            ShipParseError::BadKind(s) => write!(f, "unknown ship code {s:?}"),
            ShipParseError::BadCoord(e) => write!(f, "bad start square: {e}"),
            ShipParseError::BadOrientation(s) => write!(f, "orientation {s:?} is not H or V"),
            ShipParseError::Placement(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ShipParseError {}

/// Why a ship cannot be placed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlacementError {
    /// The ship would leave the grid.
    OutOfBounds {
        kind: ShipKind,
        start: Coord,
        orientation: Orientation,
    },
    /// The ship would cover `at`, which `existing` already covers.
    Overlap {
        ship: Ship,
        existing: Ship,
        at: Coord,
    },
    /// The fleet already has every ship of this kind.
    TooMany(ShipKind),
}

impl fmt::Display for PlacementError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlacementError::OutOfBounds {
                kind,
                start,
                orientation,
            } => write!(f, "{kind}:{start}:{orientation} does not fit on the board"),
            PlacementError::Overlap { ship, existing, at } => {
                write!(f, "{ship} overlaps {existing} at {at}")
            }
            PlacementError::TooMany(kind) => {
                write!(f, "the fleet already has {} {kind}", kind.count_in_fleet())
            }
        }
    }
}

impl std::error::Error for PlacementError {}

/// Builds a fleet one ship at a time. Everything it holds is valid so far:
/// in the grid, no overlaps, no kind over its count.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FleetBuilder {
    ships: Vec<Ship>,
}

impl FleetBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Checks `ship` against the ships placed so far without adding it
    /// (e.g. to colour the placement preview).
    pub fn check(&self, ship: &Ship) -> Result<(), PlacementError> {
        if self.placed(ship.kind()) >= ship.kind().count_in_fleet() {
            return Err(PlacementError::TooMany(ship.kind()));
        }
        for existing in &self.ships {
            if let Some(at) = ship.overlap(existing) {
                return Err(PlacementError::Overlap {
                    ship: *ship,
                    existing: *existing,
                    at,
                });
            }
        }
        Ok(())
    }

    /// Adds `ship` if [`check`](Self::check) accepts it; otherwise nothing changes.
    pub fn add(&mut self, ship: Ship) -> Result<(), PlacementError> {
        self.check(&ship)?;
        self.ships.push(ship);
        Ok(())
    }

    /// Takes back the most recently placed ship (undo).
    pub fn undo(&mut self) -> Option<Ship> {
        self.ships.pop()
    }

    pub fn ships(&self) -> &[Ship] {
        &self.ships
    }

    /// The ship covering `coord`, if any.
    pub fn ship_at(&self, coord: Coord) -> Option<&Ship> {
        self.ships.iter().find(|s| s.covers(coord))
    }

    /// Ships still to place, in [`FLEET_COMPOSITION`] order.
    pub fn remaining(&self) -> Vec<ShipKind> {
        let mut left = FLEET_COMPOSITION.to_vec();
        for ship in &self.ships {
            let i = left
                .iter()
                .position(|&k| k == ship.kind())
                .expect("check limits counts");
            left.remove(i);
        }
        left
    }

    /// The next kind the placement screen should ask for.
    pub fn next_kind(&self) -> Option<ShipKind> {
        self.remaining().first().copied()
    }

    pub fn is_complete(&self) -> bool {
        self.ships.len() == FLEET_COMPOSITION.len()
    }

    /// The finished fleet, or the kinds still missing.
    pub fn build(self) -> Result<Fleet, FleetError> {
        if self.is_complete() {
            Ok(Fleet { ships: self.ships })
        } else {
            Err(FleetError::Missing(self.remaining()))
        }
    }

    fn placed(&self, kind: ShipKind) -> usize {
        self.ships.iter().filter(|s| s.kind() == kind).count()
    }
}

/// A complete, valid fleet: exactly 1 PA, 1 EN, 2 CR, 2 DE, no overlaps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fleet {
    ships: Vec<Ship>,
}

impl Fleet {
    /// Validates a whole fleet at once (e.g. the opponent's `FROTA`).
    pub fn new(ships: impl IntoIterator<Item = Ship>) -> Result<Self, FleetError> {
        let mut builder = FleetBuilder::new();
        for ship in ships {
            builder.add(ship).map_err(FleetError::Placement)?;
        }
        builder.build()
    }

    /// The ships, in the order they were placed.
    pub fn ships(&self) -> &[Ship] {
        &self.ships
    }

    /// The ship covering `coord`, if any.
    pub fn ship_at(&self, coord: Coord) -> Option<&Ship> {
        self.ships.iter().find(|s| s.covers(coord))
    }
}

/// Why a list of ships is not a valid fleet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FleetError {
    Placement(PlacementError),
    /// Every ship was valid, but these kinds are missing.
    Missing(Vec<ShipKind>),
}

impl fmt::Display for FleetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FleetError::Placement(e) => e.fmt(f),
            FleetError::Missing(kinds) => {
                let kinds: Vec<_> = kinds.iter().map(|k| k.code()).collect();
                write!(f, "fleet incomplete, missing {}", kinds.join(" "))
            }
        }
    }
}

impl std::error::Error for FleetError {}

#[cfg(test)]
mod tests {
    use super::*;
    use Orientation::{Horizontal as H, Vertical as V};
    use ShipKind::*;

    fn c(s: &str) -> Coord {
        s.parse().unwrap()
    }

    fn ship(kind: ShipKind, start: &str, o: Orientation) -> Ship {
        Ship::new(kind, c(start), o).unwrap()
    }

    fn cells(ship: &Ship) -> Vec<String> {
        ship.cells().map(|c| c.to_string()).collect()
    }

    /// A valid fleet in which several ships touch each other.
    fn valid_ships() -> Vec<Ship> {
        vec![
            ship(PA, "A1", H),  // A1-A5
            ship(EN, "B1", H),  // B1-B4, touches PA
            ship(CR, "J8", H),  // J8-J10, bottom-right corner
            ship(CR, "D10", V), // D10-F10, right edge
            ship(DE, "I1", V),  // I1-J1, bottom-left corner
            ship(DE, "E5", V),  // E5-F5
        ]
    }

    #[test]
    fn kinds_have_spec_lengths_and_counts() {
        let lens: Vec<_> = ShipKind::ALL.iter().map(|k| k.size()).collect();
        assert_eq!(lens, [5, 4, 3, 2]);
        let total: usize = ShipKind::ALL.iter().map(|k| k.count_in_fleet()).sum();
        assert_eq!(total, FLEET_COMPOSITION.len());
        for kind in ShipKind::ALL {
            let n = FLEET_COMPOSITION.iter().filter(|&&k| k == kind).count();
            assert_eq!(n, kind.count_in_fleet(), "{kind}");
        }
    }

    #[test]
    fn cells_follow_orientation() {
        assert_eq!(cells(&ship(CR, "B2", H)), ["B2", "B3", "B4"]);
        assert_eq!(cells(&ship(CR, "B2", V)), ["B2", "C2", "D2"]);
    }

    #[test]
    fn ships_may_reach_the_edges() {
        assert_eq!(cells(&ship(PA, "A6", H)), ["A6", "A7", "A8", "A9", "A10"]);
        assert_eq!(
            cells(&ship(PA, "F10", V)),
            ["F10", "G10", "H10", "I10", "J10"]
        );
        assert_eq!(cells(&ship(DE, "J9", H)), ["J9", "J10"]);
    }

    #[test]
    fn ships_may_not_leave_the_grid() {
        for (kind, start, o) in [
            (PA, "A7", H),
            (PA, "G1", V),
            (DE, "A10", H),
            (DE, "J1", V),
            (EN, "H5", V),
        ] {
            assert_eq!(
                Ship::new(kind, c(start), o),
                Err(PlacementError::OutOfBounds {
                    kind,
                    start: c(start),
                    orientation: o
                }),
                "{kind}:{start}:{o}"
            );
        }
    }

    #[test]
    fn valid_fleet_is_accepted() {
        let fleet = Fleet::new(valid_ships()).unwrap();
        assert_eq!(fleet.ships().len(), 6);
        assert_eq!(fleet.ship_at(c("A3")).map(Ship::kind), Some(PA));
        assert_eq!(fleet.ship_at(c("F10")).map(Ship::kind), Some(CR));
        assert_eq!(fleet.ship_at(c("C1")), None);
    }

    #[test]
    fn placement_order_does_not_matter() {
        let mut ships = valid_ships();
        ships.reverse();
        assert!(Fleet::new(ships).is_ok());
    }

    #[test]
    fn overlap_is_rejected_with_the_shared_square() {
        let mut b = FleetBuilder::new();
        b.add(ship(PA, "C1", H)).unwrap(); // C1-C5
        let crossing = ship(EN, "A3", V); // A3-D3
        assert_eq!(
            b.add(crossing),
            Err(PlacementError::Overlap {
                ship: crossing,
                existing: ship(PA, "C1", H),
                at: c("C3")
            })
        );
        assert_eq!(b.ships().len(), 1, "rejected ship is not added");
    }

    #[test]
    fn same_start_square_overlaps() {
        let mut b = FleetBuilder::new();
        b.add(ship(DE, "E5", H)).unwrap();
        assert!(matches!(
            b.add(ship(DE, "E5", V)),
            Err(PlacementError::Overlap { .. })
        ));
    }

    #[test]
    fn too_many_of_a_kind_is_rejected() {
        let mut b = FleetBuilder::new();
        b.add(ship(PA, "A1", H)).unwrap();
        assert_eq!(b.add(ship(PA, "C1", H)), Err(PlacementError::TooMany(PA)));
        b.add(ship(CR, "E1", H)).unwrap();
        b.add(ship(CR, "G1", H)).unwrap();
        assert_eq!(b.add(ship(CR, "I1", H)), Err(PlacementError::TooMany(CR)));
    }

    #[test]
    fn incomplete_fleet_lists_missing_kinds() {
        let mut ships = valid_ships();
        ships.retain(|s| s.kind() != CR);
        ships.pop(); // drop one DE
        assert_eq!(
            Fleet::new(ships),
            Err(FleetError::Missing(vec![CR, CR, DE]))
        );
        assert_eq!(
            Fleet::new([]),
            Err(FleetError::Missing(FLEET_COMPOSITION.to_vec()))
        );
    }

    #[test]
    fn builder_tracks_progress_and_undo() {
        let mut b = FleetBuilder::new();
        assert_eq!(b.next_kind(), Some(PA));
        for (i, s) in valid_ships().into_iter().enumerate() {
            assert!(!b.is_complete());
            assert_eq!(b.next_kind(), Some(FLEET_COMPOSITION[i]));
            assert_eq!(b.check(&s), Ok(()));
            b.add(s).unwrap();
        }
        assert!(b.is_complete());
        assert_eq!(b.next_kind(), None);

        let last = b.undo().unwrap();
        assert_eq!(last.kind(), DE);
        assert_eq!(b.remaining(), [DE]);
        assert!(b.clone().build().is_err());
        b.add(last).unwrap();
        assert_eq!(b.build().unwrap().ships(), valid_ships());
    }

    #[test]
    fn check_does_not_modify_the_builder() {
        let mut b = FleetBuilder::new();
        b.add(ship(PA, "A1", H)).unwrap();
        assert!(b.check(&ship(EN, "A1", V)).is_err());
        assert!(b.check(&ship(EN, "B1", H)).is_ok());
        assert_eq!(b.ships().len(), 1);
        assert!(b.ship_at(c("A5")).is_some());
        assert!(b.ship_at(c("B1")).is_none());
    }

    #[test]
    fn rotation_flips_orientation() {
        assert_eq!(H.rotated(), V);
        assert_eq!(V.rotated(), H);
    }

    #[test]
    fn ship_text_round_trips() {
        for s in valid_ships() {
            assert_eq!(s.to_string().parse::<Ship>(), Ok(s));
        }
        assert_eq!(ship(PA, "B2", H).to_string(), "PA:B2:H");
        assert_eq!(ship(EN, "D1", V).to_string(), "EN:D1:V");
    }

    #[test]
    fn bad_ship_text_is_rejected() {
        let err = |s: &str| s.parse::<Ship>().unwrap_err();
        assert_eq!(err("PA:B2"), ShipParseError::Format("PA:B2".into()));
        assert_eq!(err("PA:B2:H:X"), ShipParseError::Format("PA:B2:H:X".into()));
        assert_eq!(err("SU:B2:H"), ShipParseError::BadKind("SU".into()));
        assert_eq!(err("pa:B2:H"), ShipParseError::BadKind("pa".into()));
        assert!(matches!(err("PA:K2:H"), ShipParseError::BadCoord(_)));
        assert_eq!(err("PA:B2:D"), ShipParseError::BadOrientation("D".into()));
        assert_eq!(err("PA:B2:h"), ShipParseError::BadOrientation("h".into()));
        assert!(matches!(
            err("PA:B7:H"),
            ShipParseError::Placement(PlacementError::OutOfBounds { .. })
        ));
    }

    #[test]
    fn error_messages_are_readable() {
        let mut b = FleetBuilder::new();
        b.add(ship(PA, "C1", H)).unwrap();
        assert_eq!(
            b.add(ship(EN, "A3", V)).unwrap_err().to_string(),
            "EN:A3:V overlaps PA:C1:H at C3"
        );
        assert_eq!(
            Ship::new(DE, c("A10"), H).unwrap_err().to_string(),
            "DE:A10:H does not fit on the board"
        );
        assert_eq!(
            Fleet::new([ship(PA, "A1", H)]).unwrap_err().to_string(),
            "fleet incomplete, missing EN CR CR DE DE"
        );
    }
}
