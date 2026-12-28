use crate::stats::{StatsSnapshot, get_socket_path};
use crate::utils::format_bytes;
use anyhow::Result;
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyModifiers, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Margin};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Cell, Paragraph, Row, Scrollbar, ScrollbarOrientation, ScrollbarState, Table,
    TableState,
};
use std::collections::{HashMap, HashSet};
use std::io;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::watch;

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
            SortBy::Speed => SortBy::Sent,
            SortBy::Sent => SortBy::Recv,
            SortBy::Recv => SortBy::Duration,
            SortBy::Duration => SortBy::Port,
            SortBy::Port => SortBy::Speed,
        }
    }

    fn label(self) -> &'static str {
        match self {
            SortBy::Speed => "Speed",
            SortBy::Sent => "Sent",
            SortBy::Recv => "Recv",
            SortBy::Duration => "Duration",
            SortBy::Port => "Port",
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

pub async fn run() -> Result<()> {
    let sock_path = get_socket_path()?;

    let (tx, mut rx) = watch::channel(FeedState {
        connected: false,
        snapshot: StatsSnapshot::default(),
        received_at: Instant::now(),
    });

    // Background IPC reader task with auto-reconnect
    let reader_handle = tokio::spawn(async move {
        loop {
            match UnixStream::connect(&sock_path).await {
                Ok(stream) => {
                    let mut lines = BufReader::new(stream).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        if let Ok(snapshot) = serde_json::from_str::<StatsSnapshot>(&line) {
                            let _ = tx.send(FeedState {
                                connected: true,
                                snapshot,
                                received_at: Instant::now(),
                            });
                        }
                    }
                    let _ = tx.send(FeedState {
                        connected: false,
                        snapshot: StatsSnapshot::default(),
                        received_at: Instant::now(),
                    });
                }
                Err(_) => {
                    let _ = tx.send(FeedState {
                        connected: false,
                        snapshot: StatsSnapshot::default(),
                        received_at: Instant::now(),
                    });
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let _guard = TerminalGuard;

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let mut table_state = TableState::default();
    let mut sort_by = SortBy::Speed;
    let mut sort_desc = true;
    let mut prev_samples: HashMap<u64, (u64, u64, Instant)> = HashMap::new();
    let mut prev_total: Option<(u64, u64, Instant)> = None;
    let mut total_tx: u64 = 0;
    let mut total_rx: u64 = 0;
    let mut total_tx_speed: u64 = 0;
    let mut total_rx_speed: u64 = 0;
    let mut uptime_ms: u64 = 0;
    let mut rows: Vec<ConnectionRow> = Vec::new();
    let mut connected = false;
    let mut last_page_size: usize = 10;

    loop {
        if rx.has_changed().unwrap_or(false) {
            let state = rx.borrow_and_update().clone();
            connected = state.connected;
            let now = state.received_at;

            if !connected {
                prev_total = None;
                prev_samples.clear();
                total_tx = 0;
                total_rx = 0;
                total_tx_speed = 0;
                total_rx_speed = 0;
                uptime_ms = 0;
                rows.clear();
            } else {
                let snap = state.snapshot;
                uptime_ms = snap.uptime_ms;

                if let Some((prev_t_tx, prev_t_rx, prev_t)) = prev_total {
                    let dt = now.saturating_duration_since(prev_t).as_secs_f64();
                    if dt > 0.05 {
                        total_tx_speed =
                            (snap.total_tx_bytes.saturating_sub(prev_t_tx) as f64 / dt) as u64;
                        total_rx_speed =
                            (snap.total_rx_bytes.saturating_sub(prev_t_rx) as f64 / dt) as u64;
                    }
                } else {
                    total_tx_speed = 0;
                    total_rx_speed = 0;
                }
                total_tx = snap.total_tx_bytes;
                total_rx = snap.total_rx_bytes;
                prev_total = Some((total_tx, total_rx, now));

                let mut active_ids = HashSet::with_capacity(snap.connections.len());
                let mut next_rows = Vec::with_capacity(snap.connections.len());

                for c in snap.connections {
                    active_ids.insert(c.id);
                    let (tx_speed, rx_speed) = if let Some(&(prev_tx, prev_rx, prev_t)) =
                        prev_samples.get(&c.id)
                    {
                        let dt = now.saturating_duration_since(prev_t).as_secs_f64();
                        if dt > 0.05 {
                            (
                                (c.tx_bytes.saturating_sub(prev_tx) as f64 / dt) as u64,
                                (c.rx_bytes.saturating_sub(prev_rx) as f64 / dt) as u64,
                            )
                        } else {
                            (0, 0)
                        }
                    } else {
                        (0, 0)
                    };

                    prev_samples.insert(c.id, (c.tx_bytes, c.rx_bytes, now));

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

                prev_samples.retain(|id, _| active_ids.contains(id));
                rows = next_rows;
            }
        }

        sort_rows(&mut rows, sort_by, sort_desc);

        // Keep selection valid
        if rows.is_empty() {
            table_state.select(None);
        } else {
            let sel = table_state.selected().unwrap_or(0).min(rows.len() - 1);
            table_state.select(Some(sel));
        }

        terminal.draw(|f| {
            let area = f.area();
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3),
                    Constraint::Min(5),
                    Constraint::Length(1),
                ])
                .split(area);

            // Header bar
            let status_span = if connected {
                Span::styled(
                    " ● LIVE ",
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                Span::styled(
                    " ○ OFFLINE ",
                    Style::default()
                        .fg(Color::Red)
                        .add_modifier(Modifier::BOLD),
                )
            };

            let sort_arrow = if sort_desc { "↓" } else { "↑" };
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
                    format_duration(uptime_ms),
                    Style::default().fg(Color::White),
                ),
                Span::raw(" │ "),
                Span::styled("Conns: ", Style::default().fg(Color::DarkGray)),
                Span::styled(
                    format!("{}", rows.len()),
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(" │ "),
                Span::styled("Sent: ", Style::default().fg(Color::DarkGray)),
                Span::styled(
                    format!(
                        "{} ({})",
                        format_bytes(total_tx),
                        format_speed(total_tx_speed)
                    ),
                    Style::default().fg(Color::Yellow),
                ),
                Span::raw(" │ "),
                Span::styled("Recv: ", Style::default().fg(Color::DarkGray)),
                Span::styled(
                    format!(
                        "{} ({})",
                        format_bytes(total_rx),
                        format_speed(total_rx_speed)
                    ),
                    Style::default().fg(Color::Green),
                ),
                Span::raw(" │ "),
                Span::styled("Sort: ", Style::default().fg(Color::DarkGray)),
                Span::styled(
                    format!("{} {}", sort_by.label(), sort_arrow),
                    Style::default().fg(Color::Magenta),
                ),
            ]);

            let header = Paragraph::new(header_line).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::DarkGray)),
            );
            f.render_widget(header, chunks[0]);

            // Main connections table
            let table_area = chunks[1];
            last_page_size = table_area.height.saturating_sub(3).max(1) as usize;

            if !connected {
                let msg = Paragraph::new(Line::from(vec![Span::styled(
                    "Waiting for proxik service... (run 'proxik start' if not running)",
                    Style::default().fg(Color::Yellow),
                )]))
                .block(
                    Block::default()
                        .title(" Active Connections ")
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(Color::Cyan)),
                );
                f.render_widget(msg, table_area);
            } else {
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

                let table_rows = rows.iter().map(|r| {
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
                        Cell::from(format!(
                            "{} ({})",
                            format_bytes(r.tx_bytes),
                            format_speed(r.tx_speed)
                        ))
                        .style(Style::default().fg(Color::Yellow)),
                        Cell::from(format!(
                            "{} ({})",
                            format_bytes(r.rx_bytes),
                            format_speed(r.rx_speed)
                        ))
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

                let title = if rows.is_empty() {
                    " Active Connections (none) ".to_string()
                } else {
                    let sel = table_state.selected().map(|i| i + 1).unwrap_or(0);
                    format!(" Active Connections ({}/{}) ", sel, rows.len())
                };

                let table = Table::new(table_rows, widths)
                    .header(table_header)
                    .block(
                        Block::default()
                            .title(title)
                            .borders(Borders::ALL)
                            .border_style(Style::default().fg(Color::Cyan)),
                    )
                    .row_highlight_style(
                        Style::default()
                            .bg(Color::Rgb(40, 50, 70))
                            .add_modifier(Modifier::BOLD),
                    )
                    .highlight_symbol("▶ ");

                f.render_stateful_widget(table, table_area, &mut table_state);

                // Scrollbar when rows exceed visible height
                if rows.len() > last_page_size {
                    let selected = table_state.selected().unwrap_or(0);
                    let mut scrollbar_state =
                        ScrollbarState::new(rows.len()).position(selected);
                    let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
                        .begin_symbol(Some("↑"))
                        .end_symbol(Some("↓"));
                    f.render_stateful_widget(
                        scrollbar,
                        table_area.inner(Margin {
                            vertical: 1,
                            horizontal: 0,
                        }),
                        &mut scrollbar_state,
                    );
                }
            }

            // Footer help bar
            let footer = Paragraph::new(Line::from(vec![
                Span::styled(" ↑↓/jk", Style::default().fg(Color::Cyan)),
                Span::raw(" Scroll  "),
                Span::styled("PgUp/PgDn", Style::default().fg(Color::Cyan)),
                Span::raw(" Page  "),
                Span::styled("g/G", Style::default().fg(Color::Cyan)),
                Span::raw(" Top/Bottom  "),
                Span::styled("s", Style::default().fg(Color::Cyan)),
                Span::raw(" Sort  "),
                Span::styled("r", Style::default().fg(Color::Cyan)),
                Span::raw(" Reverse  "),
                Span::styled("q/Esc", Style::default().fg(Color::Cyan)),
                Span::raw(" Quit"),
            ]))
            .style(Style::default().fg(Color::Gray));
            f.render_widget(footer, chunks[2]);
        })?;

        // Poll terminal input events (100ms timeout keeps UI snappy and responsive)
        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(key) => {
                    if key.modifiers.contains(KeyModifiers::CONTROL)
                        && key.code == KeyCode::Char('c')
                    {
                        break;
                    }
                    match key.code {
                        KeyCode::Char('q') | KeyCode::Esc => break,
                        KeyCode::Down | KeyCode::Char('j') => {
                            move_selection(&mut table_state, rows.len(), 1);
                        }
                        KeyCode::Up | KeyCode::Char('k') => {
                            move_selection(&mut table_state, rows.len(), -1);
                        }
                        KeyCode::PageDown => {
                            move_selection(&mut table_state, rows.len(), last_page_size as isize);
                        }
                        KeyCode::PageUp => {
                            move_selection(
                                &mut table_state,
                                rows.len(),
                                -(last_page_size as isize),
                            );
                        }
                        KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            move_selection(&mut table_state, rows.len(), last_page_size as isize);
                        }
                        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            move_selection(
                                &mut table_state,
                                rows.len(),
                                -(last_page_size as isize),
                            );
                        }
                        KeyCode::Home | KeyCode::Char('g') => {
                            if !rows.is_empty() {
                                table_state.select(Some(0));
                            }
                        }
                        KeyCode::End | KeyCode::Char('G') => {
                            if !rows.is_empty() {
                                table_state.select(Some(rows.len() - 1));
                            }
                        }
                        KeyCode::Char('s') => {
                            sort_by = sort_by.next();
                        }
                        KeyCode::Char('r') => {
                            sort_desc = !sort_desc;
                        }
                        _ => {}
                    }
                }
                Event::Mouse(mouse) => match mouse.kind {
                    MouseEventKind::ScrollDown => {
                        move_selection(&mut table_state, rows.len(), 3);
                    }
                    MouseEventKind::ScrollUp => {
                        move_selection(&mut table_state, rows.len(), -3);
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }

    reader_handle.abort();
    Ok(())
}

fn move_selection(state: &mut TableState, len: usize, delta: isize) {
    if len == 0 {
        state.select(None);
        return;
    }
    let current = state.selected().unwrap_or(0) as isize;
    let next = (current + delta).clamp(0, (len - 1) as isize) as usize;
    state.select(Some(next));
}

fn sort_rows(rows: &mut [ConnectionRow], sort_by: SortBy, desc: bool) {
    rows.sort_by(|a, b| {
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
}

fn format_speed(bytes_per_sec: u64) -> String {
    format!("{}/s", format_bytes(bytes_per_sec))
}

fn format_duration(ms: u64) -> String {
    let total_secs = ms / 1000;
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;

    if hours > 0 {
        format!("{}h {:02}m", hours, mins)
    } else if mins > 0 {
        format!("{}m {:02}s", mins, secs)
    } else {
        format!("{}s", secs)
    }
}
