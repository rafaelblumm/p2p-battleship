//! Game rules, protocol messages and the game state machine. No I/O.

pub mod board;
pub mod coord;
pub mod fleet;
pub mod game;
pub mod protocol;
pub mod role;
pub mod verify;

pub use board::{
    OwnBoard, OwnBoardView, OwnCell, Shot, ShotError, TargetBoard, TargetBoardView, TargetCell,
};
pub use coord::{BOARD_SIZE, Coord, CoordError};
pub use fleet::{Fleet, FleetBuilder, FleetError, Orientation, PlacementError, Ship, ShipKind};
pub use game::{CloseReason, 
    Game, GameOutcome, GameView, Input, LogLevel, MAX_RESENDS, Output, Phase, ShotRejection,
    UiEvent,
};
pub use protocol::{ErrorReason, Message, ParseError, ShotResult};
pub use role::Role;
pub use verify::{Discrepancy, verify};
