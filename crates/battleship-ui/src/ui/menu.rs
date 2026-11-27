//! The welcome menu, shown when the program starts without `--escutar` or
//! `--conectar`.
//!
//! ```text
//! ┌──────────────────── Batalha naval P2P ─────────────────────┐
//! │Bem-vindo! Digite o seu apelido e escolha como jogar:       │
//! │                                                            │
//! │  Apelido:      ana_                                        │
//! │                                                            │
//! │  [ Conectar ]  Endereço: 192.168.0.10 5000                 │
//! │                ex.: 192.168.0.10 5000                      │
//! │                                                            │
//! │  [ Host ]      Espera o adversário na porta 5000           │
//! │                                                            │
//! │↑/↓ ou Tab: escolher · Enter: confirmar · Esc: sair         │
//! └────────────────────────────────────────────────────────────┘
//! ```
//!
//! The ASCII art of [`home_art.txt`](home_art.txt) goes above the box when
//! the terminal is tall enough, beside it when it is wide enough, and is
//! left out otherwise.
//!
//! The nickname is checked with the same rules as `--apelido` before
//! anything starts (spaces at either end are dropped). Choosing starts the connection in a background thread (accepting on
//! [`DEFAULT_PORT`], or connecting to the typed address) so the screen stays
//! responsive; Esc cancels and returns to the choice. An error is shown in
//! the menu and the player can try again.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

use battleship_core::Role;
use battleship_net::connection::{self, Connection, Host};
use battleship_net::logging;
use battleship_net::session::Reconnect;
use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};

use super::terminal::Tui;
use super::{POLL, text};
use crate::cli::{DEFAULT_PORT, MAX_NICKNAME_CHARS, lookup, parse_nickname, parse_port};

/// Longest address the entry field accepts.
const MAX_ADDRESS: usize = 64;
/// How long a connection attempt from the menu may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How the accept thread slices its wait, to notice a cancel.
const ACCEPT_SLICE: Duration = Duration::from_millis(200);

/// What the menu leads to: a connection, ready for a session.
pub struct Start {
    pub role: Role,
    pub conn: Connection,
    pub reconnect: Reconnect,
}

/// The rows that can be selected, top to bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    /// The nickname entry field.
    Name,
    Connect,
    Host,
}

impl Item {
    const ORDER: [Item; 3] = [Item::Name, Item::Connect, Item::Host];

    /// The row `step` places down (negative: up), wrapping around.
    fn moved(self, step: isize) -> Item {
        let at = Self::ORDER.iter().position(|&i| i == self).expect("listed");
        let len = Self::ORDER.len() as isize;
        Self::ORDER[(at as isize + step).rem_euclid(len) as usize]
    }
}

/// What the menu is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Choosing,
    /// Waiting for the opponent on this port.
    Hosting {
        port: u16,
    },
    /// Connecting to the typed address.
    Connecting {
        target: String,
    },
}

/// What a key asks the menu loop to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Nothing,
    Quit,
    /// Stop waiting and go back to choosing.
    Cancel,
    /// Wait for the opponent, playing as `nickname`.
    Host {
        nickname: String,
    },
    /// Connect to this host and port, playing as `nickname`.
    Connect {
        nickname: String,
        host: String,
        port: u16,
    },
}

#[derive(Debug)]
pub struct Menu {
    /// The "Apelido" entry field.
    pub name: String,
    pub selected: Item,
    /// The "Conectar" entry field.
    pub address: String,
    pub phase: Phase,
    /// The last error (or notice), shown under the choices.
    pub message: Option<String>,
}

