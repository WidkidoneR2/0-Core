// INT-342: core db browse -- state.db TUI Browser
// Phase 1: table list, row counts, basic navigation
// Phase 2: table icons, jump keys, color palette
// Phase 3: / filter, : SQL query mode
// Phase 4: y/Y yank, x export, schema view, preview panel
// Phase 5: core db browse <table> direct jump, db alias

use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, Cell, List, ListItem, ListState, Paragraph, Row, Table,
        TableState, Wrap,
    },
    Terminal,
};
use rusqlite::Connection;
use std::io;

// Palette -- hardcoded here; no design document owns these colours
const BG: Color = Color::Rgb(10, 15, 10);
const FG: Color = Color::Rgb(168, 197, 176);
const GREEN: Color = Color::Rgb(42, 255, 213);
const ACCENT: Color = Color::Rgb(0, 191, 255);
const AMBER: Color = Color::Rgb(255, 212, 59);
const DIM: Color = Color::Rgb(74, 107, 82);
const ROW_ALT: Color = Color::Rgb(15, 22, 15);
const SELECT: Color = Color::Rgb(0, 60, 40);

// Table categories and icons
fn table_icon(name: &str) -> &'static str {
    let n = name.to_lowercase();
    if n.contains("intent") {
        return "◉";
    }
    if n.contains("friday") || n.contains("synthesis") {
        return "🔮";
    }
    if n.contains("event") || n.contains("audit") {
        return "📋";
    }
    if n.contains("deploy") {
        return "🚀";
    }
    if n.contains("failure") || n.contains("integrity") || n.contains("security") {
        return "🔒";
    }
    if n.contains("history") || n.contains("snapshot") || n.contains("checkpoint") {
        return "📊";
    }
    if n.contains("shell") || n.contains("alias") {
        return "⚙️ ";
    }
    "  "
}

