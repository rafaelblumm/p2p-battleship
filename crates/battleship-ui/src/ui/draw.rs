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

use battleship_core::{Phase, Role};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};

use super::app::{App, Tone};
use super::text;

/// Height of a board pane: 10 rows, a header row and the borders.
pub const BOARD_HEIGHT: u16 = 13;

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
    let me = app.view.as_ref().map_or("você", |v| v.nickname.as_str());
    let them = app
        .view
        .as_ref()
        .and_then(|v| v.peer_nickname.as_deref())
        .unwrap_or("aguardando...");
    frame.render_widget(Block::bordered().title(format!(" Sua frota ({me}) ")), own);
    frame.render_widget(
        Block::bordered().title(format!(" Adversário ({them}) ")),
        target,
    );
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
                " Sua vez: digite uma casa e pressione Enter".to_owned(),
                Style::default().fg(Color::Black).bg(Color::Green),
            ),
            Some((Phase::AguardandoResultado, _)) => {
                (" Aguardando o resultado...".to_owned(), normal)
            }
            Some((Phase::VezDoOutro, _)) => (" Vez do adversário".to_owned(), normal),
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
}
