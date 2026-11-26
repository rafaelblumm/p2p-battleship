//! Game rules, protocol messages and the game state machine. No I/O.

pub mod coord;
pub mod role;

pub use coord::{Coord, CoordError};
pub use role::Role;
