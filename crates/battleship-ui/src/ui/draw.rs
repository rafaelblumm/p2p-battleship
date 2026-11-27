//! The screen layout.
//!
//! ```text
//! ┌ Sua frota (ana) ────────┐┌ Adversário (beto) ──────┐
//! │                         ││                         │   board panes
//! └─────────────────────────┘└─────────────────────────┘
//!  Sua vez: digite uma casa e pressione Enter             status bar
//! ┌ Mensagens ─────────────────────────────────────────┐
//! │ 12:00:01 Tiro 1 em B7...                           │   message log
//! └────────────────────────────────────────────────────┘
//! ┌ Comando (Esc para sair) ───────────────────────────┐
//! │ > B7_                                              │   input line
//! └────────────────────────────────────────────────────┘
//! ```

use std::time::Instant;

use battleship_core::fleet::FLEET_COMPOSITION;
use battleship_core::verify::Discrepancy;
use battleship_core::{CloseReason, GameOutcome, Phase, Role, TargetBoard};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};

use super::app::{App, Tone};
use super::board;
use super::text;

/// Height of a board pane: the board plus the borders.
pub const BOARD_HEIGHT: u16 = board::BOARD_ROWS + 2;

pub fn render(frame: &mut Frame, app: &App) {
    let [boards, status, log, input] = Layout::vertical([
        Constraint::Length(BOARD_HEIGHT),
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(3),
    ])
    .areas(frame.area());
    let [own, target] =
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(boards);

    let now = Instant::now();
    render_boards(frame, app, own, target);
    render_pause_banner(frame, app, boards, now);
    frame.render_widget(status_line(app, now), status);
    // Once the session is over, the result takes the message log's place,
    // leaving the boards (and the revealed fleet) in view.
    match (app.ended, app.session_done) {
        (Some(reason), true) => render_final(frame, app, reason, log),
        _ => render_log(frame, app, log),
    }
    render_input(frame, app, input);
}

/// Whole seconds left until `deadline`, rounded up (30 right after the drop,
/// 1 in the last second).
pub fn secs_left(deadline: Instant, now: Instant) -> u64 {
    let left = deadline.saturating_duration_since(now).as_millis();
    left.div_ceil(1000) as u64
}

/// The pause banner, over the boards, while reconnecting.
fn render_pause_banner(frame: &mut Frame, app: &App, boards: Rect, now: Instant) {
    let paused = app.view.as_ref().is_some_and(|v| v.phase == Phase::Pausado);
    let content = (paused && app.ended.is_none()).then(|| pause_banner(app, now));
    let Some((block, lines)) = content else {
        return;
    };
    let width = 52.min(boards.width);
    // Wrap each line by words to the inside of the box, keeping its style.
    let inner = usize::from(width.saturating_sub(2)).max(1);
    let lines: Vec<Line> = lines
        .into_iter()
        .flat_map(|line| {
            let style = line.style;
            wrap_words(&line.to_string(), inner)
                .into_iter()
                .map(move |text| Line::from(text).style(style))
        })
        .collect();
    let height = (lines.len() as u16 + 2).min(boards.height);
    let area = Rect {
        x: boards.x + (boards.width - width) / 2,
        y: boards.y + (boards.height - height) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(lines).block(block).centered(), area);
}