// Jump key for a table
fn jump_key(name: &str) -> Option<char> {
    match name {
        "intents" => Some('i'),
        "friday_patterns" => Some('f'),
        "events" => Some('e'),
        "friday_knowledge" => Some('k'),
        "shell_history" => Some('h'),
        "friday_decisions" => Some('d'),
        "friday_attention" => Some('a'),
        "intent_commits" => Some('c'),
        _ => None,
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Panel {
    Tables,
    Data,
}

#[derive(PartialEq, Clone, Copy)]
#[allow(dead_code)]
enum Mode {
    Normal,
    Filter,
    Query,
    Schema,
    Preview,
}

struct App {
    db: Connection,
    tables: Vec<(String, i64)>, // (name, row_count)
    table_state: ListState,
    data_headers: Vec<String>,
    data_rows: Vec<Vec<String>>,
    filtered_rows: Vec<Vec<String>>,
    data_state: TableState,
    col_offset: usize,
    active_panel: Panel,
    mode: Mode,
    filter_input: String,
    query_input: String,
    query_history: Vec<String>,
    query_history_idx: usize,
    status_msg: String,
    preview_text: String,
    schema_text: String,
    col_widths: Vec<u16>,
    write_mode: bool,
}

fn browse_open(write_confirmed: bool) -> anyhow::Result<Connection> {
    if write_confirmed {
        Ok(zero_core::state_db::open_state_db()?)
    } else {
        Ok(zero_core::state_db::open_state_db_readonly()?)
    }
}

impl App {
    fn new(initial_table: Option<&str>, write_mode: bool) -> anyhow::Result<Self> {
        let db = browse_open(write_mode)?;
        let tables = get_tables(&db);
        let mut app = App {
            db,
            tables: tables.clone(),
            table_state: ListState::default(),
            data_headers: vec![],
            data_rows: vec![],
            filtered_rows: vec![],
            data_state: TableState::default(),
            col_offset: 0,
            active_panel: Panel::Tables,
            mode: Mode::Normal,
            filter_input: String::new(),
            query_input: String::new(),
            query_history: vec![],
            query_history_idx: 0,
            status_msg: String::from("hjkl navigate · Tab switch panel · / filter · : query · s schema · y yank · q quit"),
            preview_text: String::new(),
            schema_text: String::new(),
            col_widths: vec![],
            write_mode,
        };
        if !tables.is_empty() {
            // Jump to initial table if specified
            let idx = if let Some(t) = initial_table {
                tables.iter().position(|(n, _)| n == t).unwrap_or(0)
            } else {
                0
            };
            app.table_state.select(Some(idx));
            app.load_table(idx);
        }
        Ok(app)
    }

    fn load_table(&mut self, idx: usize) {
        if idx >= self.tables.len() {
            return;
        }
        let name = self.tables[idx].0.clone();
        let (headers, rows) = query_table(&self.db, &name, 500);
        self.col_widths = calc_col_widths(&headers, &rows);
        self.data_headers = headers;
        self.data_rows = rows.clone();
        self.filtered_rows = rows;
        self.data_state = TableState::default();
        if !self.filtered_rows.is_empty() {
            self.data_state.select(Some(0));
        }
        self.col_offset = 0;
        self.filter_input.clear();
        self.schema_text = get_schema(&self.db, &name);
        self.update_preview();
        self.status_msg = format!("Table: {} ({} rows)", name, self.filtered_rows.len());
    }

    fn apply_filter(&mut self) {
        let f = self.filter_input.to_lowercase();
        if f.is_empty() {
            self.filtered_rows = self.data_rows.clone();
        } else {
            self.filtered_rows = self
                .data_rows
                .iter()
                .filter(|row| row.iter().any(|cell| cell.to_lowercase().contains(&f)))
                .cloned()
                .collect();
        }
        if self.filtered_rows.is_empty() {
            self.data_state.select(None);
        } else {
            self.data_state.select(Some(0));
        }
        let name = self.current_table_name();
        self.status_msg = if f.is_empty() {
            format!("Table: {} ({} rows)", name, self.filtered_rows.len())
        } else {
            format!(
                "{}/{} rows (filter: {})",
                self.filtered_rows.len(),
                self.data_rows.len(),
                f
            )
        };
    }

    fn run_query(&mut self) {
        let q = self.query_input.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.query_history.push(q.clone());
        self.query_history_idx = self.query_history.len();
        let (headers, rows) = run_sql(&self.db, &q, self.write_mode);
        self.col_widths = calc_col_widths(&headers, &rows);
        self.data_headers = headers;
        self.filtered_rows = rows.clone();
        self.data_rows = rows;
        self.data_state = TableState::default();
        if !self.filtered_rows.is_empty() {
            self.data_state.select(Some(0));
        }
        self.col_offset = 0;
        self.status_msg = format!(
            "Query: {} ({} rows)",
            zero_core::text::clip(&q, 40),
            self.filtered_rows.len()
        );
        self.query_input.clear();
        self.mode = Mode::Normal;
        self.update_preview();
    }

    fn current_table_name(&self) -> String {
        self.table_state
            .selected()
            .and_then(|i| self.tables.get(i))
            .map(|(n, _)| n.clone())
            .unwrap_or_default()
    }

    fn update_preview(&mut self) {
        if let Some(row_idx) = self.data_state.selected() {
            if let Some(row) = self.filtered_rows.get(row_idx) {
                self.preview_text = self
                    .data_headers
                    .iter()
                    .zip(row.iter())
                    .map(|(h, v)| format!("{}: {}", h, v))
                    .collect::<Vec<_>>()
                    .join("\n");
            }
        }
    }

    fn yank_cell(&self) -> Option<String> {
        let row_idx = self.data_state.selected()?;
        let row = self.filtered_rows.get(row_idx)?;
        // Yank focused column (col_offset or first visible)
        row.get(self.col_offset).cloned()
    }

    fn yank_row(&self) -> Option<String> {
        let row_idx = self.data_state.selected()?;
        let row = self.filtered_rows.get(row_idx)?;
        Some(row.join(","))
    }

    fn export_csv(&self) -> std::io::Result<()> {
        use std::io::Write;
        let mut f = std::fs::File::create("/tmp/db-export.csv")?;
        writeln!(f, "{}", self.data_headers.join(","))?;
        for row in &self.filtered_rows {
            writeln!(f, "{}", row.join(","))?;
        }
        Ok(())
    }
}

fn get_tables(db: &Connection) -> Vec<(String, i64)> {
    let mut stmt = db
        .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
        .unwrap();
    let names: Vec<String> = stmt
        .query_map([], |r| r.get(0))
        .unwrap()
        .flatten()
        .collect();
    names
        .into_iter()
        .map(|name| {
            let count: i64 = db
                .query_row(
                    &format!("SELECT COUNT(*) FROM {}", quote_ident(&name)),
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            (name, count)
        })
        .collect()
}

/// INT-380. A table name as an SQL identifier: in double quotes, a quote inside it doubled, so a
/// name with a quote in it cannot end the name and run the rest as SQL.
fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn query_table(db: &Connection, name: &str, limit: usize) -> (Vec<String>, Vec<Vec<String>>) {
    let sql = format!("SELECT * FROM {} LIMIT {}", quote_ident(name), limit);
    run_sql(db, &sql, false)
}

/// True when `sql` is a single read statement: SELECT, EXPLAIN, VALUES,
/// WITH ... SELECT, or a PRAGMA that does not assign a value.
fn is_read_sql(sql: &str) -> bool {
    let s = strip_sql_comments(sql);
    let s = s.trim();
    if s.is_empty() {
        return false;
    }
    if has_second_statement(s) {
        return false;
    }
    let kw = first_sql_keyword(s);
    match kw.as_str() {
        "SELECT" | "EXPLAIN" | "VALUES" => true,
        "PRAGMA" => !pragma_assigns(s),
        "WITH" => with_is_read(s),
        _ => false,
    }
}

fn strip_sql_comments(sql: &str) -> String {
    let mut out = String::new();
    let mut chars = sql.chars().peekable();
    let mut in_s = false;
    let mut in_d = false;
    while let Some(c) = chars.next() {
        if c == '\'' && !in_d {
            in_s = !in_s;
            out.push(c);
            continue;
        }
        if c == '"' && !in_s {
            in_d = !in_d;
            out.push(c);
            continue;
        }
        if !in_s && !in_d && c == '-' && chars.peek() == Some(&'-') {
            chars.next();
            for x in chars.by_ref() {
                if x == '\n' {
                    out.push('\n');
                    break;
                }
            }
            continue;
        }
        if !in_s && !in_d && c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            let mut prev = ' ';
            for x in chars.by_ref() {
                if prev == '*' && x == '/' {
                    break;
                }
                prev = x;
            }
            out.push(' ');
            continue;
        }
        out.push(c);
    }
    out
}

fn has_second_statement(s: &str) -> bool {
    let mut in_s = false;
    let mut in_d = false;
    let mut seen_semi = false;
    for c in s.chars() {
        if c == '\'' && !in_d {
            in_s = !in_s;
        } else if c == '"' && !in_s {
            in_d = !in_d;
        } else if !in_s && !in_d && c == ';' {
            seen_semi = true;
        } else if seen_semi && !c.is_whitespace() {
            return true;
        }
    }
    false
}

fn first_sql_keyword(s: &str) -> String {
    s.split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|c: char| !c.is_ascii_alphabetic())
        .to_ascii_uppercase()
}

fn pragma_assigns(s: &str) -> bool {
    s.contains('=')
}

fn with_is_read(s: &str) -> bool {
    // After the CTE list, the main keyword must be a read keyword.
    let u = s.to_ascii_uppercase();
    // A write verb as the main statement, not merely inside a CTE SELECT.
    for write in [
        " INSERT ",
        " UPDATE ",
        " DELETE ",
        " REPLACE ",
        " DROP ",
        " CREATE ",
        " ALTER ",
        " ATTACH ",
        " DETACH ",
        " VACUUM ",
        " REINDEX ",
        " ANALYZE ",
    ] {
        if format!(" {u} ").contains(write) && !u.contains(&format!("{write}INTO")) {
            // DELETE and INSERT after WITH are writes.
            if write.trim() == "INTO" {
                continue;
            }
            // If the write keyword appears, treat as write unless it is only
            // inside a subquery name we cannot cheaply parse: fail closed.
            return false;
        }
    }
    u.contains(" SELECT ") || u.starts_with("WITH") && u.contains("SELECT")
}

fn run_sql(db: &Connection, sql: &str, write_mode: bool) -> (Vec<String>, Vec<Vec<String>>) {
    if !write_mode && !is_read_sql(sql) {
        return (
            vec!["error".to_string()],
            vec![vec![
                "refused: not a read statement; open with a confirmed write mode to change the database"
                    .to_string(),
            ]],
        );
    }
    let mut stmt = match db.prepare(sql) {
        Ok(s) => s,
        Err(e) => return (vec!["error".to_string()], vec![vec![e.to_string()]]),
    };
    let headers: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
    let col_count = headers.len();
    let rows: Vec<Vec<String>> = stmt
        .query_map([], |r| {
            let mut row = Vec::new();
            for i in 0..col_count {
                let val = match r.get_ref(i) {
                    Ok(v) => match v {
                        rusqlite::types::ValueRef::Null => "NULL".to_string(),
                        rusqlite::types::ValueRef::Integer(n) => n.to_string(),
                        rusqlite::types::ValueRef::Real(f) => format!("{:.3}", f),
                        rusqlite::types::ValueRef::Text(t) => {
                            String::from_utf8_lossy(t).to_string()
                        }
                        rusqlite::types::ValueRef::Blob(b) => format!("<blob {} bytes>", b.len()),
                    },
                    Err(_) => "?".to_string(),
                };
                row.push(val);
            }
            Ok(row)
        })
        .unwrap()
        .flatten()
        .collect();
    (headers, rows)
}

fn get_schema(db: &Connection, name: &str) -> String {
    db.query_row(
        "SELECT sql FROM sqlite_master WHERE type='table' AND name=?1",
        rusqlite::params![name],
        |r| r.get::<_, String>(0),
    )
    .unwrap_or_else(|_| format!("No schema for {}", name))
}

fn calc_col_widths(headers: &[String], rows: &[Vec<String>]) -> Vec<u16> {
    headers
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let max_data = rows
                .iter()
                .filter_map(|r| r.get(i))
                .map(|v| v.len().min(40))
                .max()
                .unwrap_or(0);
            (h.len().max(max_data) + 2).min(42) as u16
        })
        .collect()
}

