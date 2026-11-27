//! Command-line arguments.
//!
//! ```text
//! battleship-ui --escutar PORTA            --apelido NOME [--log ARQUIVO]
//! battleship-ui --conectar IP PORTA        --apelido NOME [--log ARQUIVO]
//! battleship-ui                           [--apelido NOME] [--log ARQUIVO]
//! ```
//!
//! At most one of `--escutar` (host) and `--conectar` (guest), each of which
//! needs `--apelido`; with neither, the welcome menu lets the player choose
//! and type the nickname (`--apelido` then only prefills it).
//! Parsing uses clap; its help and error messages are replaced with
//! Brazilian Portuguese ones ([`CliError::message`]). Invalid arguments print
//! the error and the usage line and exit with status 2.

use std::fmt;
use std::net::{SocketAddr, ToSocketAddrs};
use std::path::PathBuf;

use battleship_core::Role;
use battleship_core::protocol::is_valid_text_field;
use clap::error::{ContextKind, ErrorKind};
use clap::{ArgAction, ArgGroup, Parser};
use serde::{Deserialize, Serialize};

/// The port used when none is given (the menu's host mode, and an address
/// typed without a port).
pub const DEFAULT_PORT: u16 = 5000;

/// Longest nickname accepted, in characters (it is shown on both screens).
pub const MAX_NICKNAME_CHARS: usize = 20;

const USAGE: &str =
    "battleship-ui [--escutar PORTA | --conectar IP PORTA] [--apelido NOME] [--log ARQUIVO]";

#[derive(Debug, Parser)]
#[command(
    version,
    about = "Batalha naval P2P sobre TCP (protocolo da turma, versão 1).\n\
             Sem --escutar nem --conectar, abre o menu inicial, \
             onde também se digita o apelido.",
    override_usage = USAGE,
    help_template = "{about-with-newline}\nUso: {usage}\n\nOpções:\n{options}{after-help}",
    disable_help_flag = true,
    disable_version_flag = true,
    group(ArgGroup::new("modo").args(["escutar", "conectar"])),
    after_help = "Exemplos:\n  \
        battleship-ui\n  \
        battleship-ui --escutar 5000 --apelido ana\n  \
        battleship-ui --conectar 192.168.0.10 5000 --apelido beto --log beto.log"
)]
struct Cli {
    /// Anfitrião: espera o adversário nesta porta TCP.
    #[arg(long, value_name = "PORTA", value_parser = parse_port, requires = "apelido")]
    escutar: Option<u16>,

    /// Convidado: conecta ao anfitrião em IP PORTA.
    #[arg(long, num_args = 2, value_names = ["IP", "PORTA"], requires = "apelido")]
    conectar: Option<Vec<String>>,

    /// Seu apelido, enviado ao adversário no OLA (obrigatório com --escutar ou --conectar).
    #[arg(long, value_name = "NOME", value_parser = parse_nickname)]
    apelido: Option<String>,

    /// Arquivo de log [padrão: battleship-host.log ou battleship-guest.log].
    #[arg(long, value_name = "ARQUIVO")]
    log: Option<PathBuf>,

    /// Mostra esta ajuda.
    #[arg(short, long, action = ArgAction::Help)]
    help: Option<bool>,

    /// Mostra a versão.
    #[arg(short = 'V', long, action = ArgAction::Version)]
    version: Option<bool>,
}

/// Validated arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    /// `None`: choose in the welcome menu.
    pub mode: Option<Mode>,
    /// Always set when `mode` is; for the menu, only a suggestion.
    pub nickname: Option<String>,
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

/// Why the arguments were not accepted.
#[derive(Debug)]
pub enum CliError {
    /// Rejected by clap (or `--help` / `--version`, which are not errors).
    Clap(clap::Error),
    /// Parsed, but `--conectar` names an address that cannot be used.
    Address(String),
}

