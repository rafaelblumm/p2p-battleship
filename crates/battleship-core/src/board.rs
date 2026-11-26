//! The two boards each player keeps.
//!
//! * [`OwnBoard`]: my fleet and the opponent's shots at it. It decides the
//!   answer to each incoming `TIRO`.
//! * [`TargetBoard`]: my shots at the opponent and the `RESULTADO` each one
//!   got. Everything I know about the opponent's fleet during the game.
//!
//! Both refuse a second shot at the same square ([`ShotError`]), so a shot is
//! never counted twice. Answering a *retransmitted* seq again is the state
//! machine's job (it caches its answers); the board only sees new shots.
//!
//! [`OwnBoard::view`] and [`TargetBoard::view`] give owned, read-only
//! snapshots for the UI, one [`OwnCell`] / [`TargetCell`] per square.

use std::fmt;

use crate::coord::{BOARD_SIZE, Coord};
use crate::fleet::{Fleet, Ship, ShipKind};
use crate::protocol::ShotResult;

/// A shot recorded on a board, in the order shots happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shot {
    pub seq: u32,
    pub coord: Coord,
    pub result: ShotResult,
}

/// A second shot at a square that was already shot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShotError {
    /// The square shot again.
    pub coord: Coord,
    /// The shot that hit it first.
    pub first: Shot,
}

impl fmt::Display for ShotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} was already shot (seq {}, {})",
            self.coord, self.first.seq, self.first.result
        )
    }
}

impl std::error::Error for ShotError {}

/// My fleet and the shots the opponent has fired at it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnBoard {
    fleet: Fleet,
    received: Vec<Shot>,
}

impl OwnBoard {
    pub fn new(fleet: Fleet) -> Self {
        Self {
            fleet,
            received: Vec::new(),
        }
    }

    /// Applies an incoming shot and returns the answer to send:
    /// `AGUA`, `ACERTOU`, `AFUNDOU <navio>`, or `AFUNDOU <navio> FIM` when it
    /// sinks the last ship. A square already shot is refused and nothing
    /// changes (the caller answers `ERRO repetida`).
    pub fn receive_shot(&mut self, seq: u32, coord: Coord) -> Result<ShotResult, ShotError> {
        if let Some(first) = self.shot_at(coord) {
            return Err(ShotError { coord, first });
        }
        // Record the shot first so the sunk checks below include it.
        self.received.push(Shot {
            seq,
            coord,
            result: ShotResult::Agua,
        });
        let result = match self.fleet.ship_at(coord) {
            None => ShotResult::Agua,
            Some(ship) if !self.is_sunk(ship) => ShotResult::Acertou,
            Some(ship) => ShotResult::Afundou {
                ship: ship.kind(),
                fim: self.all_sunk(),
            },
        };
        self.received.last_mut().expect("just pushed").result = result;
        Ok(result)
    }

    pub fn fleet(&self) -> &Fleet {
        &self.fleet
    }

    /// Shots received so far, oldest first.
    pub fn shots(&self) -> &[Shot] {
        &self.received
    }

    /// The shot that hit `coord`, if any.
    pub fn shot_at(&self, coord: Coord) -> Option<Shot> {
        self.received.iter().find(|s| s.coord == coord).copied()
    }

    pub fn is_sunk(&self, ship: &Ship) -> bool {
        ship.cells().all(|c| self.shot_at(c).is_some())
    }

    /// True once every ship is sunk: the opponent has won.
    pub fn all_sunk(&self) -> bool {
        self.fleet.ships().iter().all(|s| self.is_sunk(s))
    }

    pub fn view(&self) -> OwnBoardView {
        let mut cells = [[OwnCell::Water; BOARD_SIZE]; BOARD_SIZE];
        for shot in &self.received {
            cells[shot.coord.row()][shot.coord.col()] = OwnCell::Miss;
        }
        let mut ships = Vec::new();
        for ship in self.fleet.ships() {
            let sunk = self.is_sunk(ship);
            for c in ship.cells() {
                let hit = self.shot_at(c).is_some();
                cells[c.row()][c.col()] = match (sunk, hit) {
                    (true, _) => OwnCell::Sunk(ship.kind()),
                    (false, true) => OwnCell::Hit(ship.kind()),
                    (false, false) => OwnCell::Ship(ship.kind()),
                };
            }
            ships.push((*ship, sunk));
        }
        OwnBoardView { cells, ships }
    }
}

