//! Which side of the connection this peer is.

use std::fmt;

/// The host listens (`--escutar`); the guest connects (`--conectar`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    Host,
    Guest,
}

impl Role {
    /// Lowercase name, used in file names such as `battleship-host.log`.
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Host => "host",
            Role::Guest => "guest",
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_is_lowercase() {
        assert_eq!(Role::Host.to_string(), "host");
        assert_eq!(Role::Guest.to_string(), "guest");
    }
}