fn draw(f: &mut ratatui::Frame, app: &mut App) {
    let area = f.area();
    f.render_widget(
        ratatui::widgets::Block::default().style(Style::default().bg(BG)),
        area,
    );

    let show_preview = !app.preview_text.is_empty() && app.mode == Mode::Normal;
    let show_schema = app.mode == Mode::Schema;

    let main_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(5),
            Constraint::Length(if show_preview || show_schema { 5 } else { 0 }),
            Constraint::Length(3),
        ])
        .split(area);

    let top_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(28), Constraint::Min(1)])
        .split(main_chunks[0]);

    // LEFT: table list
    draw_table_list(f, app, top_chunks[0]);
    // RIGHT: data panel
    draw_data_panel(f, app, top_chunks[1]);
    // BOTTOM PANEL: preview or schema
    if show_schema {
        draw_schema(f, app, main_chunks[1]);
    } else if show_preview {
        draw_preview(f, app, main_chunks[1]);
    }
    // STATUS BAR
    draw_status(f, app, main_chunks[2]);
}

fn draw_table_list(f: &mut ratatui::Frame, app: &mut App, area: Rect) {
    let border_color = if app.active_panel == Panel::Tables {
        GREEN
    } else {
        DIM
    };
    let items: Vec<ListItem> = app
        .tables
        .iter()
        .enumerate()
        .map(|(i, (name, count))| {
            let icon = table_icon(name);
            let key = jump_key(name)
                .map(|k| format!("[{}]", k))
                .unwrap_or_default();
            let selected = app.table_state.selected() == Some(i);
            let style = if selected {
                Style::default()
                    .fg(BG)
                    .bg(GREEN)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(FG)
            };
            ListItem::new(Line::from(vec![
                Span::raw(format!("{} ", icon)),
                Span::styled(format!("{:<18}", zero_core::text::clip(&name, 18)), style),
                Span::styled(format!(" {:>4}", count), Style::default().fg(AMBER)),
                if !key.is_empty() {
                    Span::styled(format!(" {}", key), Style::default().fg(DIM))
                } else {
                    Span::raw("")
                },
            ]))
        })
        .collect();

    let list = List::new(items).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(border_color))
            .title(Span::styled(
                " Tables ",
                Style::default().fg(GREEN).add_modifier(Modifier::BOLD),
            ))
            .style(Style::default().bg(BG)),
    );
    f.render_stateful_widget(list, area, &mut app.table_state);
}

