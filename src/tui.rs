use crate::stats::{StatsSnapshot, get_socket_path};
use crate::utils::format_bytes;
use anyhow::Result;
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyModifiers, MouseButton,
    MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Margin, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Cell, Padding, Paragraph, Row, Scrollbar, ScrollbarOrientation,
    ScrollbarState, Table, TableState,
};
use ratatui::{Frame, Terminal};
use std::collections::{HashMap, HashSet};
use std::io;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{mpsc, watch};

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortBy {
    Speed,
    Sent,
    Recv,
    Duration,
    Port,
}

impl SortBy {
    fn next(self) -> Self {
        match self {
            Self::Speed => Self::Sent,
            Self::Sent => Self::Recv,
            Self::Recv => Self::Duration,
            Self::Duration => Self::Port,
            Self::Port => Self::Speed,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Speed => "Speed",
            Self::Sent => "Sent",
            Self::Recv => "Recv",
            Self::Duration => "Duration",
            Self::Port => "Port",
        }
    }
}

#[derive(Clone)]
struct ConnectionRow {
    id: u64,
    port: u16,
    protocol: String,
    client: String,
    target: String,
    tx_bytes: u64,
    rx_bytes: u64,
    tx_speed: u64,
    rx_speed: u64,
    duration_ms: u64,
}

#[derive(Clone)]
struct FeedState {
    connected: bool,
    snapshot: StatsSnapshot,
    received_at: Instant,
}

struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen, DisableMouseCapture);
    }
}

struct App {
    table_state: TableState,
    sort_by: SortBy,
    sort_desc: bool,
    prev_samples: HashMap<u64, (u64, u64, Instant)>,
    prev_total: Option<(u64, u64, Instant)>,
    total_tx: u64,
    total_rx: u64,
    total_tx_speed: u64,
    total_rx_speed: u64,
    uptime_ms: u64,
    rows: Vec<ConnectionRow>,
    connected: bool,
    paused: bool,
    last_page_size: usize,
    table_area: Rect,
    kill_tx: mpsc::UnboundedSender<u64>,
}

impl App {
    fn new(kill_tx: mpsc::UnboundedSender<u64>) -> Self {
        Self {
            table_state: TableState::default(),
            sort_by: SortBy::Speed,
            sort_desc: true,
            prev_samples: HashMap::new(),
            prev_total: None,
            total_tx: 0,
            total_rx: 0,
            total_tx_speed: 0,
            total_rx_speed: 0,
            uptime_ms: 0,
            rows: Vec::new(),
            connected: false,
            paused: false,
            last_page_size: 10,
            table_area: Rect::default(),
            kill_tx,
        }
    }

    fn apply_feed(&mut self, state: FeedState) {
        self.connected = state.connected;
        let now = state.received_at;

        if !self.connected {
            self.prev_total = None;
            self.prev_samples.clear();
            self.total_tx = 0;
            self.total_rx = 0;
            self.total_tx_speed = 0;
            self.total_rx_speed = 0;
            self.uptime_ms = 0;
            self.rows.clear();
            return;
        }

        let snap = state.snapshot;
        self.uptime_ms = snap.uptime_ms;

        if let Some((prev_t_tx, prev_t_rx, prev_t)) = self.prev_total {
            let dt = now.saturating_duration_since(prev_t).as_secs_f64();
            if dt > 0.05 {
                self.total_tx_speed =
                    (snap.total_tx_bytes.saturating_sub(prev_t_tx) as f64 / dt) as u64;
                self.total_rx_speed =
                    (snap.total_rx_bytes.saturating_sub(prev_t_rx) as f64 / dt) as u64;
            }
        } else {
            self.total_tx_speed = 0;
            self.total_rx_speed = 0;
        }
        self.total_tx = snap.total_tx_bytes;
        self.total_rx = snap.total_rx_bytes;
        self.prev_total = Some((self.total_tx, self.total_rx, now));

        let mut active_ids = HashSet::with_capacity(snap.connections.len());
        let mut next_rows = Vec::with_capacity(snap.connections.len());

        for c in snap.connections {
            active_ids.insert(c.id);
            let (tx_speed, rx_speed) = self
                .prev_samples
                .get(&c.id)
                .map(|&(prev_tx, prev_rx, prev_t)| {
                    let dt = now.saturating_duration_since(prev_t).as_secs_f64();
                    if dt > 0.05 {
                        (
                            (c.tx_bytes.saturating_sub(prev_tx) as f64 / dt) as u64,
                            (c.rx_bytes.saturating_sub(prev_rx) as f64 / dt) as u64,
                        )
                    } else {
                        (0, 0)
                    }
                })
                .unwrap_or((0, 0));

            self.prev_samples
                .insert(c.id, (c.tx_bytes, c.rx_bytes, now));

            next_rows.push(ConnectionRow {
                id: c.id,
                port: c.port,
                protocol: c.protocol,
                client: c.client,
                target: c.target,
                tx_bytes: c.tx_bytes,
                rx_bytes: c.rx_bytes,
                tx_speed,
                rx_speed,
                duration_ms: c.duration_ms,
            });
        }

        self.prev_samples.retain(|id, _| active_ids.contains(id));
        self.rows = next_rows;
    }