impl CliError {
    #[cfg(test)]
    pub fn kind(&self) -> ErrorKind {
        match self {
            CliError::Clap(e) => e.kind(),
            CliError::Address(_) => ErrorKind::ValueValidation,
        }
    }

    /// The error in Portuguese, without the usage line.
    pub fn message(&self) -> String {
        match self {
            CliError::Clap(e) => clap_message(e),
            CliError::Address(message) => message.clone(),
        }
    }

    /// Prints help or version (exit 0) or the error and usage (exit 2).
    pub fn exit(self) -> ! {
        if let CliError::Clap(e) = &self
            && matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion)
        {
            e.exit()
        }
        eprintln!("{self}");
        std::process::exit(2)
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "erro: {}\n\nUso: {USAGE}\n\nPara mais informações, use --help.",
            self.message()
        )
    }
}

impl Mode {
    pub fn role(self) -> Role {
        match self {
            Mode::Listen { .. } => Role::Host,
            Mode::Connect { .. } => Role::Guest,
        }
    }
}

impl Config {
    /// Parses the process arguments; prints usage and exits on error.
    pub fn from_args() -> Self {
        Self::try_parse_from(std::env::args_os()).unwrap_or_else(|e| e.exit())
    }

    pub fn try_parse_from<I, T>(args: I) -> Result<Self, CliError>
    where
        I: IntoIterator<Item = T>,
        T: Into<std::ffi::OsString> + Clone,
    {
        let cli = Cli::try_parse_from(args).map_err(CliError::Clap)?;
        let mode = match (cli.escutar, cli.conectar) {
            (Some(port), None) => Some(Mode::Listen { port }),
            (None, Some(target)) => Some(Mode::Connect {
                addr: resolve(&target[0], &target[1]).map_err(CliError::Address)?,
            }),
            (None, None) => None,
            // The "modo" group makes both at once a conflict.
            (Some(_), Some(_)) => unreachable!("clap rejects --escutar with --conectar"),
        };
        Ok(Config {
            mode,
            nickname: cli.apelido,
            log: cli.log,
        })
    }
}

/// clap's error, reworded in Portuguese from the context clap attaches.
fn clap_message(e: &clap::Error) -> String {
    let get = |kind| e.get(kind).map(|v| v.to_string());
    let arg = get(ContextKind::InvalidArg).unwrap_or_default();
    match e.kind() {
        ErrorKind::MissingRequiredArgument => format!("falta o argumento obrigatório {arg}"),
        ErrorKind::ArgumentConflict => {
            let other = get(ContextKind::PriorArg).unwrap_or_default();
            if other == arg {
                format!("{arg} só pode ser usado uma vez")
            } else {
                format!("{arg} não pode ser usado junto com {other}")
            }
        }
        ErrorKind::WrongNumberOfValues => {
            let expected = get(ContextKind::ExpectedNumValues).unwrap_or_default();
            let actual = get(ContextKind::ActualNumValues).unwrap_or_default();
            format!("{arg} precisa de {expected} valores, mas recebeu {actual}")
        }
        ErrorKind::InvalidValue | ErrorKind::ValueValidation => {
            let value = get(ContextKind::InvalidValue).unwrap_or_default();
            if value.is_empty() && e.kind() == ErrorKind::InvalidValue {
                return format!("falta o valor de {arg}");
            }
            match std::error::Error::source(e) {
                Some(reason) => format!("valor inválido '{value}' para {arg}: {reason}"),
                None => format!("valor inválido '{value}' para {arg}"),
            }
        }
        ErrorKind::UnknownArgument => format!("argumento desconhecido: {arg}"),
        ErrorKind::TooManyValues => {
            let value = get(ContextKind::InvalidValue).unwrap_or_default();
            format!("valor a mais '{value}' para {arg}")
        }
        _ => "argumentos inválidos".into(),
    }
}

pub fn parse_port(text: &str) -> Result<u16, String> {
    match text.parse::<u16>() {
        Ok(0) | Err(_) => Err("a porta deve ser um número de 1 a 65535".into()),
        Ok(port) => Ok(port),
    }
}