/// What the UI shows on one square of my own board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnCell {
    /// Open water, not shot.
    Water,
    /// Open water the opponent shot (they got `AGUA`).
    Miss,
    /// Part of a ship, not hit.
    Ship(ShipKind),
    /// Part of a ship that was hit but is still afloat.
    Hit(ShipKind),
    /// Part of a sunk ship.
    Sunk(ShipKind),
}

/// Read-only snapshot of my own board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnBoardView {
    cells: [[OwnCell; BOARD_SIZE]; BOARD_SIZE],
    ships: Vec<(Ship, bool)>,
}

impl OwnBoardView {
    pub fn cell(&self, coord: Coord) -> OwnCell {
        self.cells[coord.row()][coord.col()]
    }

    /// The grid row by row: `rows()[0]` is row A, `rows()[0][0]` is A1.
    pub fn rows(&self) -> &[[OwnCell; BOARD_SIZE]; BOARD_SIZE] {
        &self.cells
    }

    /// Every ship with whether it is sunk.
    pub fn ships(&self) -> &[(Ship, bool)] {
        &self.ships
    }

    pub fn ships_afloat(&self) -> usize {
        self.ships.iter().filter(|(_, sunk)| !sunk).count()
    }
}

/// My shots at the opponent and the answers they gave.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TargetBoard {
    fired: Vec<Shot>,
}

impl TargetBoard {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the `RESULTADO` for one of my shots. A square that already has
    /// a result is refused and nothing changes.
    pub fn record(&mut self, seq: u32, coord: Coord, result: ShotResult) -> Result<(), ShotError> {
        if let Some(first) = self.shot_at(coord) {
            return Err(ShotError { coord, first });
        }
        self.fired.push(Shot { seq, coord, result });
        Ok(())
    }

    /// True if `coord` was already shot, so the UI can refuse it locally.
    pub fn is_shot(&self, coord: Coord) -> bool {
        self.shot_at(coord).is_some()
    }

    pub fn shot_at(&self, coord: Coord) -> Option<Shot> {
        self.fired.iter().find(|s| s.coord == coord).copied()
    }

    /// Every answered shot, oldest first (for the end-of-game check).
    pub fn shots(&self) -> &[Shot] {
        &self.fired
    }

    /// Ships the opponent reported sunk, in order.
    pub fn sunk(&self) -> Vec<ShipKind> {
        self.fired
            .iter()
            .filter_map(|s| match s.result {
                ShotResult::Afundou { ship, .. } => Some(ship),
                _ => None,
            })
            .collect()
    }

    /// True once the opponent answered `FIM`: I have won.
    pub fn fim(&self) -> bool {
        self.fired.iter().any(|s| s.result.is_fim())
    }

    pub fn view(&self) -> TargetBoardView {
        let mut cells = [[TargetCell::Unknown; BOARD_SIZE]; BOARD_SIZE];
        for shot in &self.fired {
            cells[shot.coord.row()][shot.coord.col()] = match shot.result {
                ShotResult::Agua => TargetCell::Miss,
                ShotResult::Acertou => TargetCell::Hit,
                ShotResult::Afundou { ship, .. } => TargetCell::Sunk(ship),
            };
        }
        TargetBoardView {
            cells,
            sunk: self.sunk(),
        }
    }
}

/// What the UI shows on one square of the target board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetCell {
    /// Not shot yet.
    Unknown,
    /// Answered `AGUA`.
    Miss,
    /// Answered `ACERTOU`.
    Hit,
    /// The shot that got `AFUNDOU <navio>`. The ship's other squares stay
    /// [`TargetCell::Hit`]: the answer does not say where the rest of it is.
    Sunk(ShipKind),
}

/// Read-only snapshot of the target board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetBoardView {
    cells: [[TargetCell; BOARD_SIZE]; BOARD_SIZE],
    sunk: Vec<ShipKind>,
}

impl TargetBoardView {
    pub fn cell(&self, coord: Coord) -> TargetCell {
        self.cells[coord.row()][coord.col()]
    }

    /// The grid row by row: `rows()[0]` is row A, `rows()[0][0]` is A1.
    pub fn rows(&self) -> &[[TargetCell; BOARD_SIZE]; BOARD_SIZE] {
        &self.cells
    }