    fn sort_and_clamp(&mut self) {
        let sort_by = self.sort_by;
        let desc = self.sort_desc;
        self.rows.sort_by(|a, b| {
            let ord = match sort_by {
                SortBy::Speed => (a.tx_speed + a.rx_speed).cmp(&(b.tx_speed + b.rx_speed)),
                SortBy::Sent => a.tx_bytes.cmp(&b.tx_bytes),
                SortBy::Recv => a.rx_bytes.cmp(&b.rx_bytes),
                SortBy::Duration => a.duration_ms.cmp(&b.duration_ms),
                SortBy::Port => a.port.cmp(&b.port),
            };
            let ord = if desc { ord.reverse() } else { ord };
            ord.then_with(|| a.id.cmp(&b.id))
        });

        if self.rows.is_empty() {
            self.table_state.select(None);
        } else {
            let sel = self
                .table_state
                .selected()
                .unwrap_or(0)
                .min(self.rows.len() - 1);
            self.table_state.select(Some(sel));
        }
    }

    fn move_selection(&mut self, delta: isize) {
        if self.rows.is_empty() {
            self.table_state.select(None);
            return;
        }
        let current = self.table_state.selected().unwrap_or(0) as isize;
        let next = (current + delta).clamp(0, (self.rows.len() - 1) as isize) as usize;
        self.table_state.select(Some(next));
    }

