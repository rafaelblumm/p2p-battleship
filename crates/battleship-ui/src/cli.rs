//! Command-line arguments.
//!
//! ```text
//! battleship-ui --escutar PORTA            --apelido NOME [--log ARQUIVO]
//! battleship-ui --conectar IP PORTA        --apelido NOME [--log ARQUIVO]
//! ```
//!
//! Exactly one of `--escutar` (host) and `--conectar` (guest) is required.
//! Invalid arguments make clap print a usage message and exit with status 2.

use std::net::{SocketAddr, ToSocketAddrs};
use std::path::PathBuf;

use battleship_core::Role;
use battleship_core::protocol::is_valid_text_field;
use clap::{ArgGroup, Parser};
use serde::{Deserialize, Serialize};

/// Longest nickname accepted, in characters (it is shown on both screens).
pub const MAX_NICKNAME_CHARS: usize = 20;

#[derive(Debug, Parser)]
#[command(
    version,
    about = "Batalha naval P2P sobre TCP (protocolo da turma, versão 1).",
    group(ArgGroup::new("modo").required(true).args(["escutar", "conectar"])),
    after_help = "Exemplos:\n  \
        battleship-ui --escutar 5000 --apelido ana\n  \
        battleship-ui --conectar 192.168.0.10 5000 --apelido beto --log beto.log"
)]
struct Cli {
    /// Host: wait for the opponent on this TCP port.
    #[arg(long, value_name = "PORTA", value_parser = parse_port)]
    escutar: Option<u16>,

    /// Guest: connect to the host at IP PORTA.
    #[arg(long, num_args = 2, value_names = ["IP", "PORTA"])]
    conectar: Option<Vec<String>>,

    /// Your nickname, sent to the opponent in OLA.
    #[arg(long, value_name = "NOME", value_parser = parse_nickname)]
    apelido: String,

    /// Log file [default: battleship-host.log or battleship-guest.log].
    #[arg(long, value_name = "ARQUIVO")]
    log: Option<PathBuf>,
}

/// Validated arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    pub mode: Mode,
    pub nickname: String,
    pub log: Option<PathBuf>,
}

/// Which side of the game to play.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    /// `--escutar PORTA`
    Listen { port: u16 },
    /// `--conectar IP PORTA`
    Connect { addr: SocketAddr },
}

impl Config {
    pub fn role(&self) -> Role {
        match self.mode {
            Mode::Listen { .. } => Role::Host,
            Mode::Connect { .. } => Role::Guest,
        }
    }

    /// Parses the process arguments; prints usage and exits on error.
    pub fn from_args() -> Self {
        match Self::try_parse_from(std::env::args_os()) {
            Ok(config) => config,
            Err(e) => e.exit(),
        }
    }

    pub fn try_parse_from<I, T>(args: I) -> Result<Self, clap::Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<std::ffi::OsString> + Clone,
    {
        use clap::CommandFactory;
        let cli = Cli::try_parse_from(args)?;
        let mode = match (cli.escutar, cli.conectar) {
            (Some(port), None) => Mode::Listen { port },
            (None, Some(target)) => {
                let addr = resolve(&target[0], &target[1]).map_err(|msg| {
                    Cli::command().error(clap::error::ErrorKind::ValueValidation, msg)
                })?;
                Mode::Connect { addr }
            }
            // The "modo" group makes these unreachable.
            _ => unreachable!("clap enforces exactly one of --escutar and --conectar"),
        };
        Ok(Config {
            mode,
            nickname: cli.apelido,
            log: cli.log,
        })
    }
}

fn parse_port(text: &str) -> Result<u16, String> {
    match text.parse::<u16>() {
        Ok(0) | Err(_) => Err(format!(
            "invalid port {text:?}: expected a number from 1 to 65535"
        )),
        Ok(port) => Ok(port),
    }
}

fn parse_nickname(text: &str) -> Result<String, String> {
    if !is_valid_text_field(text) {
        return Err(
            "the nickname must not be empty, contain control characters, \
                    or start, end or have two spaces in a row"
                .into(),
        );
    }
    if text.chars().count() > MAX_NICKNAME_CHARS {
        return Err(format!(
            "the nickname is longer than {MAX_NICKNAME_CHARS} characters"
        ));
    }
    Ok(text.to_owned())
}

