//! Game rules, protocol messages and the game state machine. No I/O.

pub mod coord;
pub mod fleet;
pub mod role;

pub use coord::{BOARD_SIZE, Coord, CoordError};
pub use fleet::{Fleet, FleetBuilder, FleetError, Orientation, PlacementError, Ship, ShipKind};
pub use role::Role;