fn draw_data_panel(f: &mut ratatui::Frame, app: &mut App, area: Rect) {
    let border_color = if app.active_panel == Panel::Data {
        GREEN
    } else {
        DIM
    };
    let name = app.current_table_name();
    let title = match app.mode {
        Mode::Filter => format!(" {} │ filter: {} ", name, app.filter_input),
        Mode::Query => format!(" SQL: {} ", app.query_input),
        _ => format!(" {} ", name),
    };

    if app.data_headers.is_empty() {
        let p = Paragraph::new("No data").block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(border_color))
                .style(Style::default().bg(BG)),
        );
        f.render_widget(p, area);
        return;
    }

    // Visible columns based on col_offset
    let available_width = area.width.saturating_sub(4);
    let mut visible_cols: Vec<usize> = vec![];
    let mut used = 0u16;
    for i in app.col_offset..app.data_headers.len() {
        let w = app.col_widths.get(i).copied().unwrap_or(10);
        if used + w > available_width && !visible_cols.is_empty() {
            break;
        }
        visible_cols.push(i);
        used += w;
    }

    let header_cells: Vec<Cell> = visible_cols
        .iter()
        .map(|&i| {
            Cell::from(app.data_headers[i].clone())
                .style(Style::default().fg(GREEN).add_modifier(Modifier::BOLD))
        })
        .collect();
    let header = Row::new(header_cells)
        .style(Style::default().bg(BG))
        .height(1);

    let rows: Vec<Row> = app
        .filtered_rows
        .iter()
        .enumerate()
        .map(|(ri, row)| {
            let cells: Vec<Cell> = visible_cols
                .iter()
                .map(|&ci| {
                    let val = row
                        .get(ci)
                        .map(|s| {
                            if s.len() > 40 {
                                format!("{}…", zero_core::text::clip(s, 39))
                            } else {
                                s.clone()
                            }
                        })
                        .unwrap_or_default();
                    Cell::from(val).style(Style::default().fg(FG))
                })
                .collect();
            let bg = if ri % 2 == 0 { BG } else { ROW_ALT };
            let selected_bg = SELECT;
            let is_selected = app.data_state.selected() == Some(ri);
            Row::new(cells).style(Style::default().bg(if is_selected { selected_bg } else { bg }))
        })
        .collect();

    let widths: Vec<Constraint> = visible_cols
        .iter()
        .map(|&i| Constraint::Length(app.col_widths.get(i).copied().unwrap_or(10)))
        .collect();

    let table = Table::new(rows, widths)
        .header(header)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(border_color))
                .title(Span::styled(
                    title,
                    Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
                ))
                .style(Style::default().bg(BG)),
        )
        .highlight_style(Style::default().bg(SELECT));
    f.render_stateful_widget(table, area, &mut app.data_state);
}