    /// Ships reported sunk so far, in order.
    pub fn sunk(&self) -> &[ShipKind] {
        &self.sunk
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet::Orientation::{Horizontal as H, Vertical as V};
    use ShipKind::*;

    fn c(s: &str) -> Coord {
        s.parse().unwrap()
    }

    fn ship(kind: ShipKind, start: &str, o: crate::fleet::Orientation) -> Ship {
        Ship::new(kind, c(start), o).unwrap()
    }

    /// PA A1-A5, EN B1-B4, CR J8-J10, CR D10-F10, DE I1-J1, DE E5-F5.
    fn board() -> OwnBoard {
        OwnBoard::new(
            Fleet::new([
                ship(PA, "A1", H),
                ship(EN, "B1", H),
                ship(CR, "J8", H),
                ship(CR, "D10", V),
                ship(DE, "I1", V),
                ship(DE, "E5", V),
            ])
            .unwrap(),
        )
    }

    fn all_ship_cells(b: &OwnBoard) -> Vec<Coord> {
        b.fleet().ships().iter().flat_map(|s| s.cells()).collect()
    }

    #[test]
    fn miss_is_agua() {
        let mut b = board();
        assert_eq!(b.receive_shot(1, c("C1")), Ok(ShotResult::Agua));
        assert_eq!(b.view().cell(c("C1")), OwnCell::Miss);
    }

    #[test]
    fn hit_then_sink() {
        let mut b = board();
        assert_eq!(b.receive_shot(1, c("E5")), Ok(ShotResult::Acertou));
        assert_eq!(b.view().cell(c("E5")), OwnCell::Hit(DE));
        assert_eq!(b.view().cell(c("F5")), OwnCell::Ship(DE));

        let sunk = ShotResult::Afundou {
            ship: DE,
            fim: false,
        };
        assert_eq!(b.receive_shot(2, c("F5")), Ok(sunk));
        assert_eq!(b.shot_at(c("F5")).unwrap().result, sunk);
        let view = b.view();
        assert_eq!(view.cell(c("E5")), OwnCell::Sunk(DE));
        assert_eq!(view.cell(c("F5")), OwnCell::Sunk(DE));
        assert_eq!(view.ships_afloat(), 5);
    }

    #[test]
    fn sinking_a_ship_does_not_depend_on_shot_order() {
        let mut b = board();
        assert_eq!(b.receive_shot(1, c("A5")), Ok(ShotResult::Acertou));
        assert_eq!(b.receive_shot(2, c("A1")), Ok(ShotResult::Acertou));
        assert_eq!(b.receive_shot(3, c("A3")), Ok(ShotResult::Acertou));
        assert_eq!(b.receive_shot(4, c("A2")), Ok(ShotResult::Acertou));
        assert_eq!(
            b.receive_shot(5, c("A4")),
            Ok(ShotResult::Afundou {
                ship: PA,
                fim: false
            })
        );
    }

    #[test]
    fn touching_ships_are_separate() {
        // PA (row A) and EN (row B) touch; hitting EN never sinks PA.
        let mut b = board();
        for (i, sq) in ["B1", "B2", "B3"].into_iter().enumerate() {
            assert_eq!(b.receive_shot(i as u32 + 1, c(sq)), Ok(ShotResult::Acertou));
        }
        assert_eq!(
            b.receive_shot(4, c("B4")),
            Ok(ShotResult::Afundou {
                ship: EN,
                fim: false
            })
        );
        assert_eq!(b.view().cell(c("A1")), OwnCell::Ship(PA));
    }

    #[test]
    fn last_ship_sunk_is_fim() {
        let mut b = board();
        let cells = all_ship_cells(&b);
        let (last, rest) = cells.split_last().unwrap();
        for (i, &sq) in rest.iter().enumerate() {
            let result = b.receive_shot(i as u32 + 1, sq).unwrap();
            assert!(!result.is_fim(), "{sq} gave {result}");
            assert!(!b.all_sunk());
        }
        let result = b.receive_shot(100, *last).unwrap();
        assert_eq!(
            result,
            ShotResult::Afundou {
                ship: DE,
                fim: true
            }
        );
        assert!(b.all_sunk());
        assert_eq!(b.view().ships_afloat(), 0);
    }

    #[test]
    fn repeated_square_is_refused_and_not_counted() {
        let mut b = board();
        b.receive_shot(1, c("E5")).unwrap();
        b.receive_shot(2, c("C1")).unwrap();
        let first = Shot {
            seq: 1,
            coord: c("E5"),
            result: ShotResult::Acertou,
        };
        assert_eq!(
            b.receive_shot(3, c("E5")),
            Err(ShotError {
                coord: c("E5"),
                first
            })
        );
        assert_eq!(b.shots().len(), 2);
        // The DE is still afloat: the repeat did not count as a second hit.
        assert_eq!(b.view().cell(c("F5")), OwnCell::Ship(DE));
        assert_eq!(
            b.receive_shot(4, c("C1")).unwrap_err().to_string(),
            "C1 was already shot (seq 2, AGUA)"
        );
    }

    #[test]
    fn own_view_shows_ships_and_water() {
        let view = board().view();
        assert_eq!(view.cell(c("A1")), OwnCell::Ship(PA));
        assert_eq!(view.cell(c("J10")), OwnCell::Ship(CR));
        assert_eq!(view.cell(c("C1")), OwnCell::Water);
        assert_eq!(view.rows()[0][0], OwnCell::Ship(PA));
        let ship_cells = view
            .rows()
            .iter()
            .flatten()
            .filter(|c| matches!(c, OwnCell::Ship(_)))
            .count();
        assert_eq!(ship_cells, 5 + 4 + 3 + 3 + 2 + 2);
        assert_eq!(view.ships_afloat(), 6);
    }

    #[test]
    fn view_is_a_snapshot() {
        let mut b = board();
        let before = b.view();
        b.receive_shot(1, c("A1")).unwrap();
        assert_eq!(before.cell(c("A1")), OwnCell::Ship(PA));
        assert_eq!(b.view().cell(c("A1")), OwnCell::Hit(PA));
    }

    #[test]
    fn target_records_results() {
        let mut t = TargetBoard::new();
        t.record(1, c("B7"), ShotResult::Agua).unwrap();
        t.record(2, c("C3"), ShotResult::Acertou).unwrap();
        t.record(
            3,
            c("C4"),
            ShotResult::Afundou {
                ship: DE,
                fim: false,
            },
        )
        .unwrap();
        assert!(t.is_shot(c("B7")));
        assert!(!t.is_shot(c("A1")));
        assert_eq!(t.sunk(), [DE]);
        assert!(!t.fim());
        assert_eq!(
            t.shots().iter().map(|s| s.seq).collect::<Vec<_>>(),
            [1, 2, 3]
        );

        let view = t.view();
        assert_eq!(view.cell(c("B7")), TargetCell::Miss);
        assert_eq!(view.cell(c("C3")), TargetCell::Hit);
        assert_eq!(view.cell(c("C4")), TargetCell::Sunk(DE));
        assert_eq!(view.cell(c("A1")), TargetCell::Unknown);
        assert_eq!(view.sunk(), [DE]);
    }

    #[test]
    fn target_detects_fim() {
        let mut t = TargetBoard::new();
        t.record(
            1,
            c("A1"),
            ShotResult::Afundou {
                ship: PA,
                fim: true,
            },
        )
        .unwrap();
        assert!(t.fim());
    }

    #[test]
    fn target_refuses_a_second_result_for_a_square() {
        let mut t = TargetBoard::new();
        t.record(1, c("B7"), ShotResult::Agua).unwrap();
        let err = t.record(2, c("B7"), ShotResult::Acertou).unwrap_err();
        assert_eq!(err.first.seq, 1);
        assert_eq!(t.view().cell(c("B7")), TargetCell::Miss);
        assert_eq!(t.shots().len(), 1);
    }

    #[test]
    fn full_game_on_both_boards_agrees() {
        // Fire at every square of my own board as if I were the opponent and
        // record the answers on a target board: the two must agree.
        let mut own = board();
        let mut target = TargetBoard::new();
        for (i, coord) in Coord::all().enumerate() {
            let seq = i as u32 + 1;
            let result = own.receive_shot(seq, coord).unwrap();
            target.record(seq, coord, result).unwrap();
            if result.is_fim() {
                break;
            }
        }
        assert!(own.all_sunk());
        assert!(target.fim());
        let mut sunk = target.sunk();
        sunk.sort();
        assert_eq!(sunk, [PA, EN, CR, CR, DE, DE]);
        for coord in Coord::all() {
            match (own.view().cell(coord), target.view().cell(coord)) {
                (OwnCell::Miss, TargetCell::Miss) | (OwnCell::Water, TargetCell::Unknown) => {}
                (OwnCell::Sunk(_), TargetCell::Hit | TargetCell::Sunk(_)) => {}
                other => panic!("{coord}: {other:?}"),
            }
        }
    }
}
