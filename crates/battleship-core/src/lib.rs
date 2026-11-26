//! Game rules, protocol messages and the game state machine. No I/O.

pub mod board;
pub mod coord;
pub mod fleet;
pub mod protocol;
pub mod role;

pub use board::{
    OwnBoard, OwnBoardView, OwnCell, ShotError, TargetBoard, TargetBoardView, TargetCell,
};
pub use coord::{BOARD_SIZE, Coord, CoordError};
pub use fleet::{Fleet, FleetBuilder, FleetError, Orientation, PlacementError, Ship, ShipKind};
pub use protocol::{ErrorReason, Message, ParseError, ShotResult};
pub use role::Role;