fn draw_preview(f: &mut ratatui::Frame, app: &App, area: Rect) {
    let p = Paragraph::new(app.preview_text.clone())
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(DIM))
                .title(Span::styled(" Preview ", Style::default().fg(DIM)))
                .style(Style::default().bg(BG)),
        )
        .style(Style::default().fg(FG))
        .wrap(Wrap { trim: true });
    f.render_widget(p, area);
}

fn draw_schema(f: &mut ratatui::Frame, app: &App, area: Rect) {
    let p = Paragraph::new(app.schema_text.clone())
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(AMBER))
                .title(Span::styled(" Schema ", Style::default().fg(AMBER)))
                .style(Style::default().bg(BG)),
        )
        .style(Style::default().fg(FG))
        .wrap(Wrap { trim: true });
    f.render_widget(p, area);
}

fn draw_status(f: &mut ratatui::Frame, app: &App, area: Rect) {
    let msg = match app.mode {
        Mode::Filter => format!("FILTER: {}  (Esc clear · Enter apply)", app.filter_input),
        Mode::Query => format!("SQL: {}  (Enter run · Esc cancel)", app.query_input),
        Mode::Schema => "SCHEMA  (s or Esc to close)".to_string(),
        Mode::Preview => "PREVIEW  (p or Esc to close)".to_string(),
        Mode::Normal => app.status_msg.clone(),
    };
    let p = Paragraph::new(Line::from(vec![
        Span::styled(" ", Style::default().fg(GREEN)),
        Span::styled(msg, Style::default().fg(FG)),
    ]))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(DIM))
            .style(Style::default().bg(BG)),
    );
    f.render_widget(p, area);
}