/// Splits `text` into lines of at most `width` characters, breaking between
/// words (a single word longer than `width` gets a line of its own).
pub fn wrap_words(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let needed =
            current.chars().count() + usize::from(!current.is_empty()) + word.chars().count();
        if !current.is_empty() && needed > width {
            lines.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

/// "PAUSADO — reconectando" with the time left.
pub fn pause_banner(app: &App, now: Instant) -> (Block<'static>, Vec<Line<'static>>) {
    let style = Style::default().fg(Color::Black).bg(Color::Yellow);
    let host = app.view.as_ref().is_some_and(|v| v.role == Role::Host);
    let waiting = if host {
        "Aguardando o adversário se conectar de novo."
    } else {
        "Tentando conectar de novo ao anfitrião."
    };
    let left = match app.reconnect_deadline {
        Some(deadline) => format!("Conexão perdida. Restam {} s.", secs_left(deadline, now)),
        None => "Conexão perdida.".to_owned(),
    };
    let lines = vec![
        Line::from("PAUSADO — reconectando").style(Style::default().add_modifier(Modifier::BOLD)),
        Line::from(left),
        Line::from(waiting),
    ];
    (Block::bordered().style(style), lines)
}

/// The end of the game, in place of the message log: who won, the check
/// of the opponent's fleet, and how to leave.
fn render_final(frame: &mut Frame, app: &App, reason: CloseReason, area: Rect) {
    let (title, color) = match reason {
        CloseReason::ReconnectFailed => (" Jogo abandonado ", Color::Red),
        CloseReason::Finished(GameOutcome::Won) => (" Vitória! ", Color::Green),
        CloseReason::Finished(GameOutcome::Lost) => (" Derrota ", Color::Blue),
        _ => (" Fim de jogo ", Color::Gray),
    };
    let block = Block::bordered()
        .border_style(Style::default().fg(color))
        .title(
            Line::from(title)
                .style(Style::default().fg(color).add_modifier(Modifier::BOLD))
                .centered(),
        );
    let inner = block.inner(area);
    let lines = final_lines(app, reason, inner.width.into(), inner.height.into());
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// The final panel's text, wrapped to `width` and cut to `height` rows: a
/// long list of mismatches is shortened with "... e mais N".
pub fn final_lines(
    app: &App,
    reason: CloseReason,
    width: usize,
    height: usize,
) -> Vec<Line<'static>> {
    let width = width.max(10);
    let view = app.view.as_ref();
    let me = view.map_or("você".to_owned(), |v| format!("{} (você)", v.nickname));
    let them = view
        .and_then(|v| v.peer_nickname.clone())
        .unwrap_or_else(|| "adversário".into());
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let good = Style::default()
        .fg(Color::Green)
        .add_modifier(Modifier::BOLD);
    let bad = Style::default().fg(Color::Red).add_modifier(Modifier::BOLD);

    let mut head: Vec<(String, Style)> = match reason {
        CloseReason::Finished(GameOutcome::Won) => {
            vec![(format!("Vencedor: {me} · Perdedor: {them}"), bold)]
        }
        CloseReason::Finished(GameOutcome::Lost) => {
            vec![(format!("Vencedor: {them} · Perdedor: {me}"), bold)]
        }
        _ => vec![(
            format!("{}.", capitalize(&text::close_reason(reason))),
            bold,
        )],
    };
    if reason == CloseReason::ReconnectFailed {
        head.push(("A conexão não voltou a tempo.".into(), Style::default()));
    }
    let mut items: Vec<Vec<String>> = Vec::new();
    match view.and_then(|v| v.verification.as_ref()) {
        Some(found) if found.is_empty() => head.push((
            "Frota do adversário consistente: todas as respostas conferem.".into(),
            good,
        )),
        Some(found) => {
            head.push((
                format!(
                    "Frota do adversário inconsistente, {} divergência(s):",
                    found.len()
                ),
                bad,
            ));
            for d in found {
                let mut wrapped = wrap_words(&text::discrepancy(d), width - 2).into_iter();
                let mut item = vec![format!("• {}", wrapped.next().unwrap_or_default())];
                item.extend(wrapped.map(|l| format!("  {l}")));
                items.push(item);
            }
        }
        None if matches!(reason, CloseReason::Finished(_)) => {
            head.push(("O adversário não revelou a frota.".into(), bad));
        }
        None => {}
    }

    let mut lines: Vec<Line<'static>> = head
        .into_iter()
        .flat_map(|(text, style)| {
            wrap_words(&text, width)
                .into_iter()
                .map(move |l| Line::from(l).style(style))
        })
        .collect();
    let footer = [
        Line::from(""),
        Line::from("Pressione qualquer tecla para sair.").style(bold),
    ];
    // Rows left for the mismatch list.
    let room = height.saturating_sub(lines.len() + footer.len());
    let total: usize = items.iter().map(Vec::len).sum();
    let mismatch = Style::default().fg(Color::Magenta);
    if total <= room {
        lines.extend(
            items
                .into_iter()
                .flatten()
                .map(|l| Line::from(l).style(mismatch)),
        );
    } else {
        // Whole items only, keeping one row for "... e mais N".
        let mut used = 0;
        let mut shown = 0;
        for item in &items {
            if used + item.len() + 1 > room {
                break;
            }
            used += item.len();
            shown += 1;
        }
        for item in &items[..shown] {
            lines.extend(item.iter().map(|l| Line::from(l.clone()).style(mismatch)));
        }
        if room > 0 {
            lines.push(Line::from(format!(
                "  ... e mais {} divergência(s)",
                items.len() - shown
            )));
        }
    }
    lines.extend(footer);
    lines
}

fn render_boards(frame: &mut Frame, app: &App, own: Rect, target: Rect) {
    let view = app.view.as_ref();
    let me = view.map_or("você", |v| v.nickname.as_str());
    let them = view
        .and_then(|v| v.peer_nickname.as_deref())
        .unwrap_or("aguardando...");
    let total = FLEET_COMPOSITION.len();
    let mine_afloat = view
        .and_then(|v| v.own.as_ref())
        .map_or(total, |o| o.ships_afloat());
    let theirs_afloat = view.map_or(total, |v| total - v.target.sunk().len());

    let (own_block, own_lines) = if app.placing() {
        let placement = &app.placement;
        let count = format!("{}/{total} navios", placement.placed().len());
        let block = pane(
            format!(" Sua frota ({me}) "),
            count,
            board::PLACEMENT_LEGEND,
        );
        let preview = placement.preview();
        (
            block,
            board::placement_lines(placement.placed(), preview.as_ref()),
        )
    } else {
        let block = pane(
            format!(" Sua frota ({me}) "),
            ships_afloat(mine_afloat),
            board::OWN_LEGEND,
        );
        (block, board::own_lines(view.and_then(|v| v.own.as_ref())))
    };
    render_board(frame, own_block, own_lines, own);

    let revealed = view.and_then(|v| v.peer_fleet.clone());
    let legend = if revealed.is_some() {
        board::REVEALED_LEGEND
    } else {
        board::TARGET_LEGEND
    };
    let target_block = pane(
        format!(" Adversário ({them}) "),
        ships_afloat(theirs_afloat),
        legend,
    );
    let target_lines = match view {
        Some(v) => {
            let mismatched = v
                .verification
                .iter()
                .flatten()
                .filter_map(|d| match d {
                    Discrepancy::WrongResult { shot, .. } => Some(shot.coord),
                    Discrepancy::InvalidFleet(_) => None,
                })
                .collect();
            let marks = board::TargetMarks {
                pending: v.pending_shot,
                // The cursor only matters when a shot can be fired.
                cursor: (v.phase == Phase::MinhaVez).then(|| app.cursor()),
                revealed: revealed.unwrap_or_default(),
                mismatched,
            };
            board::target_lines(&v.target, &marks)
        }
        None => board::target_lines(&TargetBoard::new().view(), &board::TargetMarks::default()),
    };
    render_board(frame, target_block, target_lines, target);
}

/// A board pane: the title on the left, ships still afloat on the right,
/// the legend in the bottom border.
fn pane(title: String, count: String, legend: &'static str) -> Block<'static> {
    Block::bordered()
        .title(title)
        .title_top(Line::from(format!(" {count} ")).right_aligned())
        .title_bottom(Line::from(legend).style(Style::default().fg(Color::DarkGray)))
}

/// What to place next, and whether the preview's position is valid.
fn placement_status(app: &App) -> (String, Style) {
    let placement = &app.placement;
    match placement.preview() {
        None => (
            " Frota completa: Enter confirma · Backspace desfaz o último navio".to_owned(),
            Style::default().fg(Color::Black).bg(Color::Green),
        ),
        Some(preview) => {
            let kind = preview.kind;
            let text = format!(
                " Posicione o {} ({}, {} casas) na {}",
                kind.name(),
                kind.code(),
                kind.size(),
                text::orientation_name(placement.orientation())
            );
            match preview.result {
                Ok(_) => (text, Style::default().fg(Color::Black).bg(Color::Gray)),
                Err(_) => (
                    format!("{text}: posição inválida"),
                    Style::default().fg(Color::White).bg(Color::Red),
                ),
            }
        }
    }
}

/// `6 navios`, `1 navio`, `nenhum navio`.
pub fn ships_afloat(n: usize) -> String {
    match n {
        0 => "nenhum navio".into(),
        1 => "1 navio".into(),
        n => format!("{n} navios"),
    }
}

/// Draws `lines` (a board) centred horizontally inside `block`.
fn render_board(frame: &mut Frame, block: Block, lines: Vec<Line>, area: Rect) {
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let pad = inner.width.saturating_sub(board::BOARD_WIDTH) / 2;
    let board_area = Rect {
        x: inner.x + pad,
        width: inner.width - pad,
        ..inner
    };
    frame.render_widget(Paragraph::new(lines), board_area);
}

/// One line saying what is going on and what the player can do.
pub fn status_line(app: &App, now: Instant) -> Paragraph<'static> {
    let normal = Style::default().fg(Color::Black).bg(Color::Gray);
    let (text, style) = if let Some(reason) = &app.ended {
        (
            format!(" {}", capitalize(&text::close_reason(*reason))),
            normal,
        )
    } else if app.quitting {
        (" Saindo do jogo...".to_owned(), normal)
    } else if app.placing() {
        placement_status(app)
    } else {
        match app.view.as_ref().map(|v| (v.phase, v.role)) {
            None | Some((Phase::Conectando, _)) => (" Conectando...".to_owned(), normal),
            Some((Phase::Posicionando, _)) => {
                let ready = app.view.as_ref().is_some_and(|v| v.fleet_placed);
                let text = if ready {
                    " Frota posicionada. Aguardando o adversário..."
                } else {
                    " Posicione a sua frota"
                };
                (text.to_owned(), normal)
            }
            Some((Phase::MinhaVez, _)) => (
                " Sua vez: digite uma casa (ex.: B7) ou use as setas e Enter".to_owned(),
                Style::default().fg(Color::Black).bg(Color::Green),
            ),
            Some((Phase::AguardandoResultado, _)) => {
                let shot = app.view.as_ref().and_then(|v| v.pending_shot);
                let text = match shot {
                    Some(coord) => format!(" Aguardando o resultado do tiro em {coord}..."),
                    None => " Aguardando o resultado...".to_owned(),
                };
                (text, normal)
            }
            Some((Phase::VezDoOutro, _)) => {
                let peer = app.view.as_ref().and_then(|v| v.peer_nickname.as_deref());
                let text = match peer {
                    Some(peer) => format!(" Vez de {peer}: aguarde o tiro"),
                    None => " Vez do adversário".to_owned(),
                };
                (text, Style::default().fg(Color::Black).bg(Color::Cyan))
            }
            Some((Phase::Pausado, _)) => {
                let left = app.reconnect_deadline.map_or(String::new(), |d| {
                    format!(" (restam {} s)", secs_left(d, now))
                });
                (
                    format!(" PAUSADO — reconectando{left}"),
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                )
            }
            Some((Phase::Fim, _)) => (" Fim de jogo. Conferindo as frotas...".to_owned(), normal),
            Some((Phase::Encerrado, _)) => (" Fim de jogo".to_owned(), normal),
        }
    };
    Paragraph::new(text).style(style)
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

fn render_log(frame: &mut Frame, app: &App, area: Rect) {
    let block = Block::bordered().title(" Mensagens ");
    let rows = block.inner(area).height as usize;
    // Newest at the bottom; only what fits.
    let start = app.log.len().saturating_sub(rows);
    let lines: Vec<Line> = app.log[start..]
        .iter()
        .map(|entry| {
            let color = match entry.tone {
                Tone::Info => Color::Reset,
                Tone::Good => Color::Green,
                Tone::Bad => Color::Red,
                Tone::Warn => Color::Yellow,
            };
            Line::from(vec![
                Span::styled(
                    format!("{} ", entry.time),
                    Style::default().fg(Color::DarkGray),
                ),
                Span::styled(entry.text.clone(), Style::default().fg(color)),
            ])
        })
        .collect();
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn render_input(frame: &mut Frame, app: &App, area: Rect) {
    let block = Block::bordered().title(" Comando (Esc para sair) ");
    let inner = block.inner(area);
    frame.render_widget(
        Paragraph::new(format!("> {}", app.input)).block(block),
        area,
    );
    if !app.session_done {
        let x = inner.x + 2 + app.input.chars().count() as u16;
        frame.set_cursor_position((x.min(inner.right().saturating_sub(1)), inner.y));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::app::Tone;
    use battleship_core::protocol::parse;
    use battleship_core::{Fleet, Game, Input, Orientation, Ship, ShipKind};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use std::time::Duration;

    fn screen(app: &App) -> String {
        let mut terminal = Terminal::new(TestBackend::new(80, 30)).unwrap();
        terminal.draw(|f| render(f, app)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    fn fleet() -> Fleet {
        use Orientation::{Horizontal as H, Vertical as V};
        use ShipKind::*;
        let ship = |k, s: &str, o| Ship::new(k, s.parse().unwrap(), o).unwrap();
        Fleet::new([
            ship(PA, "A1", H),
            ship(EN, "B1", H),
            ship(CR, "J8", H),
            ship(CR, "C4", V),
            ship(DE, "I1", V),
            ship(DE, "E6", V),
        ])
        .unwrap()
    }

    fn game_in(inputs: Vec<Input>) -> Game {
        let mut game = Game::new(Role::Host, "ana");
        for input in inputs {
            game.handle(input);
        }
        game
    }

    fn started() -> Vec<Input> {
        vec![
            Input::Connected,
            Input::Received(parse("OLA 1 beto").unwrap()),
            Input::PlaceFleet(fleet()),
            Input::Received(parse("PRONTO").unwrap()),
        ]
    }

    #[test]
    fn layout_has_boards_status_log_and_input() {
        let mut app = App::new();
        app.push(Tone::Info, "hello there");
        app.input = "B7".into();
        let text = screen(&app);
        for part in [
            "Sua frota (você)",
            "Adversário (aguardando...)",
            "Conectando...",
            "Mensagens",
            "hello there",
            "> B7",
        ] {
            assert!(text.contains(part), "{part:?} missing:\n{text}");
        }
    }

    #[test]
    fn pane_titles_use_the_nicknames() {
        let mut app = App::new();
        app.view = Some(game_in(started()).view());
        let text = screen(&app);
        assert!(text.contains("Sua frota (ana)"), "{text}");
        assert!(text.contains("Adversário (beto)"), "{text}");
        assert!(text.contains("Sua vez"), "{text}");
    }

    #[test]
    fn paused_status_shows_the_time_left() {
        let mut inputs = started();
        inputs.push(Input::ConnectionLost);
        let mut app = App::new();
        app.view = Some(game_in(inputs).view());
        let now = Instant::now();
        app.reconnect_deadline = Some(now + Duration::from_secs(25));
        let status = status_line(&app, now);
        let mut terminal = Terminal::new(TestBackend::new(80, 1)).unwrap();
        terminal
            .draw(|f| f.render_widget(status, f.area()))
            .unwrap();
        let line: String = (0..80)
            .map(|x| terminal.backend().buffer()[(x, 0)].symbol().to_owned())
            .collect();
        assert!(
            line.contains(" PAUSADO — reconectando (restam 25 s)"),
            "{line}"
        );
    }

    #[test]
    fn the_log_shows_the_newest_lines() {
        let mut app = App::new();
        for i in 0..100 {
            app.push(Tone::Info, format!("message number {i}"));
        }
        let text = screen(&app);
        assert!(text.contains("message number 99"));
        assert!(!text.contains("message number 0 "));
    }

    #[test]
    fn game_over_status() {
        let mut app = App::new();
        app.ended = Some(battleship_core::CloseReason::Finished(
            battleship_core::GameOutcome::Won,
        ));
        assert!(screen(&app).contains(" Fim de jogo, você venceu"));
    }

    #[test]
    fn boards_are_drawn_with_labels_and_counts() {
        let mut inputs = started();
        // The guest's first shot hits my CR at C4; I miss at B7.
        inputs.push(Input::Shoot("B7".parse().unwrap()));
        inputs.push(Input::Received(parse("RESULTADO 1 AGUA").unwrap()));
        inputs.push(Input::Received(parse("TIRO 1 C4").unwrap()));
        let mut app = App::new();
        app.view = Some(game_in(inputs).view());
        let text = screen(&app);
        // Column numbers and row letters on both boards.
        assert_eq!(
            text.matches("1  2  3  4  5  6  7  8  9 10").count(),
            2,
            "{text}"
        );
        let row_c = text.lines().find(|l| l.contains(" C ")).unwrap();
        assert_eq!(row_c.matches(" C ").count(), 2, "{row_c}");
        // My CR at C4 is hit; my miss at B7 shows on the target board.
        assert!(row_c.contains(board::HIT), "{row_c}");
        let row_b = text.lines().find(|l| l.contains(" B ")).unwrap();
        assert!(row_b.contains(board::MISS), "{row_b}");
        assert!(text.contains("6 navios"), "{text}");
        assert!(text.contains("navio ✕ atingido"), "legend: {text}");
        assert!(text.contains("Sua vez"), "{text}");
    }

    #[test]
    fn status_names_the_opponent_and_the_pending_shot() {
        let mut app = App::new();
        let mut inputs = started();
        inputs.push(Input::Shoot("B7".parse().unwrap()));
        app.view = Some(game_in(inputs.clone()).view());
        let text = screen(&app);
        assert!(
            text.contains("Aguardando o resultado do tiro em B7..."),
            "{text}"
        );
        // The unanswered shot is marked on the target board (row B).
        let row_b = text.lines().find(|l| l.contains(" B ")).unwrap();
        assert!(row_b.contains(board::PENDING), "{row_b}");

        inputs.push(Input::Received(parse("RESULTADO 1 AGUA").unwrap()));
        app.view = Some(game_in(inputs).view());
        let text = screen(&app);
        assert!(text.contains("Vez de beto: aguarde o tiro"), "{text}");
        let row_b = text.lines().find(|l| l.contains(" B ")).unwrap();
        assert!(!row_b.contains(board::PENDING), "{row_b}");
    }

    #[test]
    fn ship_counts_read_well() {
        assert_eq!(ships_afloat(6), "6 navios");
        assert_eq!(ships_afloat(1), "1 navio");
        assert_eq!(ships_afloat(0), "nenhum navio");
    }

    /// Whether the square at (row, col) of the target board is drawn
    /// highlighted, on an 80x30 screen.
    fn target_square_reversed(app: &App, row: u16, col: u16) -> bool {
        let mut terminal = Terminal::new(TestBackend::new(80, 30)).unwrap();
        terminal.draw(|f| render(f, app)).unwrap();
        // Target pane starts at x=40; border 1, centring pad 2, row label 3.
        let x = 40 + 1 + 2 + 3 + 3 * col + 2;
        // Border 1, column numbers 1.
        let y = 1 + 1 + row;
        terminal.backend().buffer()[(x, y)]
            .modifier
            .contains(ratatui::style::Modifier::REVERSED)
    }

    #[test]
    fn the_cursor_shows_on_the_target_board_only_on_my_turn() {
        let mut app = App::new();
        app.cursor = (2, 1); // C2
        app.view = Some(game_in(started()).view());
        assert!(
            target_square_reversed(&app, 2, 1),
            "C2 highlighted on my turn"
        );
        assert!(!target_square_reversed(&app, 2, 2));

        let mut inputs = started();
        inputs.push(Input::Shoot("B7".parse().unwrap()));
        app.view = Some(game_in(inputs).view());
        assert!(!target_square_reversed(&app, 2, 1), "hidden while waiting");
    }

    // ── Pause banner and final message ─────────────────────────────────────

    fn paused_app(role: Role) -> App {
        let mut game = Game::new(role, "ana");
        for input in started() {
            game.handle(input);
        }
        game.handle(Input::ConnectionLost);
        let mut app = App::new();
        app.view = Some(game.view());
        app.reconnect_deadline = Some(Instant::now() + Duration::from_secs(25));
        app
    }

    #[test]
    fn pause_banner_shows_over_the_boards_with_the_time_left() {
        let text = screen(&paused_app(Role::Host));
        assert!(text.contains("PAUSADO — reconectando"), "{text}");
        assert!(text.contains("Conexão perdida. Restam 25 s."), "{text}");
        assert!(
            text.contains("Aguardando o adversário se conectar de novo."),
            "{text}"
        );
        // The banner sits in the board area (the first 13 rows).
        let row = text
            .lines()
            .position(|l| l.contains("PAUSADO — reconectando"))
            .unwrap();
        assert!(row < BOARD_HEIGHT as usize, "row {row}");
        let guest = screen(&paused_app(Role::Guest));
        assert!(
            guest.contains("Tentando conectar de novo ao anfitrião."),
            "{guest}"
        );
    }

    #[test]
    fn no_banner_when_not_paused() {
        let mut app = App::new();
        app.view = Some(game_in(started()).view());
        assert!(!screen(&app).contains("PAUSADO"));
    }

    #[test]
    fn the_countdown_rounds_up() {
        let now = Instant::now();
        assert_eq!(secs_left(now + Duration::from_millis(30_000), now), 30);
        assert_eq!(secs_left(now + Duration::from_millis(29_001), now), 30);
        assert_eq!(secs_left(now + Duration::from_millis(400), now), 1);
        assert_eq!(secs_left(now, now), 0);
        assert_eq!(
            secs_left(now, now + Duration::from_secs(1)),
            0,
            "past the deadline"
        );
    }

    #[test]
    fn abandoned_game_shows_a_final_message() {
        let mut app = paused_app(Role::Guest);
        app.on_session_event(battleship_net::session::SessionEvent::Game(
            battleship_core::UiEvent::Closed {
                reason: CloseReason::ReconnectFailed,
            },
        ));
        // Until the session thread is done the panel waits (the banner goes).
        assert!(!screen(&app).contains("PAUSADO — reconectando"));
        assert!(!screen(&app).contains("Jogo abandonado"));
        app.on_session_ended();
        let text = screen(&app);
        for part in [
            "Jogo abandonado",
            "Não foi possível restabelecer a conexão, jogo abandonado.",
            "A conexão não voltou a tempo.",
            "Pressione qualquer tecla para sair.",
        ] {
            assert!(text.contains(part), "{part:?} missing:\n{text}");
        }
    }

    /// A host that won with its first shot and got this FROTA back.
    fn finished(frota: &str) -> App {
        let mut game = game_in(started());
        game.handle(Input::Shoot("B7".parse().unwrap()));
        game.handle(Input::Received(
            parse("RESULTADO 1 AFUNDOU DE FIM").unwrap(),
        ));
        game.handle(Input::Received(parse(frota).unwrap()));
        let mut app = App::new();
        app.view = Some(game.view());
        app.ended = Some(CloseReason::Finished(GameOutcome::Won));
        app.session_done = true;
        app
    }

    #[test]
    fn end_screen_names_the_winner_and_the_loser() {
        let text = screen(&finished("FROTA DE:B7:H"));
        assert!(text.contains("Vitória!"), "{text}");
        assert!(
            text.contains("Vencedor: ana (você) · Perdedor: beto"),
            "{text}"
        );

        let mut lost = finished("FROTA DE:B7:H");
        lost.ended = Some(CloseReason::Finished(GameOutcome::Lost));
        let text = screen(&lost);
        assert!(text.contains("Derrota"), "{text}");
        assert!(
            text.contains("Vencedor: beto · Perdedor: ana (você)"),
            "{text}"
        );
    }

    #[test]
    fn end_screen_shows_the_revealed_fleet_on_the_target_board() {
        // The DE at B7-B8: B7 got AFUNDOU before B8 was hit, so B7 is a
        // mismatch and B8 shows the revealed, never-shot square.
        let text = screen(&finished("FROTA DE:B7:H"));
        let row_b = text.lines().find(|l| l.contains(" B ")).unwrap();
        let target_half: String = row_b.chars().skip(40).collect();
        assert!(target_half.contains(board::MISMATCH), "{row_b}");
        assert!(target_half.contains(board::SHIP), "{row_b}");
        assert!(text.contains("■ revelado ! diverge"), "legend:\n{text}");
    }

    #[test]
    fn end_screen_lists_the_mismatches() {
        let text = screen(&finished("FROTA DE:B7:H"));
        assert!(
            text.contains("Frota do adversário inconsistente, 2 divergência(s):"),
            "{text}"
        );
        assert!(
            text.contains("• frota revelada inválida: frota incompleta"),
            "{text}"
        );
        assert!(
            text.contains("• tiro 1: respondeu AFUNDOU DE FIM em B7"),
            "{text}"
        );
        assert!(
            text.contains("Pressione qualquer tecla para sair."),
            "{text}"
        );
    }

    #[test]
    fn end_screen_reports_a_consistent_fleet() {
        // Only the check result matters for this text: no mismatches.
        let mut app = finished("FROTA DE:B7:H");
        if let Some(view) = app.view.as_mut() {
            view.verification = Some(vec![]);
        }
        let text = screen(&app);
        assert!(
            text.contains("Frota do adversário consistente: todas as respostas conferem."),
            "{text}"
        );
    }

    #[test]
    fn a_long_mismatch_list_is_cut_to_fit() {
        let app = finished("FROTA DE:B7:H");
        let mut view = app.view.clone().unwrap();
        let one = view.verification.as_ref().unwrap()[1].clone();
        view.verification = Some(vec![one; 20]);
        let mut app = app;
        app.view = Some(view);
        let lines = final_lines(&app, CloseReason::Finished(GameOutcome::Won), 76, 11);
        let text: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        assert_eq!(text.len(), 11, "{text:#?}");
        assert!(text.iter().any(|l| l.contains("... e mais")), "{text:#?}");
        assert_eq!(text.last().unwrap(), "Pressione qualquer tecla para sair.");
        let shown = text.iter().filter(|l| l.starts_with("• ")).count();
        let more = text.iter().find(|l| l.contains("... e mais")).unwrap();
        assert!(
            more.contains(&format!("{} divergência(s)", 20 - shown)),
            "{more}"
        );
    }

    #[test]
    fn overlay_text_wraps_by_words() {
        assert_eq!(wrap_words("a bb ccc dddd", 6), ["a bb", "ccc", "dddd"]);
        assert_eq!(wrap_words("palavragrande x", 4), ["palavragrande", "x"]);
        assert_eq!(wrap_words("", 10), [""]);
        assert_eq!(
            wrap_words("água é ótimo", 8),
            ["água é", "ótimo"],
            "counts characters"
        );
    }

    // ── Placement screen ───────────────────────────────────────────────────

    fn placing_app() -> App {
        let mut game = Game::new(Role::Host, "ana");
        game.handle(Input::Connected);
        game.handle(Input::Received(parse("OLA 1 beto").unwrap()));
        let mut app = App::new();
        app.view = Some(game.view());
        app
    }

    /// The colour of the own board's square (row, col), on an 80x30 screen.
    fn own_square_fg(app: &App, row: u16, col: u16) -> (String, Color) {
        let mut terminal = Terminal::new(TestBackend::new(80, 30)).unwrap();
        terminal.draw(|f| render(f, app)).unwrap();
        // Own pane starts at x=0; border 1, centring pad 2, row label 3.
        let cell = &terminal.backend().buffer()[(1 + 2 + 3 + 3 * col + 2, 2 + row)];
        (cell.symbol().to_owned(), cell.fg)
    }

    #[test]
    fn the_preview_is_green_when_valid_and_red_when_not() {
        let mut app = placing_app();
        let (symbol, color) = own_square_fg(&app, 0, 0);
        assert_eq!((symbol.as_str(), color), (board::SHIP, Color::Green));
        assert!(screen(&app).contains("Posicione o porta-aviões (PA, 5 casas) na horizontal"));

        app.placement.move_cursor(0, 7); // A8: off the board
        let (_, color) = own_square_fg(&app, 0, 7);
        assert_eq!(color, Color::Red);
        assert!(screen(&app).contains("na horizontal: posição inválida"));
    }

    #[test]
    fn placed_ships_and_progress_are_shown() {
        let mut app = placing_app();
        app.placement
            .place(
                "A1".parse().unwrap(),
                battleship_core::Orientation::Horizontal,
            )
            .unwrap()
            .unwrap();
        app.placement.move_cursor(2, 0); // C1
        let (symbol, color) = own_square_fg(&app, 0, 4);
        assert_eq!(
            (symbol.as_str(), color),
            (board::SHIP, Color::White),
            "placed PA"
        );
        let (_, color) = own_square_fg(&app, 2, 0);
        assert_eq!(color, Color::Green, "EN preview at C1");
        let text = screen(&app);
        assert!(text.contains("1/6 navios"), "{text}");
        assert!(text.contains("setas movem · R gira"), "{text}");
        assert!(
            text.contains("Posicione o encouraçado (EN, 4 casas)"),
            "{text}"
        );
    }

    #[test]
    fn complete_fleet_asks_for_confirmation() {
        let mut app = placing_app();
        for row in 0..6 {
            let start = battleship_core::Coord::new(row, 0).unwrap();
            app.placement
                .place(start, battleship_core::Orientation::Horizontal)
                .unwrap()
                .unwrap();
        }
        let text = screen(&app);
        assert!(text.contains("Frota completa: Enter confirma"), "{text}");
        assert!(text.contains("6/6 navios"), "{text}");
    }
}
