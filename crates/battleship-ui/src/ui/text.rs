//! Everything the player reads, in Brazilian Portuguese.
//!
//! The core library reports what happened as data (events, results,
//! reasons); this module words it. The log file stays in English.

use battleship_core::verify::Discrepancy;
use battleship_core::{
    CloseReason, CoordError, ErrorReason, FleetError, GameOutcome, Orientation, PlacementError,
    ShipKind, ShotRejection, ShotResult, TargetCell, UiEvent,
};

use super::app::Tone;

/// Text for the message log. Most events give one line; a fleet check with
/// problems gives one line per problem.
pub fn describe(event: &UiEvent) -> Vec<(Tone, String)> {
    let one = |tone, text: String| vec![(tone, text)];
    match event {
        UiEvent::PeerJoined { nickname } => one(
            Tone::Info,
            format!("{nickname} entrou no jogo. Posicione a sua frota."),
        ),
        UiEvent::PeerReady => one(Tone::Info, "A frota do adversário está pronta.".into()),
        UiEvent::GameStarted { my_turn: true } => {
            one(Tone::Good, "O jogo começou! Você atira primeiro.".into())
        }
        UiEvent::GameStarted { my_turn: false } => one(
            Tone::Info,
            "O jogo começou! O adversário atira primeiro.".into(),
        ),
        UiEvent::ShotFired { seq, coord } => one(Tone::Info, format!("Tiro {seq} em {coord}...")),
        UiEvent::ShotAnswered { coord, result } => {
            let tone = if *result == ShotResult::Agua {
                Tone::Info
            } else {
                Tone::Good
            };
            one(
                tone,
                format!("Seu tiro em {coord}: {}", shot_result(*result)),
            )
        }
        UiEvent::ShotReceived { coord, result } => {
            let tone = if *result == ShotResult::Agua {
                Tone::Info
            } else {
                Tone::Bad
            };
            one(
                tone,
                format!("O adversário atirou em {coord}: {}", shot_result(*result)),
            )
        }
        UiEvent::ShotRejected { coord, reason } => one(
            Tone::Warn,
            format!(
                "Não é possível atirar em {coord}: {}.",
                shot_rejection(*reason)
            ),
        ),
        UiEvent::Resending {
            seq,
            coord,
            attempt,
        } => one(
            Tone::Warn,
            format!(
                "Sem resposta, reenviando tiro {seq} ({coord}), tentativa {attempt}/{}.",
                battleship_core::MAX_RESENDS
            ),
        ),
        UiEvent::PeerError(reason) => one(Tone::Warn, peer_error(reason)),
        UiEvent::Paused => one(
            Tone::Bad,
            "Conexão perdida. Jogo pausado, tentando reconectar...".into(),
        ),
        UiEvent::Resumed => one(Tone::Good, "Conexão restabelecida. O jogo continua.".into()),
        UiEvent::GameOver(GameOutcome::Won) => one(
            Tone::Good,
            "Você venceu! Conferindo a frota do adversário...".into(),
        ),
        UiEvent::GameOver(GameOutcome::Lost) => one(
            Tone::Bad,
            "Você perdeu. Conferindo a frota do adversário...".into(),
        ),
        UiEvent::Verified(found) if found.is_empty() => one(
            Tone::Good,
            "A frota do adversário confere com todas as respostas dele.".into(),
        ),
        UiEvent::Verified(found) => {
            let mut lines = vec![(
                Tone::Bad,
                format!(
                    "A conferência da frota do adversário encontrou {} problema(s):",
                    found.len()
                ),
            )];
            lines.extend(
                found
                    .iter()
                    .map(|d| (Tone::Bad, format!("  {}", discrepancy(d)))),
            );
            lines
        }
        UiEvent::Closed { reason } => one(
            Tone::Info,
            format!("Conexão encerrada: {}.", close_reason(*reason)),
        ),
    }
}

pub fn shot_result(result: ShotResult) -> String {
    match result {
        ShotResult::Agua => "água.".into(),
        ShotResult::Acertou => "acertou!".into(),
        ShotResult::Afundou { ship, fim: false } => format!("afundou o {}!", ship.name()),
        ShotResult::Afundou { ship, fim: true } => {
            format!("afundou o {}, o último navio!", ship.name())
        }
    }
}

/// An `ERRO` received from the peer: the code as sent, and what it means.
pub fn peer_error(reason: &ErrorReason) -> String {
    let meaning = match reason {
        ErrorReason::Versao => Some("versão do protocolo incompatível"),
        ErrorReason::Invalida => Some("ele não entendeu a nossa última mensagem"),
        ErrorReason::Turno => Some("mensagem fora de hora"),
        ErrorReason::Repetida => Some("casa já atingida"),
        ErrorReason::Other(_) => None,
    };
    match meaning {
        Some(meaning) => format!("O adversário enviou ERRO {reason}: {meaning}."),
        None => format!("O adversário enviou ERRO {reason}."),
    }
}

pub fn orientation_name(orientation: Orientation) -> &'static str {
    match orientation {
        Orientation::Horizontal => "horizontal",
        Orientation::Vertical => "vertical",
    }
}