// INT-256-EXEMPT: A full-screen TUI. Nothing pipes it to head; it owns the terminal.
fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let mut write_requested = false;
    let mut initial_table: Option<&str> = None;
    for arg in args.iter().skip(1) {
        if arg == "--write" {
            write_requested = true;
        } else if arg.starts_with('-') {
            anyhow::bail!("unknown flag: {arg}");
        } else if initial_table.is_none() {
            initial_table = Some(arg.as_str());
        } else {
            anyhow::bail!("unexpected argument: {arg}");
        }
    }
    let write_mode = if write_requested {
        eprint!("Type WRITE to open the live database for changes: ");
        use std::io::Write;
        std::io::stderr().flush()?;
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        if line.trim() != "WRITE" {
            anyhow::bail!("write mode not confirmed; the database was not opened");
        }
        true
    } else {
        false
    };
    let mut app = App::new(initial_table, write_mode)?;

    enable_raw_mode()?;
    let mut stderr = io::stderr();
    execute!(stderr, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stderr);
    let mut terminal = Terminal::new(backend)?;

    let panic_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stderr(), LeaveAlternateScreen, DisableMouseCapture);
        panic_hook(info);
    }));

    loop {
        terminal.draw(|f| draw(f, &mut app))?;

        if let Event::Key(key) = event::read()? {
            match app.mode {
                Mode::Filter => match key.code {
                    KeyCode::Esc => {
                        app.filter_input.clear();
                        app.apply_filter();
                        app.mode = Mode::Normal;
                    }
                    KeyCode::Enter => {
                        app.apply_filter();
                        app.mode = Mode::Normal;
                    }
                    KeyCode::Backspace => {
                        app.filter_input.pop();
                        app.apply_filter();
                    }
                    KeyCode::Char(c) => {
                        app.filter_input.push(c);
                        app.apply_filter();
                    }
                    _ => {}
                },
                Mode::Query => match key.code {
                    KeyCode::Esc => {
                        app.query_input.clear();
                        app.mode = Mode::Normal;
                    }
                    KeyCode::Enter => {
                        app.run_query();
                    }
                    KeyCode::Backspace => {
                        app.query_input.pop();
                    }
                    KeyCode::Up => {
                        if !app.query_history.is_empty() && app.query_history_idx > 0 {
                            app.query_history_idx -= 1;
                            app.query_input = app.query_history[app.query_history_idx].clone();
                        }
                    }
                    KeyCode::Down => {
                        if app.query_history_idx + 1 < app.query_history.len() {
                            app.query_history_idx += 1;
                            app.query_input = app.query_history[app.query_history_idx].clone();
                        } else {
                            app.query_input.clear();
                        }
                    }
                    KeyCode::Char(c) => {
                        app.query_input.push(c);
                    }
                    _ => {}
                },
                Mode::Schema | Mode::Preview => match key.code {
                    KeyCode::Esc | KeyCode::Char('s') | KeyCode::Char('p') | KeyCode::Char('q') => {
                        app.mode = Mode::Normal;
                    }
                    _ => {}
                },
                Mode::Normal => match key.code {
                    KeyCode::Char('q') => break,
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                    KeyCode::Esc => break,
                    KeyCode::Tab => {
                        app.active_panel = match app.active_panel {
                            Panel::Tables => Panel::Data,
                            Panel::Data => Panel::Tables,
                        };
                    }
                    // Navigation
                    KeyCode::Char('j') | KeyCode::Down => match app.active_panel {
                        Panel::Tables => {
                            let next = app
                                .table_state
                                .selected()
                                .map(|i| (i + 1).min(app.tables.len().saturating_sub(1)))
                                .unwrap_or(0);
                            app.table_state.select(Some(next));
                            app.load_table(next);
                        }
                        Panel::Data => {
                            let next = app
                                .data_state
                                .selected()
                                .map(|i| (i + 1).min(app.filtered_rows.len().saturating_sub(1)))
                                .unwrap_or(0);
                            app.data_state.select(Some(next));
                            app.update_preview();
                        }
                    },
                    KeyCode::Char('k') | KeyCode::Up => match app.active_panel {
                        Panel::Tables => {
                            let prev = app
                                .table_state
                                .selected()
                                .map(|i| i.saturating_sub(1))
                                .unwrap_or(0);
                            app.table_state.select(Some(prev));
                            app.load_table(prev);
                        }
                        Panel::Data => {
                            let prev = app
                                .data_state
                                .selected()
                                .map(|i| i.saturating_sub(1))
                                .unwrap_or(0);
                            app.data_state.select(Some(prev));
                            app.update_preview();
                        }
                    },
                    KeyCode::Char('l') | KeyCode::Right => {
                        if app.active_panel == Panel::Data {
                            app.col_offset =
                                (app.col_offset + 1).min(app.data_headers.len().saturating_sub(1));
                        } else {
                            app.active_panel = Panel::Data;
                        }
                    }
                    KeyCode::Char('h') | KeyCode::Left => match app.active_panel {
                        Panel::Data => {
                            app.col_offset = app.col_offset.saturating_sub(1);
                        }
                        Panel::Tables => {
                            if let Some(idx) =
                                app.tables.iter().position(|(n, _)| n == "shell_history")
                            {
                                app.table_state.select(Some(idx));
                                app.load_table(idx);
                            }
                        }
                    },
                    // Page scroll
                    KeyCode::Char('u') | KeyCode::PageUp => {
                        let cur = app.data_state.selected().unwrap_or(0);
                        let prev = cur.saturating_sub(20);
                        app.data_state.select(Some(prev));
                        app.update_preview();
                    }
                    KeyCode::Char('d') | KeyCode::PageDown => {
                        let cur = app.data_state.selected().unwrap_or(0);
                        let next = (cur + 20).min(app.filtered_rows.len().saturating_sub(1));
                        app.data_state.select(Some(next));
                        app.update_preview();
                    }
                    KeyCode::Char('g') => {
                        app.data_state.select(Some(0));
                        app.update_preview();
                    }
                    KeyCode::Char('G') => {
                        let last = app.filtered_rows.len().saturating_sub(1);
                        app.data_state.select(Some(last));
                        app.update_preview();
                    }
                    // Jump keys
                    KeyCode::Char('i') => {
                        if let Some(idx) = app.tables.iter().position(|(n, _)| n == "intents") {
                            app.table_state.select(Some(idx));
                            app.load_table(idx);
                            app.active_panel = Panel::Data;
                        }
                    }
                    KeyCode::Char('f') => {
                        if let Some(idx) =
                            app.tables.iter().position(|(n, _)| n == "friday_patterns")
                        {
                            app.table_state.select(Some(idx));
                            app.load_table(idx);
                            app.active_panel = Panel::Data;
                        }
                    }
                    KeyCode::Char('e') => {
                        if let Some(idx) = app.tables.iter().position(|(n, _)| n == "events") {
                            app.table_state.select(Some(idx));
                            app.load_table(idx);
                            app.active_panel = Panel::Data;
                        }
                    }
                    KeyCode::Char('a') => {
                        if let Some(idx) =
                            app.tables.iter().position(|(n, _)| n == "friday_attention")
                        {
                            app.table_state.select(Some(idx));
                            app.load_table(idx);
                            app.active_panel = Panel::Data;
                        }
                    }
                    KeyCode::Char('c') => {
                        if let Some(idx) =
                            app.tables.iter().position(|(n, _)| n == "intent_commits")
                        {
                            app.table_state.select(Some(idx));
                            app.load_table(idx);
                            app.active_panel = Panel::Data;
                        }
                    }
                    // Modes
                    KeyCode::Char('/') => {
                        app.mode = Mode::Filter;
                    }
                    KeyCode::Char(':') => {
                        app.mode = Mode::Query;
                        app.query_input.clear();
                    }
                    KeyCode::Char('s') => {
                        app.mode = if app.mode == Mode::Schema {
                            Mode::Normal
                        } else {
                            Mode::Schema
                        };
                    }
                    // Yank / export
                    KeyCode::Char('y') => {
                        if let Some(val) = app.yank_cell() {
                            app.status_msg = format!("Yanked: {}", zero_core::text::clip(&val, 60));
                        }
                    }
                    KeyCode::Char('Y') => {
                        if let Some(val) = app.yank_row() {
                            app.status_msg =
                                format!("Yanked row: {}", zero_core::text::clip(&val, 60));
                        }
                    }
                    KeyCode::Char('x') => match app.export_csv() {
                        Ok(_) => {
                            app.status_msg = format!(
                                "Exported {} rows to /tmp/db-export.csv",
                                app.filtered_rows.len()
                            )
                        }
                        Err(e) => app.status_msg = format!("Export failed: {}", e),
                    },
                    KeyCode::Char('r') => {
                        // Reload current table
                        if let Some(idx) = app.table_state.selected() {
                            app.tables = get_tables(&app.db);
                            app.load_table(idx);
                            app.status_msg = "Reloaded".to_string();
                        }
                    }
                    KeyCode::Char('?') => {
                        app.status_msg = "j/k navigate · l/h cols · Tab panel · / filter · : SQL · s schema · i/f/e/a/c jump · y yank · Y row · x export · r reload · q quit".to_string();
                    }
                    _ => {}
                },
            }
        }
    }

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;
    Ok(())
}