impl Menu {
    /// `nickname` (from `--apelido`, if given) fills the name field; the
    /// cursor starts on the first thing still to fill in.
    pub fn new(nickname: Option<&str>) -> Self {
        let name = nickname.unwrap_or_default().to_owned();
        let selected = if name.is_empty() {
            Item::Name
        } else {
            Item::Connect
        };
        Self {
            name,
            selected,
            address: String::new(),
            phase: Phase::Choosing,
            message: None,
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Action {
        if key.kind != KeyEventKind::Press {
            return Action::Nothing;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            return Action::Quit;
        }
        if self.phase != Phase::Choosing {
            return match key.code {
                KeyCode::Esc => Action::Cancel,
                _ => Action::Nothing,
            };
        }
        match key.code {
            KeyCode::Esc => Action::Quit,
            KeyCode::Down | KeyCode::Tab => {
                self.selected = self.selected.moved(1);
                Action::Nothing
            }
            KeyCode::Up | KeyCode::BackTab => {
                self.selected = self.selected.moved(-1);
                Action::Nothing
            }
            KeyCode::Char(c) if !ctrl => {
                self.field().push(c);
                self.cap_fields();
                Action::Nothing
            }
            KeyCode::Backspace => {
                self.field().pop();
                Action::Nothing
            }
            KeyCode::Enter => self.confirm(),
            _ => Action::Nothing,
        }
    }

    /// The field typing goes to: the name while it is selected, otherwise
    /// the address (selecting "Conectar").
    fn field(&mut self) -> &mut String {
        if self.selected == Item::Name {
            &mut self.name
        } else {
            self.selected = Item::Connect;
            &mut self.address
        }
    }

    fn cap_fields(&mut self) {
        let cap = |text: &mut String, max: usize| {
            if let Some((at, _)) = text.char_indices().nth(max) {
                text.truncate(at);
            }
        };
        cap(&mut self.name, MAX_NICKNAME_CHARS);
        cap(&mut self.address, MAX_ADDRESS);
    }

    /// Enter: on the name, move on to "Conectar"; on a button, check the
    /// name (and the address) and start.
    fn confirm(&mut self) -> Action {
        let nickname = match self.nickname() {
            Ok(nickname) => nickname,
            Err(message) => {
                self.message = Some(message);
                self.selected = Item::Name;
                return Action::Nothing;
            }
        };
        match self.selected {
            Item::Name => {
                self.message = None;
                self.selected = Item::Connect;
                Action::Nothing
            }
            Item::Host => Action::Host { nickname },
            Item::Connect => match parse_target(&self.address) {
                Ok((host, port)) => Action::Connect {
                    nickname,
                    host,
                    port,
                },
                Err(message) => {
                    self.message = Some(message);
                    Action::Nothing
                }
            },
        }
    }

    /// The name field as a nickname, or why it cannot be one.
    pub fn nickname(&self) -> Result<String, String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("Digite o seu apelido.".into());
        }
        parse_nickname(name).map_err(|e| format!("Apelido inválido: {e}."))
    }

    /// The attempt failed: show why and let the player choose again.
    pub fn fail(&mut self, message: String) {
        self.phase = Phase::Choosing;
        self.message = Some(message);
    }
}

/// The "Conectar" field: `IP PORTA`, `IP:PORTA`, `[IPv6]:PORTA`, or just
/// `IP` (port [`DEFAULT_PORT`]). Host names are accepted too; they are
/// looked up when connecting.
pub fn parse_target(text: &str) -> Result<(String, u16), String> {
    let bad_port = |port: &str, e: String| format!("porta inválida '{port}': {e}");
    let fields: Vec<&str> = text.split_whitespace().collect();
    match fields[..] {
        [] => Err("Digite o endereço do anfitrião, por exemplo: 192.168.0.10 5000.".into()),
        [host, port] => {
            let port = parse_port(port).map_err(|e| bad_port(port, e))?;
            Ok((host.to_owned(), port))
        }
        [single] => {
            if let Ok(addr) = single.parse::<std::net::SocketAddr>() {
                return Ok((addr.ip().to_string(), addr.port()));
            }
            // host:port, but not a bare IPv6 address (several ':').
            match single.rsplit_once(':') {
                Some((host, port)) if !host.contains(':') && !host.is_empty() => {
                    let port = parse_port(port).map_err(|e| bad_port(port, e))?;
                    Ok((host.to_owned(), port))
                }
                _ => Ok((single.to_owned(), DEFAULT_PORT)),
            }
        }
        _ => Err("Endereço inválido: use IP PORTA, por exemplo: 192.168.0.10 5000.".into()),
    }
}