pub fn parse_nickname(text: &str) -> Result<String, String> {
    if !is_valid_text_field(text) {
        return Err("o apelido não pode ser vazio, ter caracteres de controle, \
                    nem começar, terminar ou ter dois espaços seguidos"
            .into());
    }
    if text.chars().count() > MAX_NICKNAME_CHARS {
        return Err(format!(
            "o apelido pode ter no máximo {MAX_NICKNAME_CHARS} caracteres"
        ));
    }
    Ok(text.to_owned())
}

/// `--conectar IP PORTA`: an IP address (or a host name) and a port.
fn resolve(host: &str, port: &str) -> Result<SocketAddr, String> {
    let port =
        parse_port(port).map_err(|e| format!("valor inválido '{port}' para --conectar: {e}"))?;
    lookup(host, port)
        .ok_or_else(|| format!("não foi possível encontrar o endereço '{host}' de --conectar"))
}

/// An IP address, or the first address a host name resolves to.
pub fn lookup(host: &str, port: u16) -> Option<SocketAddr> {
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return Some(SocketAddr::new(ip, port));
    }
    (host, port).to_socket_addrs().ok()?.next()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    fn parse(args: &[&str]) -> Result<Config, CliError> {
        Config::try_parse_from(std::iter::once("battleship-ui").chain(args.iter().copied()))
    }

    fn kind(args: &[&str]) -> ErrorKind {
        parse(args).unwrap_err().kind()
    }

    fn message(args: &[&str]) -> String {
        parse(args).unwrap_err().message()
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
                mode: Some(Mode::Listen { port: 5000 }),
                nickname: Some("ana".into()),
                log: None
            }
        );
        assert_eq!(config.mode.unwrap().role(), Role::Host);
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
            Some(Mode::Connect {
                addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 0, 10)), 5000)
            })
        );
        assert_eq!(config.nickname.as_deref(), Some("Ana Paula"));
        assert_eq!(config.log, Some(PathBuf::from("x.log")));
        assert_eq!(config.mode.unwrap().role(), Role::Guest);
    }

    #[test]
    fn ipv6_and_host_names_are_accepted() {
        let config = parse(&["--conectar", "::1", "5000", "--apelido", "a"]).unwrap();
        assert!(matches!(config.mode, Some(Mode::Connect { addr }) if addr.is_ipv6()));
        let config = parse(&["--conectar", "localhost", "5000", "--apelido", "a"]).unwrap();
        assert!(matches!(config.mode, Some(Mode::Connect { addr }) if addr.ip().is_loopback()));
    }

    #[test]
    fn at_most_one_mode_and_none_means_the_menu() {
        let config = parse(&["--apelido", "ana"]).unwrap();
        assert_eq!(config.mode, None);
        assert_eq!(config.nickname.as_deref(), Some("ana"), "prefills the menu");
        let config = parse(&[]).unwrap();
        assert_eq!(
            (config.mode, config.nickname),
            (None, None),
            "typed in the menu"
        );
        let both = [
            "--escutar",
            "5000",
            "--conectar",
            "127.0.0.1",
            "5000",
            "--apelido",
            "ana",
        ];
        assert_eq!(kind(&both), ErrorKind::ArgumentConflict);
        let text = message(&both);
        assert!(text.contains("não pode ser usado junto com"), "{text}");
    }

    #[test]
    fn a_mode_needs_a_nickname() {
        for args in [
            &["--escutar", "5000"][..],
            &["--conectar", "10.0.0.1", "5000"][..],
        ] {
            assert_eq!(kind(args), ErrorKind::MissingRequiredArgument, "{args:?}");
            assert_eq!(
                message(args),
                "falta o argumento obrigatório --apelido <NOME>",
                "{args:?}"
            );
        }
    }

    #[test]
    fn nickname_is_required_and_validated() {
        assert_eq!(
            kind(&["--escutar", "5000"]),
            ErrorKind::MissingRequiredArgument
        );
        assert_eq!(
            message(&["--escutar", "5000"]),
            "falta o argumento obrigatório --apelido <NOME>"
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
        assert_eq!(
            message(&["--escutar", "5000", "--apelido", "abcdefghijklmnopqrstu"]),
            "valor inválido 'abcdefghijklmnopqrstu' para --apelido <NOME>: \
             o apelido pode ter no máximo 20 caracteres"
        );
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
        assert_eq!(
            message(&["--escutar", "0", "--apelido", "a"]),
            "valor inválido '0' para --escutar <PORTA>: a porta deve ser um número de 1 a 65535"
        );
        assert_eq!(
            message(&["--conectar", "127.0.0.1", "0", "--apelido", "a"]),
            "valor inválido '0' para --conectar: a porta deve ser um número de 1 a 65535"
        );
        // Looks like an option to clap; rejected either way.
        assert!(parse(&["--escutar", "-1", "--apelido", "a"]).is_err());
        assert!(parse(&["--escutar", "65535", "--apelido", "a"]).is_ok());
    }

    #[test]
    fn conectar_needs_both_ip_and_port() {
        assert_eq!(
            message(&["--conectar", "127.0.0.1", "--apelido", "a"]),
            "--conectar <IP> <PORTA> precisa de 2 valores, mas recebeu 1"
        );
        for args in [
            &["--conectar", "--apelido", "a"][..],
            &["--apelido", "a", "--conectar", "127.0.0.1"][..],
        ] {
            let text = message(args);
            assert!(text.contains("--conectar"), "{args:?}: {text}");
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
        assert_eq!(
            err.message(),
            "não foi possível encontrar o endereço 'no-such-host.invalid' de --conectar"
        );
    }

    #[test]
    fn unknown_arguments_are_rejected() {
        let args = ["--escutar", "5000", "--apelido", "a", "--porta", "1"];
        assert_eq!(kind(&args), ErrorKind::UnknownArgument);
        assert_eq!(message(&args), "argumento desconhecido: --porta");
    }

    #[test]
    fn repeated_option_is_reported() {
        let text = message(&["--escutar", "1", "--escutar", "2", "--apelido", "a"]);
        assert_eq!(text, "--escutar <PORTA> só pode ser usado uma vez");
    }

    #[test]
    fn missing_value_is_reported() {
        assert_eq!(
            message(&["--escutar", "5000", "--apelido"]),
            "falta o valor de --apelido <NOME>"
        );
    }

    #[test]
    fn full_error_text_has_usage_and_hint() {
        let text = parse(&["--escutar", "5000"]).unwrap_err().to_string();
        assert!(
            text.starts_with("erro: falta o argumento obrigatório --apelido"),
            "{text}"
        );
        assert!(text.contains(&format!("Uso: {USAGE}")), "{text}");
        assert!(
            text.ends_with("Para mais informações, use --help."),
            "{text}"
        );
    }

    #[test]
    fn help_is_in_portuguese_and_mentions_every_option() {
        use clap::CommandFactory;
        let help = Cli::command().render_help().to_string();
        for part in [
            "Uso: battleship-ui [--escutar PORTA | --conectar IP PORTA]",
            "Sem --escutar nem --conectar, abre o menu inicial, onde também se digita o apelido.",
            "Opções:",
            "--escutar <PORTA>",
            "--conectar <IP> <PORTA>",
            "--apelido <NOME>",
            "--log <ARQUIVO>",
            "Mostra esta ajuda",
            "Mostra a versão",
            "Exemplos:",
        ] {
            assert!(help.contains(part), "{part} missing from:\n{help}");
        }
        for english in ["Usage", "Options", "Print help", "Print version"] {
            assert!(!help.contains(english), "{english} in:\n{help}");
        }
        assert_eq!(kind(&["--help"]), ErrorKind::DisplayHelp);
        assert_eq!(kind(&["-V"]), ErrorKind::DisplayVersion);
    }
}