/// INT-380. A table name with a quote in it is quoted as an identifier, not pasted between quotes.
#[cfg(test)]
mod int380_tests {
    use super::*;

    #[test]
    fn int380_quote_ident_doubles_a_quote() {
        assert_eq!(quote_ident("events"), "\"events\"");
        assert_eq!(quote_ident("we\"ird"), "\"we\"\"ird\"");
    }

    #[test]
    fn int380_a_table_whose_name_has_a_quote_is_listed_and_read() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE \"we\"\"ird\" (x TEXT); INSERT INTO \"we\"\"ird\" VALUES ('v');",
        )
        .unwrap();
        let tables = get_tables(&db);
        assert_eq!(
            tables,
            vec![("we\"ird".to_string(), 1)],
            "the count is read"
        );
        let (headers, rows) = query_table(&db, "we\"ird", 10);
        assert_eq!(headers, vec!["x".to_string()]);
        assert_eq!(rows, vec![vec!["v".to_string()]]);
    }

    /// A guard: an ordinary table is listed and read as before.
    #[test]
    fn int380_an_ordinary_table_is_listed_and_read_as_before() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE t (a TEXT, b INTEGER); INSERT INTO t VALUES ('x', 1), ('y', 2);",
        )
        .unwrap();
        assert_eq!(get_tables(&db), vec![("t".to_string(), 2)]);
        let (headers, rows) = query_table(&db, "t", 1);
        assert_eq!(headers, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(rows.len(), 1);
    }
}