/// An attempt running in the background.
struct Pending {
    result: Receiver<Result<Start, String>>,
    cancel: Arc<AtomicBool>,
    /// The nickname chosen with it.
    nickname: String,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Shows the menu until a connection is made (`Some`, with the nickname
/// typed) or the player leaves (`None`). `nickname` prefills the name field.
/// Logging starts with the first attempt, named after its role.
pub fn run(
    tui: &mut Tui,
    nickname: Option<&str>,
    log: Option<&Path>,
) -> std::io::Result<Option<(Start, String)>> {
    let mut menu = Menu::new(nickname);
    let mut pending: Option<Pending> = None;
    let mut logging_started = false;
    loop {
        if let Some(p) = &pending {
            match p.result.try_recv() {
                Ok(Ok(start)) => return Ok(Some((start, p.nickname.clone()))),
                Ok(Err(message)) => {
                    pending = None;
                    menu.fail(message);
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    pending = None;
                    menu.fail("A tentativa de conexão falhou.".into());
                }
            }
        }
        tui.terminal.draw(|frame| render(frame, &menu))?;
        if !event::poll(POLL)? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        match menu.on_key(key) {
            Action::Nothing => {}
            Action::Quit => return Ok(None),
            Action::Cancel => {
                pending = None;
                menu.phase = Phase::Choosing;
                menu.message = Some("Cancelado.".into());
            }
            Action::Host { nickname } => {
                if start_logging(&mut logging_started, Role::Host, log, &mut menu) {
                    menu.message = None;
                    menu.phase = Phase::Hosting { port: DEFAULT_PORT };
                    pending = Some(spawn_host(DEFAULT_PORT, nickname));
                }
            }
            Action::Connect {
                nickname,
                host,
                port,
            } => {
                if start_logging(&mut logging_started, Role::Guest, log, &mut menu) {
                    menu.message = None;
                    menu.phase = Phase::Connecting {
                        target: format!("{host} {port}"),
                    };
                    pending = Some(spawn_connect(host, port, nickname));
                }
            }
        }
    }
}

/// Opens the log file on the first attempt. The file is named after that
/// first role even if the player later picks the other one.
fn start_logging(started: &mut bool, role: Role, log: Option<&Path>, menu: &mut Menu) -> bool {
    if *started {
        return true;
    }
    match logging::init(role, log) {
        Ok(path) => {
            log::info!("menu: chose {role}, log at {}", path.display());
            *started = true;
            true
        }
        Err(e) => {
            menu.message = Some(format!("Não foi possível abrir o arquivo de log: {e}"));
            false
        }
    }
}

fn spawn_host(port: u16, nickname: String) -> Pending {
    let (tx, result) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    thread::spawn(move || {
        let host = match Host::bind(port) {
            Ok(host) => host,
            Err(e) => {
                let _ = tx.send(Err(format!(
                    "Não foi possível escutar na porta {port}: {}.",
                    text::io_error(&e)
                )));
                return;
            }
        };
        while !stop.load(Ordering::Relaxed) {
            match host.accept_timeout(ACCEPT_SLICE) {
                Ok(Some(conn)) => {
                    let start = Start {
                        role: Role::Host,
                        conn,
                        reconnect: Reconnect::Listen(host),
                    };
                    let _ = tx.send(Ok(start));
                    return;
                }
                Ok(None) => {}
                Err(e) => {
                    let _ = tx.send(Err(format!(
                        "Falha ao aceitar a conexão: {}.",
                        text::io_error(&e)
                    )));
                    return;
                }
            }
        }
        log::info!("menu: stopped waiting on port {port}");
    });
    Pending {
        result,
        cancel,
        nickname,
    }
}

fn spawn_connect(host: String, port: u16, nickname: String) -> Pending {
    let (tx, result) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    thread::spawn(move || {
        let outcome = match lookup(&host, port) {
            None => Err(format!("Não foi possível encontrar o endereço '{host}'.")),
            Some(addr) => match connection::connect_timeout(addr, CONNECT_TIMEOUT) {
                Ok(conn) => Ok(Start {
                    role: Role::Guest,
                    conn,
                    reconnect: Reconnect::Dial(addr),
                }),
                Err(e) => Err(format!(
                    "Não foi possível conectar a {addr}: {}.",
                    text::io_error(&e)
                )),
            },
        };
        // A cancelled attempt that connects anyway just drops the socket.
        if !stop.load(Ordering::Relaxed) {
            let _ = tx.send(outcome);
        }
    });
    Pending {
        result,
        cancel,
        nickname,
    }
}

/// Where the entry fields start inside the menu box (column, row).
const NAME_COLUMN: u16 = 16;
const NAME_ROW: u16 = 2;
const ADDRESS_COLUMN: u16 = 26;
const ADDRESS_ROW: u16 = 4;

/// The home screen picture.
const ART: &str = include_str!("home_art.txt");
/// Size of the menu box.
const BOX_WIDTH: u16 = 64;
const BOX_HEIGHT: u16 = 14;

fn art_lines() -> impl Iterator<Item = &'static str> {
    ART.lines()
}

/// Width and height of the art, in cells.
pub fn art_size() -> (u16, u16) {
    let width = art_lines().map(|l| l.chars().count()).max().unwrap_or(0);
    (width as u16, art_lines().count() as u16)
}

/// Where the art (if it fits) and the menu box go on a screen of `area`.
pub fn layout(area: Rect) -> (Option<Rect>, Rect) {
    let (art_w, art_h) = art_size();
    let centred = |width: u16, height: u16| Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width: width.min(area.width),
        height: height.min(area.height),
    };
    let wide_enough = area.width >= art_w.max(BOX_WIDTH);
    if wide_enough && area.height >= art_h + BOX_HEIGHT {
        // Stacked: art on top, a blank line between if there is room.
        let gap = u16::from(area.height > art_h + BOX_HEIGHT);
        let group = centred(art_w.max(BOX_WIDTH), art_h + gap + BOX_HEIGHT);
        let art = Rect {
            x: area.x + (area.width - art_w) / 2,
            y: group.y,
            width: art_w,
            height: art_h,
        };
        let boxed = Rect {
            x: area.x + (area.width - BOX_WIDTH) / 2,
            y: group.y + art_h + gap,
            width: BOX_WIDTH,
            height: BOX_HEIGHT,
        };
        return (Some(art), boxed);
    }
    let gap = 2;
    if area.width >= art_w + gap + BOX_WIDTH && area.height >= art_h.max(BOX_HEIGHT) {
        // Side by side, both centred vertically.
        let group = centred(art_w + gap + BOX_WIDTH, art_h.max(BOX_HEIGHT));
        let art = Rect {
            x: group.x,
            y: area.y + (area.height - art_h) / 2,
            width: art_w,
            height: art_h,
        };
        let boxed = Rect {
            x: group.x + art_w + gap,
            y: area.y + (area.height - BOX_HEIGHT) / 2,
            width: BOX_WIDTH,
            height: BOX_HEIGHT,
        };
        return (Some(art), boxed);
    }
    (None, centred(BOX_WIDTH, BOX_HEIGHT))
}