    /// Returns `true` when the user requests to quit.
    fn handle_event(&mut self, ev: Event) -> bool {
        match ev {
            Event::Key(key) => {
                if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                    return true;
                }
                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => return true,
                    KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
                    KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1),
                    KeyCode::PageDown => self.move_selection(self.last_page_size as isize),
                    KeyCode::PageUp => self.move_selection(-(self.last_page_size as isize)),
                    KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        self.move_selection(self.last_page_size as isize);
                    }
                    KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        self.move_selection(-(self.last_page_size as isize));
                    }
                    KeyCode::Home | KeyCode::Char('g') if !self.rows.is_empty() => {
                        self.table_state.select(Some(0));
                    }
                    KeyCode::End | KeyCode::Char('G') if !self.rows.is_empty() => {
                        self.table_state.select(Some(self.rows.len() - 1));
                    }
                    KeyCode::Char('s') => self.sort_by = self.sort_by.next(),
                    KeyCode::Char('r') => self.sort_desc = !self.sort_desc,
                    KeyCode::Char('p') | KeyCode::Char(' ') => self.paused = !self.paused,
                    KeyCode::Char('x') | KeyCode::Delete => {
                        if let Some(sel) = self.table_state.selected()
                            && let Some(row) = self.rows.get(sel)
                        {
                            let _ = self.kill_tx.send(row.id);
                        }
                    }
                    _ => {}
                }
            }
            Event::Mouse(mouse) => match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    let area = self.table_area;
                    // Inside table block: +1 top border, +1 column header row
                    let data_start_y = area.y.saturating_add(2);
                    let data_end_y = area.y.saturating_add(area.height.saturating_sub(1));
                    if mouse.column > area.x
                        && mouse.column < area.x.saturating_add(area.width.saturating_sub(1))
                        && mouse.row >= data_start_y
                        && mouse.row < data_end_y
                    {
                        let clicked =
                            self.table_state.offset() + (mouse.row - data_start_y) as usize;
                        if clicked < self.rows.len() {
                            self.table_state.select(Some(clicked));
                        }
                    }
                }
                MouseEventKind::ScrollDown => self.move_selection(3),
                MouseEventKind::ScrollUp => self.move_selection(-3),
                _ => {}
            },
            _ => {}
        }
        false
    }

    fn render(&mut self, f: &mut Frame) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Min(5),
                Constraint::Length(1),
            ])
            .split(f.area());

        self.render_header(f, chunks[0]);
        self.render_table(f, chunks[1]);
        render_footer(f, chunks[2]);
    }

    fn render_header(&self, f: &mut Frame, area: Rect) {
        let status_span = if !self.connected {
            Span::styled(
                " ○ OFFLINE",
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            )
        } else if self.paused {
            Span::styled(
                " ⏸ PAUSED",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled(
                " ● LIVE",
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            )
        };

        let sort_arrow = if self.sort_desc { "↓" } else { "↑" };
        let header_line = Line::from(vec![
            Span::styled(
                " PROXIK ",
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            status_span,
            Span::raw(" │ "),
            Span::styled("Up: ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                format_duration(self.uptime_ms),
                Style::default().fg(Color::White),
            ),
            Span::raw(" │ "),
            Span::styled("Conns: ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                self.rows.len().to_string(),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" │ "),
            Span::styled("Sent: ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                format_traffic(self.total_tx, self.total_tx_speed),
                Style::default().fg(Color::Yellow),
            ),
            Span::raw(" │ "),
            Span::styled("Recv: ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                format_traffic(self.total_rx, self.total_rx_speed),
                Style::default().fg(Color::Green),
            ),
            Span::raw(" │ "),
            Span::styled("Sort: ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                format!("{} {}", self.sort_by.label(), sort_arrow),
                Style::default().fg(Color::Magenta),
            ),
        ]);

        let header = Paragraph::new(header_line).block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .padding(Padding::horizontal(1))
                .border_style(Style::default().fg(Color::DarkGray)),
        );
        f.render_widget(header, area);
    }

    fn render_table(&mut self, f: &mut Frame, area: Rect) {
        self.table_area = area;
        self.last_page_size = area.height.saturating_sub(3).max(1) as usize;

        if !self.connected {
            let msg = Paragraph::new(Line::from(Span::styled(
                "Waiting for proxik service... (run 'proxik start' if not running)",
                Style::default().fg(Color::Yellow),
            )))
            .block(
                Block::default()
                    .title(" Active Connections ")
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::Cyan)),
            );
            f.render_widget(msg, area);
            return;
        }

        let header_cells = [
            "PORT",
            "PROTO",
            "CLIENT",
            "TARGET",
            "DURATION",
            "SENT (SPEED)",
            "RECV (SPEED)",
        ]
        .into_iter()
        .map(|h| {
            Cell::from(h).style(
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )
        });
        let table_header = Row::new(header_cells).height(1);

        let table_rows = self.rows.iter().map(|r| {
            let proto_color = match r.protocol.as_str() {
                "SOCKS5" => Color::LightCyan,
                "UDP" => Color::LightMagenta,
                _ => Color::LightBlue,
            };
            Row::new(vec![
                Cell::from(r.port.to_string()),
                Cell::from(r.protocol.clone()).style(Style::default().fg(proto_color)),
                Cell::from(r.client.clone()),
                Cell::from(r.target.clone()),
                Cell::from(format_duration(r.duration_ms))
                    .style(Style::default().fg(Color::DarkGray)),
                Cell::from(format_traffic(r.tx_bytes, r.tx_speed))
                    .style(Style::default().fg(Color::Yellow)),
                Cell::from(format_traffic(r.rx_bytes, r.rx_speed))
                    .style(Style::default().fg(Color::Green)),
            ])
        });

        let widths = [
            Constraint::Length(6),
            Constraint::Length(7),
            Constraint::Length(22),
            Constraint::Min(24),
            Constraint::Length(10),
            Constraint::Length(25),
            Constraint::Length(25),
        ];

        let title = if self.rows.is_empty() {
            " Active Connections (none) ".to_string()
        } else {
            let sel = self.table_state.selected().map(|i| i + 1).unwrap_or(0);
            format!(" Active Connections ({}/{}) ", sel, self.rows.len())
        };

        let table = Table::new(table_rows, widths)
            .header(table_header)
            .block(
                Block::default()
                    .title(title)
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::Cyan)),
            )
            .row_highlight_style(
                Style::default()
                    .bg(Color::Rgb(40, 50, 70))
                    .add_modifier(Modifier::BOLD),
            )
            .highlight_symbol("▶ ");

        f.render_stateful_widget(table, area, &mut self.table_state);

        if self.rows.len() > self.last_page_size {
            let selected = self.table_state.selected().unwrap_or(0);
            let mut scrollbar_state = ScrollbarState::new(self.rows.len()).position(selected);
            let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(Some("↑"))
                .end_symbol(Some("↓"));
            f.render_stateful_widget(
                scrollbar,
                area.inner(Margin {
                    vertical: 1,
                    horizontal: 0,
                }),
                &mut scrollbar_state,
            );
        }
    }
}