/// `Porta-aviões`, `Cruzador`...: a ship's name at the start of a sentence.
pub fn capitalized_name(kind: ShipKind) -> String {
    let name = kind.name();
    let mut chars = name.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// A network error in words the player understands.
pub fn io_error(e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    match e.kind() {
        ConnectionRefused => "conexão recusada (o anfitrião já está esperando?)".into(),
        TimedOut | WouldBlock => "tempo esgotado".into(),
        AddrInUse => "a porta já está em uso".into(),
        PermissionDenied => "permissão negada".into(),
        AddrNotAvailable => "endereço indisponível".into(),
        HostUnreachable | NetworkUnreachable => "rede ou máquina inacessível".into(),
        ConnectionReset | ConnectionAborted => "a conexão foi interrompida".into(),
        _ => e.to_string(),
    }
}

/// Why a typed square is not a square.
pub fn coord_error(e: &CoordError) -> String {
    match e {
        CoordError::Empty => "digite uma casa".into(),
        CoordError::BadRow(c) => format!("a linha '{c}' não é uma letra de A a J"),
        CoordError::BadColumn(s) if s.is_empty() => "falta o número da coluna".into(),
        CoordError::BadColumn(s) => format!("a coluna '{s}' não é um número"),
        CoordError::ColumnOutOfRange(s) => format!("a coluna {s} não está entre 1 e 10"),
    }
}

/// What a square of the target board already holds.
pub fn target_cell(cell: TargetCell) -> String {
    match cell {
        TargetCell::Unknown => "ainda não atirado".into(),
        TargetCell::Miss => "água".into(),
        TargetCell::Hit => "acertou".into(),
        TargetCell::Sunk(kind) => format!("afundou o {}", kind.name()),
    }
}

pub fn shot_rejection(reason: ShotRejection) -> &'static str {
    match reason {
        ShotRejection::NotYourTurn => "não é a sua vez",
        ShotRejection::AlreadyShot => "você já atirou aí",
        ShotRejection::Paused => "o jogo está pausado",
    }
}

pub fn close_reason(reason: CloseReason) -> String {
    match reason {
        CloseReason::Finished(GameOutcome::Won) => "fim de jogo, você venceu".into(),
        CloseReason::Finished(GameOutcome::Lost) => "fim de jogo, você perdeu".into(),
        CloseReason::PlayerQuit => "você saiu do jogo".into(),
        CloseReason::PeerLeft => "o adversário saiu do jogo".into(),
        CloseReason::PeerLeftWithoutFrota => "o adversário saiu sem revelar a frota".into(),
        CloseReason::ConnectionLostBeforeStart => "a conexão caiu antes do início do jogo".into(),
        CloseReason::ReconnectFailed => {
            "não foi possível restabelecer a conexão, jogo abandonado".into()
        }
        CloseReason::VersionMismatch { version } => {
            format!("o adversário usa a versão {version} do protocolo")
        }
    }
}

/// One problem found in the opponent's revealed fleet.
pub fn discrepancy(d: &Discrepancy) -> String {
    use ShotResult::*;
    let (shot, expected, ship) = match d {
        Discrepancy::InvalidFleet(e) => {
            return format!("frota revelada inválida: {}", fleet_error(e));
        }
        Discrepancy::WrongResult {
            shot,
            expected,
            ship,
        } => (shot, *expected, ship),
    };
    let (given, at, seq) = (shot.result, shot.coord, shot.seq);
    let said = format!("tiro {seq}: respondeu {given} em {at}");
    match (given, expected, ship) {
        (Agua, _, Some(ship)) => format!("{said}, mas há um {} em {at}", ship.kind()),
        (_, Agua, _) => format!("{said}, mas não há navio em {at}"),
        (Afundou { ship: claimed, .. }, _, Some(ship)) if claimed != ship.kind() => {
            format!("{said}, mas o navio em {at} é um {}", ship.kind())
        }
        (Acertou, Afundou { .. }, _) => {
            format!("{said}, mas esse tiro afundou o navio (esperado {expected})")
        }
        (Afundou { ship, .. }, Acertou, _) => {
            format!("{said}, mas o {ship} ainda tinha casas sem acerto (esperado ACERTOU)")
        }
        (Afundou { fim: true, .. }, Afundou { fim: false, .. }, _) => {
            format!("{said}, mas ainda havia navios inteiros")
        }
        (Afundou { fim: false, .. }, Afundou { fim: true, .. }, _) => {
            format!("{said}, mas era o último navio (esperado {expected})")
        }
        _ => format!("{said}, esperado {expected}"),
    }
}

pub fn fleet_error(e: &FleetError) -> String {
    match e {
        FleetError::Placement(e) => placement_error(e),
        FleetError::Missing(kinds) => {
            let kinds: Vec<_> = kinds.iter().map(|k| k.code()).collect();
            format!("frota incompleta, faltam: {}", kinds.join(" "))
        }
    }
}