/// `--conectar IP PORTA`: an IP address (or a host name) and a port.
fn resolve(host: &str, port: &str) -> Result<SocketAddr, String> {
    let port = parse_port(port).map_err(|e| format!("--conectar: {e}"))?;
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return Ok(SocketAddr::new(ip, port));
    }
    (host, port)
        .to_socket_addrs()
        .ok()
        .and_then(|mut addrs| addrs.next())
        .ok_or_else(|| format!("--conectar: cannot resolve host {host:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::ErrorKind;
    use std::net::{IpAddr, Ipv4Addr};

    fn parse(args: &[&str]) -> Result<Config, clap::Error> {
        Config::try_parse_from(std::iter::once("battleship-ui").chain(args.iter().copied()))
    }

    fn kind(args: &[&str]) -> ErrorKind {
        parse(args).unwrap_err().kind()
    }

    #[test]
    fn cli_definition_is_consistent() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }

    #[test]
    fn host_arguments() {
        let config = parse(&["--escutar", "5000", "--apelido", "ana"]).unwrap();
        assert_eq!(
            config,
            Config {
                mode: Mode::Listen { port: 5000 },
                nickname: "ana".into(),
                log: None
            }
        );
        assert_eq!(config.role(), Role::Host);
    }

    #[test]
    fn guest_arguments_with_log() {
        let config = parse(&[
            "--conectar",
            "192.168.0.10",
            "5000",
            "--apelido",
            "Ana Paula",
            "--log",
            "x.log",
        ])
        .unwrap();
        assert_eq!(
            config.mode,
            Mode::Connect {
                addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 0, 10)), 5000)
            }
        );
        assert_eq!(config.nickname, "Ana Paula");
        assert_eq!(config.log, Some(PathBuf::from("x.log")));
        assert_eq!(config.role(), Role::Guest);
    }

    #[test]
    fn ipv6_and_host_names_are_accepted() {
        let config = parse(&["--conectar", "::1", "5000", "--apelido", "a"]).unwrap();
        assert!(matches!(config.mode, Mode::Connect { addr } if addr.is_ipv6()));
        let config = parse(&["--conectar", "localhost", "5000", "--apelido", "a"]).unwrap();
        assert!(matches!(config.mode, Mode::Connect { addr } if addr.ip().is_loopback()));
    }

    #[test]
    fn exactly_one_mode_is_required() {
        assert_eq!(
            kind(&["--apelido", "ana"]),
            ErrorKind::MissingRequiredArgument
        );
        assert_eq!(
            kind(&[
                "--escutar",
                "5000",
                "--conectar",
                "127.0.0.1",
                "5000",
                "--apelido",
                "ana"
            ]),
            ErrorKind::ArgumentConflict
        );
    }

    #[test]
    fn nickname_is_required_and_validated() {
        assert_eq!(
            kind(&["--escutar", "5000"]),
            ErrorKind::MissingRequiredArgument
        );
        for bad in [
            "",
            " ana",
            "ana ",
            "ana  paula",
            "a\tb",
            "abcdefghijklmnopqrstu",
        ] {
            assert_eq!(
                kind(&["--escutar", "5000", "--apelido", bad]),
                ErrorKind::ValueValidation,
                "{bad:?}"
            );
        }
        assert!(parse(&["--escutar", "5000", "--apelido", "abcdefghijklmnopqrst"]).is_ok());
        assert!(parse(&["--escutar", "5000", "--apelido", "João"]).is_ok());
    }

    #[test]
    fn ports_are_validated() {
        for bad in ["0", "65536", "abc", ""] {
            assert_eq!(
                kind(&["--escutar", bad, "--apelido", "a"]),
                ErrorKind::ValueValidation,
                "{bad:?}"
            );
            assert_eq!(
                kind(&["--conectar", "127.0.0.1", bad, "--apelido", "a"]),
                ErrorKind::ValueValidation,
                "{bad:?}"
            );
        }
        // Looks like an option to clap; rejected either way.
        assert!(parse(&["--escutar", "-1", "--apelido", "a"]).is_err());
        assert!(parse(&["--escutar", "65535", "--apelido", "a"]).is_ok());
    }

    #[test]
    fn conectar_needs_both_ip_and_port() {
        for args in [
            &["--conectar", "127.0.0.1", "--apelido", "a"][..],
            &["--conectar", "--apelido", "a"][..],
            &["--apelido", "a", "--conectar", "127.0.0.1"][..],
        ] {
            let err = parse(args).unwrap_err();
            assert_eq!(err.exit_code(), 2, "{args:?}");
            assert!(err.to_string().contains("--conectar"), "{args:?}: {err}");
        }
    }

    #[test]
    fn unresolvable_host_is_a_usage_error() {
        let err = parse(&[
            "--conectar",
            "no-such-host.invalid",
            "5000",
            "--apelido",
            "a",
        ])
        .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::ValueValidation);
        assert!(err.to_string().contains("cannot resolve"));
    }

    #[test]
    fn unknown_arguments_are_rejected() {
        assert_eq!(
            kind(&["--escutar", "5000", "--apelido", "a", "--porta", "1"]),
            ErrorKind::UnknownArgument
        );
    }

    #[test]
    fn help_mentions_every_option() {
        use clap::CommandFactory;
        let help = Cli::command().render_help().to_string();
        for option in [
            "--escutar <PORTA>",
            "--conectar <IP> <PORTA>",
            "--apelido <NOME>",
            "--log <ARQUIVO>",
        ] {
            assert!(help.contains(option), "{option} missing from:\n{help}");
        }
    }
}
