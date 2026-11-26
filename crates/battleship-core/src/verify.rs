//! End-of-game check of the opponent's honesty.
//!
//! When the game ends the opponent reveals its fleet with `FROTA`. [`verify`]
//! checks that the revealed ships form a valid fleet and replays every shot I
//! fired, in seq order, against them: each `RESULTADO` the opponent gave must
//! be the one that fleet would have produced. Every difference becomes a
//! [`Discrepancy`] with a readable message for the UI; an empty list means
//! the opponent played fair.
//!
//! The replay runs on the revealed list as given, even if it is not a valid
//! fleet, so a broken `FROTA` still has all of its answers checked.

use std::collections::HashSet;
use std::fmt;

use crate::board::Shot;
use crate::coord::Coord;
use crate::fleet::{Fleet, FleetError, Ship};
use crate::protocol::ShotResult;

/// One way the revealed fleet or an answer does not add up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Discrepancy {
    /// The revealed ships are not a valid fleet (off-board ships cannot get
    /// this far: `FROTA` with one does not parse).
    InvalidFleet(FleetError),
    /// The opponent answered `shot` with `shot.result`, but the revealed
    /// fleet gives `expected`. `ship` is the revealed ship at that square.
    WrongResult {
        shot: Shot,
        expected: ShotResult,
        ship: Option<Ship>,
    },
}

impl fmt::Display for Discrepancy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use ShotResult::*;
        let (shot, expected, ship) = match self {
            Discrepancy::InvalidFleet(e) => return write!(f, "revealed fleet is invalid: {e}"),
            Discrepancy::WrongResult {
                shot,
                expected,
                ship,
            } => (shot, *expected, ship),
        };
        let (given, at) = (shot.result, shot.coord);
        write!(f, "shot {}: ", shot.seq)?;
        match (given, expected, ship) {
            (Agua, _, Some(ship)) => write!(f, "AGUA at {at} but {} occupies {at}", ship.kind()),
            (_, Agua, _) => write!(f, "{given} at {at} but no ship occupies {at}"),
            (Afundou { ship: said, .. }, _, Some(ship)) if said != ship.kind() => {
                write!(f, "{given} at {at} but {} occupies {at}", ship.kind())
            }
            (Acertou, Afundou { .. }, _) => {
                write!(
                    f,
                    "ACERTOU at {at} but that shot sank it (expected {expected})"
                )
            }
            (Afundou { ship, .. }, Acertou, _) => {
                write!(
                    f,
                    "{given} at {at} but {ship} still had squares not hit (expected ACERTOU)"
                )
            }
            (Afundou { fim: true, .. }, Afundou { fim: false, .. }, _) => {
                write!(f, "{given} at {at} but other ships were still afloat")
            }
            (Afundou { fim: false, .. }, Afundou { fim: true, .. }, _) => {
                write!(
                    f,
                    "{given} at {at} but that was the last ship (expected {expected})"
                )
            }
            _ => write!(f, "{given} at {at}, expected {expected}"),
        }
    }
}