/// The art, waves in blue and the rest in grey.
fn render_art(frame: &mut Frame, area: Rect) {
    let sea = Style::default().fg(Color::Blue);
    let rest = Style::default().fg(Color::Gray);
    let lines: Vec<Line> = art_lines()
        .map(|line| {
            let mut spans = Vec::new();
            let mut run = String::new();
            let mut in_sea = false;
            for c in line.chars() {
                if (c == '~') != in_sea && !run.is_empty() {
                    spans.push(Span::styled(
                        std::mem::take(&mut run),
                        if in_sea { sea } else { rest },
                    ));
                }
                in_sea = c == '~';
                run.push(c);
            }
            spans.push(Span::styled(run, if in_sea { sea } else { rest }));
            Line::from(spans)
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
}

pub fn render(frame: &mut Frame, menu: &Menu) {
    let (art, area) = layout(frame.area());
    if let Some(art) = art {
        render_art(frame, art);
    }
    let block = Block::bordered().title(
        Line::from(" Batalha naval P2P ")
            .style(Style::default().add_modifier(Modifier::BOLD))
            .centered(),
    );
    let inner = block.inner(area);
    frame.render_widget(Clear, area);

    let choosing = menu.phase == Phase::Choosing;
    let button = |label: &'static str, item: Item| {
        let style = if choosing && menu.selected == item {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().add_modifier(Modifier::BOLD)
        };
        Span::styled(label, style)
    };
    let field_style = Style::default().add_modifier(Modifier::UNDERLINED);
    let hint = Style::default().fg(Color::DarkGray);
    let mut lines = vec![
        Line::from("Bem-vindo! Digite o seu apelido e escolha como jogar:"),
        Line::from(""),
        Line::from(vec![
            Span::raw("  "),
            button("Apelido:", Item::Name),
            Span::raw("      "),
            Span::styled(
                format!("{:<width$}", menu.name, width = MAX_NICKNAME_CHARS),
                field_style,
            ),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::raw("  "),
            button("[ Conectar ]", Item::Connect),
            Span::raw("  Endereço: "),
            Span::styled(format!("{:<24}", menu.address), field_style),
        ]),
        Line::from(Span::styled("                ex.: 192.168.0.10 5000", hint)),
        Line::from(""),
        Line::from(vec![
            Span::raw("  "),
            button("[ Host ]", Item::Host),
            Span::raw(format!("      Espera o adversário na porta {DEFAULT_PORT}")),
        ]),
        Line::from(""),
    ];
    let status = match &menu.phase {
        Phase::Choosing => None,
        Phase::Hosting { port } => Some(format!(
            "Aguardando o adversário na porta {port}... (Esc cancela)"
        )),
        Phase::Connecting { target } => Some(format!("Conectando a {target}... (Esc cancela)")),
    };
    match (status, &menu.message) {
        (Some(status), _) => lines.push(
            Line::from(status).style(
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
        ),
        (None, Some(message)) => {
            lines.push(Line::from(message.clone()).style(Style::default().fg(Color::Red)))
        }
        (None, None) => lines.push(Line::from("")),
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "↑/↓ ou Tab: escolher · Enter: confirmar · Esc: sair",
        hint,
    )));
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(ratatui::widgets::Wrap { trim: false }),
        area,
    );
    // The text cursor sits at the end of the selected field.
    let field = match menu.selected {
        Item::Name => Some((NAME_COLUMN, NAME_ROW, &menu.name)),
        Item::Connect => Some((ADDRESS_COLUMN, ADDRESS_ROW, &menu.address)),
        Item::Host => None,
    };
    if let (true, Some((column, row, text))) = (choosing, field) {
        let x = inner.x + column + text.chars().count() as u16;
        let y = inner.y + row;
        if x < inner.right() && y < inner.bottom() {
            frame.set_cursor_position((x, y));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn type_text(menu: &mut Menu, text: &str) {
        for c in text.chars() {
            assert_eq!(menu.on_key(key(KeyCode::Char(c))), Action::Nothing);
        }
    }

    fn screen(menu: &Menu) -> String {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| render(f, menu)).unwrap();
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

    #[test]
    fn typing_an_address_and_connecting() {
        let mut menu = Menu::new(Some("ana"));
        type_text(&mut menu, "192.168.0.10 5001");
        assert_eq!(menu.address, "192.168.0.10 5001");
        assert_eq!(
            menu.on_key(key(KeyCode::Enter)),
            Action::Connect {
                nickname: "ana".into(),
                host: "192.168.0.10".into(),
                port: 5001
            }
        );
    }

    #[test]
    fn host_is_chosen_with_the_arrows() {
        let mut menu = Menu::new(Some("ana"));
        assert_eq!(menu.selected, Item::Connect, "name already filled in");
        menu.on_key(key(KeyCode::Down));
        assert_eq!(menu.selected, Item::Host);
        assert_eq!(
            menu.on_key(key(KeyCode::Enter)),
            Action::Host {
                nickname: "ana".into()
            }
        );
        // Tab and Down go down, wrapping; Up and BackTab go up.
        menu.on_key(key(KeyCode::Tab));
        assert_eq!(menu.selected, Item::Name);
        menu.on_key(key(KeyCode::Up));
        assert_eq!(menu.selected, Item::Host);
        menu.on_key(key(KeyCode::BackTab));
        assert_eq!(menu.selected, Item::Connect);
        // Typing on "Host" goes to the address and selects "Conectar".
        menu.on_key(key(KeyCode::Down));
        type_text(&mut menu, "1");
        assert_eq!(menu.selected, Item::Connect);
        assert_eq!(menu.address, "1");
    }

    #[test]
    fn empty_or_bad_addresses_show_a_message() {
        let mut menu = Menu::new(Some("ana"));
        assert_eq!(menu.on_key(key(KeyCode::Enter)), Action::Nothing);
        assert_eq!(
            menu.message.as_deref(),
            Some("Digite o endereço do anfitrião, por exemplo: 192.168.0.10 5000.")
        );
        type_text(&mut menu, "10.0.0.1 0");
        assert_eq!(menu.on_key(key(KeyCode::Enter)), Action::Nothing);
        assert_eq!(
            menu.message.as_deref(),
            Some("porta inválida '0': a porta deve ser um número de 1 a 65535")
        );
    }

    #[test]
    fn address_forms() {
        let ok = |text: &str| parse_target(text).unwrap();
        assert_eq!(ok("192.168.0.10 5001"), ("192.168.0.10".into(), 5001));
        assert_eq!(ok(" 192.168.0.10:5001 "), ("192.168.0.10".into(), 5001));
        assert_eq!(ok("192.168.0.10"), ("192.168.0.10".into(), DEFAULT_PORT));
        assert_eq!(ok("localhost:6000"), ("localhost".into(), 6000));
        assert_eq!(ok("[::1]:6000"), ("::1".into(), 6000));
        assert_eq!(ok("::1"), ("::1".into(), DEFAULT_PORT));
        assert_eq!(ok("::1 6000"), ("::1".into(), 6000));
        assert!(parse_target("a b c").is_err());
        assert!(parse_target("host:99999").is_err());
        assert!(parse_target("").is_err());
    }

    #[test]
    fn esc_quits_while_choosing_and_cancels_while_waiting() {
        let mut menu = Menu::new(Some("ana"));
        menu.phase = Phase::Hosting { port: 5000 };
        type_text(&mut menu, "x");
        assert_eq!(menu.address, "", "no typing while waiting");
        assert_eq!(menu.on_key(key(KeyCode::Esc)), Action::Cancel);
        menu.phase = Phase::Choosing;
        assert_eq!(menu.on_key(key(KeyCode::Esc)), Action::Quit);
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        menu.phase = Phase::Connecting { target: "x".into() };
        assert_eq!(menu.on_key(ctrl_c), Action::Quit);
    }

    #[test]
    fn a_failure_returns_to_the_choice() {
        let mut menu = Menu::new(Some("ana"));
        menu.phase = Phase::Connecting { target: "x".into() };
        menu.fail("Não foi possível conectar".into());
        assert_eq!(menu.phase, Phase::Choosing);
        assert!(screen(&menu).contains("Não foi possível conectar"));
    }

    #[test]
    fn the_menu_shows_both_buttons_and_the_field() {
        let mut menu = Menu::new(Some("ana"));
        type_text(&mut menu, "10.0.0.7");
        let text = screen(&menu);
        for part in [
            "Batalha naval P2P",
            "Bem-vindo! Digite o seu apelido e escolha como jogar:",
            "Apelido:      ana",
            "[ Conectar ]  Endereço: 10.0.0.7",
            "ex.: 192.168.0.10 5000",
            "[ Host ]      Espera o adversário na porta 5000",
            "↑/↓ ou Tab: escolher · Enter: confirmar · Esc: sair",
        ] {
            assert!(text.contains(part), "{part:?} missing:\n{text}");
        }
    }

    #[test]
    fn waiting_is_shown() {
        let mut menu = Menu::new(Some("ana"));
        menu.phase = Phase::Hosting { port: 5000 };
        assert!(screen(&menu).contains("Aguardando o adversário na porta 5000... (Esc cancela)"));
        menu.phase = Phase::Connecting {
            target: "10.0.0.7 5000".into(),
        };
        assert!(screen(&menu).contains("Conectando a 10.0.0.7 5000... (Esc cancela)"));
    }

    #[test]
    fn hosting_accepts_a_connection_in_the_background() {
        // A free port, then a real connection to it.
        let port = {
            let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            probe.local_addr().unwrap().port()
        };
        let pending = spawn_host(port, "ana".into());
        let mut guest = None;
        for _ in 0..50 {
            if let Ok(s) = std::net::TcpStream::connect(("127.0.0.1", port)) {
                guest = Some(s);
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(guest.is_some(), "could not reach the host thread");
        let start = pending
            .result
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(start.role, Role::Host);
        assert!(matches!(start.reconnect, Reconnect::Listen(_)));
    }

    #[test]
    fn connecting_to_nobody_fails_with_a_message() {
        let port = {
            let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            probe.local_addr().unwrap().port()
        };
        let pending = spawn_connect("127.0.0.1".into(), port, "ana".into());
        let err = pending
            .result
            .recv_timeout(Duration::from_secs(6))
            .unwrap()
            .err()
            .unwrap();
        assert_eq!(
            err,
            format!(
                "Não foi possível conectar a 127.0.0.1:{port}: \
                 conexão recusada (o anfitrião já está esperando?)."
            )
        );
    }

    // ── Nickname field ─────────────────────────────────────────────────────

    #[test]
    fn without_a_nickname_the_cursor_starts_on_the_name() {
        let mut menu = Menu::new(None);
        assert_eq!(menu.selected, Item::Name);
        type_text(&mut menu, "Ana Paulaa");
        menu.on_key(key(KeyCode::Backspace));
        assert_eq!(menu.name, "Ana Paula");
        assert_eq!(menu.address, "", "the name field got the typing");
        // Enter on the name moves on to "Conectar".
        assert_eq!(menu.on_key(key(KeyCode::Enter)), Action::Nothing);
        assert_eq!(menu.selected, Item::Connect);
        assert_eq!(menu.message, None);
        type_text(&mut menu, "10.0.0.7");
        assert_eq!(
            menu.on_key(key(KeyCode::Enter)),
            Action::Connect {
                nickname: "Ana Paula".into(),
                host: "10.0.0.7".into(),
                port: DEFAULT_PORT
            }
        );
    }

    #[test]
    fn the_nickname_is_required_before_starting() {
        let mut menu = Menu::new(None);
        menu.selected = Item::Host;
        assert_eq!(menu.on_key(key(KeyCode::Enter)), Action::Nothing);
        assert_eq!(menu.message.as_deref(), Some("Digite o seu apelido."));
        assert_eq!(menu.selected, Item::Name, "sent back to the name field");
        // Only spaces does not count either.
        type_text(&mut menu, "   ");
        menu.selected = Item::Connect;
        type_text(&mut menu, "10.0.0.7");
        assert_eq!(menu.on_key(key(KeyCode::Enter)), Action::Nothing);
        assert_eq!(menu.message.as_deref(), Some("Digite o seu apelido."));
    }

    #[test]
    fn the_nickname_follows_the_apelido_rules() {
        let mut menu = Menu::new(None);
        type_text(&mut menu, "ana  paula");
        assert_eq!(menu.on_key(key(KeyCode::Enter)), Action::Nothing);
        assert_eq!(
            menu.message.as_deref(),
            Some(
                "Apelido inválido: o apelido não pode ser vazio, ter caracteres de \
                 controle, nem começar, terminar ou ter dois espaços seguidos."
            )
        );
        assert_eq!(menu.selected, Item::Name);
        // Spaces at either end are dropped rather than refused.
        let mut menu = Menu::new(None);
        type_text(&mut menu, " beto ");
        menu.selected = Item::Host;
        assert_eq!(
            menu.on_key(key(KeyCode::Enter)),
            Action::Host {
                nickname: "beto".into()
            }
        );
    }

    #[test]
    fn the_nickname_is_capped() {
        let mut menu = Menu::new(None);
        type_text(&mut menu, &"x".repeat(MAX_NICKNAME_CHARS + 5));
        assert_eq!(menu.name.chars().count(), MAX_NICKNAME_CHARS);
        type_text(&mut menu, "ção");
        assert_eq!(
            menu.name.chars().count(),
            MAX_NICKNAME_CHARS,
            "counts characters"
        );
    }

    #[test]
    fn the_cursor_sits_in_the_selected_field() {
        let cursor = |menu: &Menu| {
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
            terminal.draw(|f| render(f, menu)).unwrap();
            terminal.get_cursor_position().unwrap()
        };
        let mut menu = Menu::new(None);
        type_text(&mut menu, "ana");
        // Box: 64 wide, 14 high, centred in 80x24; inner starts at (9, 6).
        assert_eq!(cursor(&menu), (9 + NAME_COLUMN + 3, 6 + NAME_ROW).into());
        menu.selected = Item::Connect;
        type_text(&mut menu, "10.0.0.7");
        assert_eq!(
            cursor(&menu),
            (9 + ADDRESS_COLUMN + 8, 6 + ADDRESS_ROW).into()
        );
    }

    #[test]
    fn the_name_field_is_drawn() {
        let mut menu = Menu::new(None);
        type_text(&mut menu, "Ana Paula");
        let text = screen(&menu);
        assert!(text.contains("Apelido:      Ana Paula"), "{text}");
        menu.message = Some("Digite o seu apelido.".into());
        assert!(screen(&menu).contains("Digite o seu apelido."));
    }

    // ── Home screen art ────────────────────────────────────────────────────

    fn screen_sized(menu: &Menu, width: u16, height: u16) -> (Vec<String>, TestBackend) {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| render(f, menu)).unwrap();
        let backend = terminal.backend().clone();
        let buffer = backend.buffer();
        let rows = (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect();
        (rows, backend)
    }

    #[test]
    fn the_art_is_the_expected_size() {
        assert_eq!(art_size(), (64, 25));
        assert!(ART.contains("PGMG"), "the artist's signature is kept");
        assert!(ART.contains(r"=====\\\\\\ V/"), "backslashes kept as typed");
    }

    #[test]
    fn small_terminals_show_only_the_menu() {
        let (art, boxed) = layout(Rect::new(0, 0, 80, 24));
        assert_eq!(art, None);
        assert_eq!(boxed, Rect::new(8, 5, BOX_WIDTH, BOX_HEIGHT));
        let (rows, _) = screen_sized(&Menu::new(None), 80, 24);
        assert!(!rows.iter().any(|r| r.contains("PGMG")));
    }

    #[test]
    fn tall_terminals_show_the_art_above_the_menu() {
        let (art, boxed) = layout(Rect::new(0, 0, 80, 40));
        let art = art.expect("fits above");
        assert_eq!(art.height, 25);
        assert_eq!(boxed.y, art.y + 25 + 1, "one blank line between");
        assert!(boxed.bottom() <= 40);

        let (rows, _) = screen_sized(&Menu::new(None), 80, 40);
        // Every line of the art, exactly, on consecutive rows.
        for (i, line) in art_lines().enumerate() {
            let row = &rows[art.y as usize + i];
            let drawn: String = row
                .chars()
                .skip(art.x as usize)
                .take(line.chars().count())
                .collect();
            assert_eq!(drawn, line, "art line {i}");
        }
        assert!(rows[boxed.y as usize].contains("Batalha naval P2P"));
        // Exactly 39 rows: no gap, still stacked.
        let (art, boxed) = layout(Rect::new(0, 0, 80, 39));
        assert_eq!(boxed.y, art.unwrap().bottom());
    }

    #[test]
    fn wide_terminals_show_the_art_beside_the_menu() {
        let (art, boxed) = layout(Rect::new(0, 0, 140, 30));
        let art = art.expect("fits beside");
        assert_eq!(boxed.x, art.right() + 2);
        assert!(boxed.right() <= 140);
        let (rows, _) = screen_sized(&Menu::new(None), 140, 30);
        let signature = rows.iter().position(|r| r.contains("PGMG")).unwrap();
        assert!(rows[signature].find("PGMG").unwrap() < boxed.x as usize);
    }

    #[test]
    fn waves_are_blue() {
        let (art, _) = layout(Rect::new(0, 0, 80, 40));
        let art = art.unwrap();
        let (_, backend) = screen_sized(&Menu::new(None), 80, 40);
        let buffer = backend.buffer();
        // Line 19 of the art: ",/~~~...": the first '~' is at column 37.
        let wave = &buffer[(art.x + 37, art.y + 19)];
        assert_eq!((wave.symbol(), wave.fg), ("~", Color::Blue));
        let ship = &buffer[(art.x + 35, art.y + 19)];
        assert_eq!((ship.symbol(), ship.fg), (",", Color::Gray));
    }

    #[test]
    fn the_cursor_follows_the_box_when_the_art_is_shown() {
        let mut terminal = Terminal::new(TestBackend::new(80, 40)).unwrap();
        let mut menu = Menu::new(None);
        type_text(&mut menu, "ana");
        terminal.draw(|f| render(f, &menu)).unwrap();
        let (_, boxed) = layout(Rect::new(0, 0, 80, 40));
        let inner = Block::bordered().inner(boxed);
        assert_eq!(
            terminal.get_cursor_position().unwrap(),
            (inner.x + NAME_COLUMN + 3, inner.y + NAME_ROW).into()
        );
    }
}
