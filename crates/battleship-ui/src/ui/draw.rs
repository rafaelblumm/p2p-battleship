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
use battleship_core::{Phase, Role, TargetBoard};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};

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

    render_boards(frame, app, own, target);
    frame.render_widget(status_line(app, Instant::now()), status);
    render_log(frame, app, log);
    render_input(frame, app, input);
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

    let own_block = pane(
        format!(" Sua frota ({me}) "),
        mine_afloat,
        board::OWN_LEGEND,
    );
    let own_lines = board::own_lines(view.and_then(|v| v.own.as_ref()));
    render_board(frame, own_block, own_lines, own);

    let target_block = pane(
        format!(" Adversário ({them}) "),
        theirs_afloat,
        board::TARGET_LEGEND,
    );
    let target_lines = match view {
        Some(v) => {
            // The cursor only matters when a shot can be fired.
            let cursor = (v.phase == Phase::MinhaVez).then(|| app.cursor());
            board::target_lines(&v.target, v.pending_shot, cursor)
        }
        None => board::target_lines(&TargetBoard::new().view(), None, None),
    };
    render_board(frame, target_block, target_lines, target);
}

/// A board pane: the title on the left, ships still afloat on the right,
/// the legend in the bottom border.
fn pane(title: String, afloat: usize, legend: &'static str) -> Block<'static> {
    Block::bordered()
        .title(title)
        .title_top(Line::from(format!(" {} ", ships_afloat(afloat))).right_aligned())
        .title_bottom(Line::from(legend).style(Style::default().fg(Color::DarkGray)))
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
            Some((Phase::Pausado, role)) => {
                let left = app
                    .reconnect_deadline
                    .map(|d| d.saturating_duration_since(now).as_secs())
                    .map_or(String::new(), |s| format!(" (restam {s} s)"));
                let who = if role == Role::Host {
                    "aguardando o adversário"
                } else {
                    "reconectando"
                };
                (
                    format!(" PAUSADO: conexão perdida, {who}{left}"),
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
            line.contains("PAUSADO") && line.contains("restam 25 s"),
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
}