/// Checks the opponent's revealed fleet against the answers it gave to my
/// shots (`shots`, e.g. from [`TargetBoard::shots`](crate::TargetBoard::shots)).
pub fn verify(revealed: &[Ship], shots: &[Shot]) -> Vec<Discrepancy> {
    let mut found = Vec::new();
    if let Err(e) = Fleet::new(revealed.iter().copied()) {
        found.push(Discrepancy::InvalidFleet(e));
    }

    let mut ordered = shots.to_vec();
    ordered.sort_by_key(|s| s.seq);
    let mut hit: HashSet<Coord> = HashSet::new();
    for shot in ordered {
        hit.insert(shot.coord);
        let ship = revealed.iter().find(|s| s.covers(shot.coord)).copied();
        let expected = match ship {
            None => ShotResult::Agua,
            Some(ship) if !ship.cells().all(|c| hit.contains(&c)) => ShotResult::Acertou,
            Some(ship) => ShotResult::Afundou {
                ship: ship.kind(),
                fim: revealed.iter().all(|s| s.cells().all(|c| hit.contains(&c))),
            },
        };
        if shot.result != expected {
            found.push(Discrepancy::WrongResult {
                shot,
                expected,
                ship,
            });
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{OwnBoard, TargetBoard};
    use crate::fleet::Orientation::{Horizontal as H, Vertical as V};
    use crate::fleet::ShipKind::{self, *};

    fn c(s: &str) -> Coord {
        s.parse().unwrap()
    }

    fn ship(kind: ShipKind, start: &str, o: crate::fleet::Orientation) -> Ship {
        Ship::new(kind, c(start), o).unwrap()
    }

    /// PA A1-A5, EN B1-B4, CR J8-J10, CR C4-E4, DE I1-J1, DE E6-F6.
    fn fleet() -> Vec<Ship> {
        vec![
            ship(PA, "A1", H),
            ship(EN, "B1", H),
            ship(CR, "J8", H),
            ship(CR, "C4", V),
            ship(DE, "I1", V),
            ship(DE, "E6", V),
        ]
    }

    fn shot(seq: u32, coord: &str, result: ShotResult) -> Shot {
        Shot {
            seq,
            coord: c(coord),
            result,
        }
    }

    /// Honest answers for shooting `squares` in order, from a real board.
    fn honest(squares: &[&str]) -> Vec<Shot> {
        let mut board = OwnBoard::new(Fleet::new(fleet()).unwrap());
        let mut target = TargetBoard::new();
        for (i, sq) in squares.iter().enumerate() {
            let seq = i as u32 + 1;
            let result = board.receive_shot(seq, c(sq)).unwrap();
            target.record(seq, c(sq), result).unwrap();
        }
        target.shots().to_vec()
    }

    fn messages(found: &[Discrepancy]) -> Vec<String> {
        found.iter().map(ToString::to_string).collect()
    }

    const ALL_SHIP_SQUARES: [&str; 19] = [
        "A1", "A2", "A3", "A4", "A5", "B1", "B2", "B3", "B4", "J8", "J9", "J10", "C4", "D4", "E4",
        "I1", "J1", "E6", "F6",
    ];

    #[test]
    fn honest_partial_game_has_no_discrepancies() {
        let shots = honest(&["B7", "C4", "D4", "E4", "A1", "J10"]);
        assert_eq!(verify(&fleet(), &shots), []);
    }

    #[test]
    fn honest_full_game_has_no_discrepancies() {
        let mut squares = vec!["G7", "H3"];
        squares.extend(ALL_SHIP_SQUARES);
        let shots = honest(&squares);
        assert!(shots.last().unwrap().result.is_fim());
        assert_eq!(verify(&fleet(), &shots), []);
    }

    #[test]
    fn shot_order_in_the_list_does_not_matter() {
        let mut shots = honest(&["C4", "D4", "E4"]);
        shots.reverse();
        assert_eq!(verify(&fleet(), &shots), []);
    }

    #[test]
    fn agua_on_a_ship() {
        let shots = [shot(1, "C4", ShotResult::Agua)];
        assert_eq!(
            messages(&verify(&fleet(), &shots)),
            ["shot 1: AGUA at C4 but CR occupies C4"]
        );
    }

    #[test]
    fn hit_on_water() {
        let shots = [
            shot(1, "G7", ShotResult::Acertou),
            shot(
                2,
                "H8",
                ShotResult::Afundou {
                    ship: DE,
                    fim: false,
                },
            ),
        ];
        assert_eq!(
            messages(&verify(&fleet(), &shots)),
            [
                "shot 1: ACERTOU at G7 but no ship occupies G7",
                "shot 2: AFUNDOU DE at H8 but no ship occupies H8",
            ]
        );
    }

    #[test]
    fn sunk_the_wrong_kind() {
        let shots = [
            shot(1, "I1", ShotResult::Acertou),
            shot(
                2,
                "J1",
                ShotResult::Afundou {
                    ship: CR,
                    fim: false,
                },
            ),
        ];
        assert_eq!(
            messages(&verify(&fleet(), &shots)),
            ["shot 2: AFUNDOU CR at J1 but DE occupies J1"]
        );
    }

    #[test]
    fn acertou_when_it_sank() {
        let shots = [
            shot(1, "I1", ShotResult::Acertou),
            shot(2, "J1", ShotResult::Acertou),
        ];
        assert_eq!(
            messages(&verify(&fleet(), &shots)),
            ["shot 2: ACERTOU at J1 but that shot sank it (expected AFUNDOU DE)"]
        );
    }

    #[test]
    fn afundou_too_early() {
        let shots = [shot(
            1,
            "C4",
            ShotResult::Afundou {
                ship: CR,
                fim: false,
            },
        )];
        assert_eq!(
            messages(&verify(&fleet(), &shots)),
            ["shot 1: AFUNDOU CR at C4 but CR still had squares not hit (expected ACERTOU)"]
        );
    }

    #[test]
    fn fim_too_early() {
        let mut shots = honest(&["I1", "J1"]);
        shots[1].result = ShotResult::Afundou {
            ship: DE,
            fim: true,
        };
        assert_eq!(
            messages(&verify(&fleet(), &shots)),
            ["shot 2: AFUNDOU DE FIM at J1 but other ships were still afloat"]
        );
    }

    #[test]
    fn missing_fim_on_the_last_ship() {
        let mut shots = honest(&ALL_SHIP_SQUARES);
        let last = shots.last_mut().unwrap();
        last.result = ShotResult::Afundou {
            ship: DE,
            fim: false,
        };
        assert_eq!(
            messages(&verify(&fleet(), &shots)),
            ["shot 19: AFUNDOU DE at F6 but that was the last ship (expected AFUNDOU DE FIM)"]
        );
    }

    #[test]
    fn invalid_fleet_is_reported_and_answers_still_checked() {
        let mut revealed = fleet();
        revealed.pop(); // drop the DE at E6-F6
        let shots = [
            shot(1, "C4", ShotResult::Acertou),
            shot(2, "E6", ShotResult::Acertou),
        ];
        assert_eq!(
            messages(&verify(&revealed, &shots)),
            [
                "revealed fleet is invalid: fleet incomplete, missing DE",
                "shot 2: ACERTOU at E6 but no ship occupies E6",
            ]
        );
    }

    #[test]
    fn overlapping_fleet_is_reported() {
        let mut revealed = fleet();
        revealed[5] = ship(DE, "C4", H); // C4-C5, over the CR at C4
        let found = verify(&revealed, &[]);
        assert!(matches!(
            &found[..],
            [Discrepancy::InvalidFleet(FleetError::Placement(_))]
        ));
        assert_eq!(
            found[0].to_string(),
            "revealed fleet is invalid: DE:C4:H overlaps CR:C4:V at C4"
        );
    }

    #[test]
    fn moved_ship_is_caught() {
        // The CR answered at C4-E4 during the game, but FROTA puts it at C5-E5.
        let shots = honest(&["C4", "D4", "E4"]);
        let mut revealed = fleet();
        revealed[3] = ship(CR, "C5", V);
        assert_eq!(
            messages(&verify(&revealed, &shots)),
            [
                "shot 1: ACERTOU at C4 but no ship occupies C4",
                "shot 2: ACERTOU at D4 but no ship occupies D4",
                "shot 3: AFUNDOU CR at E4 but no ship occupies E4",
            ]
        );
    }
}