fn render_footer(f: &mut Frame, area: Rect) {
    let footer = Paragraph::new(Line::from(vec![
        Span::styled(" ↑↓/jk", Style::default().fg(Color::Cyan)),
        Span::raw(" Scroll  "),
        Span::styled("Click", Style::default().fg(Color::Cyan)),
        Span::raw(" Select  "),
        Span::styled("x/Del", Style::default().fg(Color::Cyan)),
        Span::raw(" Kill  "),
        Span::styled("g/G", Style::default().fg(Color::Cyan)),
        Span::raw(" Top/Bottom  "),
        Span::styled("s", Style::default().fg(Color::Cyan)),
        Span::raw(" Sort  "),
        Span::styled("r", Style::default().fg(Color::Cyan)),
        Span::raw(" Reverse  "),
        Span::styled("p/Space", Style::default().fg(Color::Cyan)),
        Span::raw(" Pause  "),
        Span::styled("q/Esc", Style::default().fg(Color::Cyan)),
        Span::raw(" Quit"),
    ]))
    .style(Style::default().fg(Color::Gray));
    f.render_widget(footer, area);
}

pub async fn run() -> Result<()> {
    let sock_path = get_socket_path()?;

    let (tx, mut rx) = watch::channel(FeedState {
        connected: false,
        snapshot: StatsSnapshot::default(),
        received_at: Instant::now(),
    });
    let (kill_tx, mut kill_rx) = mpsc::unbounded_channel::<u64>();

    let reader_handle = tokio::spawn(async move {
        loop {
            if let Ok(stream) = UnixStream::connect(&sock_path).await {
                let (reader, mut writer) = stream.into_split();
                let mut lines = BufReader::new(reader).lines();
                loop {
                    tokio::select! {
                        line_res = lines.next_line() => {
                            match line_res {
                                Ok(Some(line)) => {
                                    if let Ok(snapshot) = serde_json::from_str::<StatsSnapshot>(&line) {
                                        let _ = tx.send(FeedState {
                                            connected: true,
                                            snapshot,
                                            received_at: Instant::now(),
                                        });
                                    }
                                }
                                _ => break,
                            }
                        }
                        Some(kill_id) = kill_rx.recv() => {
                            let cmd = format!("KILL {kill_id}\n");
                            if writer.write_all(cmd.as_bytes()).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            }
            let _ = tx.send(FeedState {
                connected: false,
                snapshot: StatsSnapshot::default(),
                received_at: Instant::now(),
            });
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let _guard = TerminalGuard;

    let mut terminal = Terminal::new(CrosstermBackend::new(stdout))?;
    terminal.clear()?;

    let mut app = App::new(kill_tx);

    loop {
        if !app.paused && rx.has_changed().unwrap_or(false) {
            let state = rx.borrow_and_update().clone();
            app.apply_feed(state);
        }

        app.sort_and_clamp();
        terminal.draw(|f| app.render(f))?;

        if event::poll(Duration::from_millis(100))? && app.handle_event(event::read()?) {
            break;
        }
    }

    reader_handle.abort();
    Ok(())
}

fn format_traffic(bytes: u64, speed: u64) -> String {
    if speed == 0 {
        format_bytes(bytes)
    } else {
        format!("{} ({}/s)", format_bytes(bytes), format_bytes(speed))
    }
}

fn format_duration(ms: u64) -> String {
    let total_secs = ms / 1000;
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;

    if hours > 0 {
        format!("{hours}h {mins:02}m")
    } else if mins > 0 {
        format!("{mins}m {secs:02}s")
    } else {
        format!("{secs}s")
    }
}