pub fn placement_error(e: &PlacementError) -> String {
    match e {
        PlacementError::OutOfBounds {
            kind,
            start,
            orientation,
        } => format!("{kind}:{start}:{orientation} não cabe no tabuleiro"),
        PlacementError::Overlap { ship, existing, at } => {
            format!("{ship} se sobrepõe a {existing} em {at}")
        }
        PlacementError::TooMany(kind) => {
            format!("a frota já tem {} {}", kind.count_in_fleet(), plural(*kind))
        }
    }
}

/// `1 porta-aviões`, `2 cruzadores`...
fn plural(kind: ShipKind) -> String {
    match (kind, kind.count_in_fleet()) {
        (_, 1) => kind.name().into(),
        (ShipKind::CR, _) => "cruzadores".into(),
        (ShipKind::DE, _) => "destróieres".into(),
        _ => format!("{}s", kind.name()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use battleship_core::verify::verify;
    use battleship_core::{Coord, Orientation, Ship, Shot};

    fn c(s: &str) -> Coord {
        s.parse().unwrap()
    }

    fn first(e: UiEvent) -> String {
        describe(&e).remove(0).1
    }

    #[test]
    fn events_read_in_portuguese() {
        assert_eq!(
            first(UiEvent::ShotAnswered {
                coord: c("B7"),
                result: ShotResult::Afundou {
                    ship: ShipKind::CR,
                    fim: true
                }
            }),
            "Seu tiro em B7: afundou o cruzador, o último navio!"
        );
        assert_eq!(
            first(UiEvent::Resending {
                seq: 3,
                coord: c("B7"),
                attempt: 2
            }),
            "Sem resposta, reenviando tiro 3 (B7), tentativa 2/5."
        );
        assert_eq!(
            first(UiEvent::ShotReceived {
                coord: c("B7"),
                result: ShotResult::Agua
            }),
            "O adversário atirou em B7: água."
        );
        assert_eq!(
            first(UiEvent::ShotRejected {
                coord: c("B7"),
                reason: ShotRejection::AlreadyShot
            }),
            "Não é possível atirar em B7: você já atirou aí."
        );
        assert_eq!(
            first(UiEvent::Closed {
                reason: CloseReason::Finished(GameOutcome::Won)
            }),
            "Conexão encerrada: fim de jogo, você venceu."
        );
    }

    #[test]
    fn every_close_reason_has_text() {
        for reason in [
            CloseReason::Finished(GameOutcome::Won),
            CloseReason::Finished(GameOutcome::Lost),
            CloseReason::PlayerQuit,
            CloseReason::PeerLeft,
            CloseReason::PeerLeftWithoutFrota,
            CloseReason::ConnectionLostBeforeStart,
            CloseReason::ReconnectFailed,
            CloseReason::VersionMismatch { version: 2 },
        ] {
            let text = close_reason(reason);
            assert!(!text.is_empty() && text != reason.to_string(), "{reason:?}");
        }
    }

    #[test]
    fn discrepancies_read_in_portuguese() {
        let ship = |k, s: &str, o| Ship::new(k, c(s), o).unwrap();
        let revealed = [ship(ShipKind::CR, "C4", Orientation::Vertical)];
        let shots = [
            Shot {
                seq: 1,
                coord: c("C4"),
                result: ShotResult::Agua,
            },
            Shot {
                seq: 2,
                coord: c("G7"),
                result: ShotResult::Acertou,
            },
        ];
        let found: Vec<String> = verify(&revealed, &shots).iter().map(discrepancy).collect();
        assert_eq!(
            found,
            [
                "frota revelada inválida: frota incompleta, faltam: PA EN CR DE DE",
                "tiro 1: respondeu AGUA em C4, mas há um CR em C4",
                "tiro 2: respondeu ACERTOU em G7, mas não há navio em G7",
            ]
        );
    }

    #[test]
    fn placement_errors_read_in_portuguese() {
        assert_eq!(
            placement_error(&PlacementError::TooMany(ShipKind::CR)),
            "a frota já tem 2 cruzadores"
        );
        assert_eq!(
            placement_error(&PlacementError::TooMany(ShipKind::PA)),
            "a frota já tem 1 porta-aviões"
        );
        let err = Ship::new(ShipKind::DE, c("A10"), Orientation::Horizontal).unwrap_err();
        assert_eq!(placement_error(&err), "DE:A10:H não cabe no tabuleiro");
    }

    #[test]
    fn peer_errors_name_the_code_and_explain_it() {
        assert_eq!(
            first(UiEvent::PeerError(ErrorReason::Turno)),
            "O adversário enviou ERRO turno: mensagem fora de hora."
        );
        assert_eq!(
            first(UiEvent::PeerError(ErrorReason::Repetida)),
            "O adversário enviou ERRO repetida: casa já atingida."
        );
        assert_eq!(
            first(UiEvent::PeerError(ErrorReason::Other(
                "coordenada fora".into()
            ))),
            "O adversário enviou ERRO coordenada fora."
        );
        assert_eq!(
            describe(&UiEvent::PeerError(ErrorReason::Invalida))[0].0,
            Tone::Warn
        );
    }
}