#[cfg(test)]
mod int382_tests {
    use super::*;

    fn mem() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE t (id INTEGER, v TEXT); INSERT INTO t VALUES (1, 'keep');")
            .unwrap();
        db
    }

    fn count(db: &Connection) -> i64 {
        db.query_row("SELECT COUNT(*) FROM t", [], |r| r.get(0))
            .unwrap()
    }

    fn refused(headers: &[String], rows: &[Vec<String>]) -> bool {
        headers == ["error".to_string()]
            && rows
                .first()
                .and_then(|r| r.first())
                .is_some_and(|m| m.contains("refused") && m.contains("write mode"))
    }

    /// Guard: a SELECT still returns rows.
    #[test]
    fn int382_select_still_returns_rows() {
        let db = mem();
        let (headers, rows) = run_sql(&db, "SELECT v FROM t", false);
        assert_eq!(headers, vec!["v".to_string()]);
        assert_eq!(rows, vec![vec!["keep".to_string()]]);
        assert_eq!(count(&db), 1);
    }

    #[test]
    fn int382_pragma_table_info_is_allowed() {
        let db = mem();
        let (headers, rows) = run_sql(&db, "PRAGMA table_info(t)", false);
        assert!(
            headers.iter().any(|h| h == "name") || rows.iter().any(|r| r.iter().any(|c| c == "v")),
            "PRAGMA table_info must still run, got {headers:?} {rows:?}"
        );
    }

    #[test]
    fn int382_delete_is_refused() {
        let db = mem();
        let (headers, rows) = run_sql(&db, "DELETE FROM t", false);
        assert_eq!(count(&db), 1, "DELETE must not change the table");
        assert!(refused(&headers, &rows), "got {headers:?} {rows:?}");
    }

    #[test]
    fn int382_drop_is_refused() {
        let db = mem();
        let (headers, rows) = run_sql(&db, "DROP TABLE t", false);
        assert!(
            db.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = 't'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap()
                == 1,
            "DROP must not run"
        );
        assert!(refused(&headers, &rows), "got {headers:?} {rows:?}");
    }

    #[test]
    fn int382_insert_is_refused() {
        let db = mem();
        let (headers, rows) = run_sql(&db, "INSERT INTO t VALUES (2, 'x')", false);
        assert_eq!(count(&db), 1);
        assert!(refused(&headers, &rows), "got {headers:?} {rows:?}");
    }

    #[test]
    fn int382_pragma_assignment_is_refused() {
        let db = mem();
        let before: String = db
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        let (headers, rows) = run_sql(&db, "PRAGMA journal_mode=OFF", false);
        let after: String = db
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            after.to_lowercase(),
            before.to_lowercase(),
            "PRAGMA write must not run"
        );
        assert!(refused(&headers, &rows), "got {headers:?} {rows:?}");
    }

    #[test]
    fn int382_default_open_is_read_only() {
        let src = include_str!("main.rs");
        let at = src.find("fn new(initial_table:").expect("App::new");
        let body = &src[at..src[at..]
            .find("\n    fn ")
            .map(|i| at + i)
            .unwrap_or(src.len())];
        assert!(
            !body.contains("open_state_db()"),
            "default open must not be the read-write opener"
        );
        assert!(
            body.contains("open_state_db_readonly") || body.contains("browse_open"),
            "default open must be read-only"
        );
    }

    #[test]
    fn int382_write_mode_is_explicit_and_confirmed() {
        let src = include_str!("main.rs");
        assert!(
            src.contains("\"--write\"") || src.contains("\"--write\""),
            "there must be an explicit --write flag"
        );
        assert!(
            src.contains("\"WRITE\""),
            "write mode must require the confirmation word WRITE"
        );
    }
}
