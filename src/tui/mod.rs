// spec §3: TUI UX & internal state machine (main logger + setup).
// All business logic lives in tested modules (db, fuzzy, config); this file is
// the thin terminal shell: screens, keys, rendering.
use std::io::{self, Write};
use std::time::Duration;

use anyhow::Result;
use chrono::{Local, NaiveDate, TimeZone};
use crossterm::{
    event::{self, Event, KeyCode, KeyEvent, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
    Frame, Terminal,
};

use crate::config::{self, Config, Paths};
use crate::db::{self, activities::Activity};
use crate::fuzzy;

/// Outcome of processing one keypress.
enum Flow {
    Continue,
    Quit,
    Exit(String), // message printed after the TUI closes
}

// ---------------------------------------------------------------- main TUI

pub enum Screen {
    /// spec §3.A.1 recovery prompt (D5)
    Recovery {
        activity: Activity,
        input: String,
        error: Option<String>,
    },
    /// spec §3.A.2 smart description backfill (D6)
    Backfill { activity: Activity, input: String },
    Main { step: MainStep },
}

pub enum MainStep {
    Category { selected: usize },
    Participants { input: String, suggestions: Vec<String>, sel: isize },
    Description { input: String },
}

struct App {
    conn: rusqlite::Connection,
    cfg: Config,
    screen: Screen,
    category: String,
    participants: String,
    description: String,
    today_count: i64,
}

fn parse_hhmm(s: &str) -> Option<(u32, u32)> {
    let s = s.trim();
    let mut parts = s.split(':');
    let h: u32 = parts.next()?.trim().parse().ok()?;
    let m: u32 = parts.next()?.trim().parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    if h < 24 && m < 60 {
        Some((h, m))
    } else {
        None
    }
}

fn build_local(date: NaiveDate, h: u32, m: u32) -> Option<chrono::DateTime<Local>> {
    let ndt = date.and_hms_opt(h, m, 0)?;
    Local.from_local_datetime(&ndt).single()
}

impl App {
    fn new(cfg: &Config, paths: &Paths) -> Result<Self> {
        let conn = db::open(&cfg.db_path(paths))?;
        let today = Local::now().format("%Y-%m-%d").to_string();
        let today_count = crate::db::activities::count_today(&conn, &today)?;
        // Startup checks, spec §3.A order: recovery -> backfill -> main form.
        let screen =
            if let Some(act) = crate::db::activities::unfinished_previous_day(&conn, &today)? {
                Screen::Recovery {
                    activity: act,
                    input: String::new(),
                    error: None,
                }
            } else if let Some(act) =
                crate::db::activities::latest_today_without_description(&conn, &today)?
            {
                Screen::Backfill {
                    activity: act,
                    input: String::new(),
                }
            } else {
                Screen::Main {
                    step: MainStep::Category { selected: 0 },
                }
            };
        Ok(Self {
            conn,
            cfg: cfg.clone(),
            screen,
            category: String::new(),
            participants: String::new(),
            description: String::new(),
            today_count,
        })
    }

    /// After recovery/backfill: backfill check, then the main form.
    fn to_next(&mut self) -> Flow {
        let today = Local::now().format("%Y-%m-%d").to_string();
        match crate::db::activities::latest_today_without_description(&self.conn, &today) {
            Ok(Some(act)) => {
                self.screen = Screen::Backfill {
                    activity: act,
                    input: String::new(),
                };
            }
            _ => {
                self.screen = Screen::Main {
                    step: MainStep::Category { selected: 0 },
                };
            }
        }
        Flow::Continue
    }

    fn key(&mut self, k: KeyEvent) -> Flow {
        if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c') {
            return Flow::Quit;
        }
        let in_category = matches!(
            self.screen,
            Screen::Main {
                step: MainStep::Category { .. }
            }
        );
        match k.code {
            KeyCode::Esc => self.escape(),
            KeyCode::Enter => self.enter(),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Tab => self.tab(),
            KeyCode::Up => self.move_sel(-1),
            KeyCode::Down => self.move_sel(1),
            KeyCode::Char('k') if in_category => self.move_sel(-1),
            KeyCode::Char('j') if in_category => self.move_sel(1),
            KeyCode::Char(c) => self.push_char(c),
            _ => Flow::Continue,
        }
    }

    fn escape(&mut self) -> Flow {
        match &self.screen {
            Screen::Recovery { .. } | Screen::Backfill { .. } => self.to_next(),
            Screen::Main {
                step: MainStep::Description { .. },
            } => {
                self.screen = Screen::Main {
                    step: MainStep::Participants {
                        input: String::new(),
                        suggestions: Vec::new(),
                        sel: -1,
                    },
                };
                Flow::Continue
            }
            Screen::Main {
                step: MainStep::Participants { .. },
            } => {
                self.screen = Screen::Main {
                    step: MainStep::Category { selected: 0 },
                };
                Flow::Continue
            }
            Screen::Main {
                step: MainStep::Category { .. },
            } => Flow::Quit,
        }
    }

    fn enter(&mut self) -> Flow {
        match std::mem::replace(&mut self.screen, Screen::Main { step: MainStep::Category { selected: 0 } }) {
            Screen::Recovery { activity, input, .. } => {
                // spec §3.A.1 / D5: set explicit end time on the old session
                match parse_hhmm(&input)
                    .and_then(|(h, m)| build_local(activity.start_time.date_naive(), h, m))
                {
                    Some(end) => {
                        if let Err(e) =
                            crate::db::activities::set_end_time(&self.conn, activity.id, end)
                        {
                            return Flow::Exit(format!("error: {e}"));
                        }
                        self.to_next()
                    }
                    None => {
                        self.screen = Screen::Recovery {
                            activity,
                            input,
                            error: Some("Invalid time, use HH:MM (24h)".to_string()),
                        };
                        Flow::Continue
                    }
                }
            }
            Screen::Backfill { activity, input } => {
                // spec §3.A.2 / D6: Enter to skip when empty
                if !input.trim().is_empty() {
                    if let Err(e) =
                        crate::db::activities::update_description(&self.conn, activity.id, input.trim())
                    {
                        return Flow::Exit(format!("error: {e}"));
                    }
                }
                self.to_next()
            }
            Screen::Main { step } => match step {
                MainStep::Category { selected } => {
                    let cats = self.cfg.selectable_categories();
                    let cat = cats.get(selected).cloned().unwrap_or_default();
                    if cat == "end" {
                        // spec §3.B.1 built-in end (D1): close the day, no row
                        let now = Local::now();
                        match crate::db::activities::end_day(&self.conn, now) {
                            Ok(true) => Flow::Exit(format!("✓ Day ended at {}", now.format("%H:%M"))),
                            Ok(false) => Flow::Exit("Nothing to end.".to_string()),
                            Err(e) => Flow::Exit(format!("error: {e}")),
                        }
                    } else {
                        self.category = cat;
                        self.screen = Screen::Main {
                            step: MainStep::Participants {
                                input: String::new(),
                                suggestions: Vec::new(),
                                sel: -1,
                            },
                        };
                        Flow::Continue
                    }
                }
                MainStep::Participants {
                    input,
                    suggestions,
                    sel,
                } => {
                    // Accept selected suggestion if one is highlighted, else raw input.
                    self.participants = if sel >= 0 && (sel as usize) < suggestions.len() {
                        suggestions[sel as usize].clone()
                    } else {
                        input.trim().to_string()
                    };
                    self.screen = Screen::Main {
                        step: MainStep::Description {
                            input: String::new(),
                        },
                    };
                    Flow::Continue
                }
                MainStep::Description { input } => {
                    // spec §3.B.4: saving closes the previous activity of the day
                    self.description = input.trim().to_string();
                    let now = Local::now();
                    let desc = if self.description.is_empty() {
                        None
                    } else {
                        Some(self.description.as_str())
                    };
                    match crate::db::activities::insert_activity(
                        &self.conn,
                        &self.category,
                        &self.participants,
                        desc,
                        now,
                    ) {
                        Ok(_) => {
                            let mut msg = format!("✓ Logged {} at {}", self.category, now.format("%H:%M"));
                            if !self.participants.is_empty() {
                                msg.push_str(&format!(" with {}", self.participants));
                            }
                            Flow::Exit(msg)
                        }
                        Err(e) => Flow::Exit(format!("error: {e}")),
                    }
                }
            },
        }
    }

    fn backspace(&mut self) -> Flow {
        match &mut self.screen {
            Screen::Recovery { input, .. } => {
                input.pop();
            }
            Screen::Backfill { input, .. } => {
                input.pop();
            }
            Screen::Main { step } => match step {
                MainStep::Participants { input, suggestions, sel } => {
                    input.pop();
                    let names = crate::db::activities::distinct_participants(&self.conn)
                        .unwrap_or_default();
                    *suggestions = fuzzy::rank(&names, input.trim(), 8);
                    *sel = -1;
                }
                MainStep::Description { input } => {
                    input.pop();
                }
                MainStep::Category { .. } => {}
            },
        }
        Flow::Continue
    }

    fn tab(&mut self) -> Flow {
        if let Screen::Main {
            step:
                MainStep::Participants {
                    input,
                    suggestions,
                    sel,
                },
        } = &mut self.screen
        {
            if *sel >= 0 && (*sel as usize) < suggestions.len() {
                *input = suggestions[*sel as usize].clone();
                *sel = -1;
            }
        }
        Flow::Continue
    }

    fn move_sel(&mut self, delta: isize) -> Flow {
        match &mut self.screen {
            Screen::Main {
                step: MainStep::Category { selected },
            } => {
                let n = self.cfg.selectable_categories().len() as isize;
                let cur = *selected as isize + delta;
                *selected = cur.clamp(0, n - 1) as usize;
            }
            Screen::Main {
                step:
                    MainStep::Participants {
                        suggestions, sel, ..
                    },
            } => {
                let n = suggestions.len() as isize;
                if n == 0 {
                    *sel = -1;
                    return Flow::Continue;
                }
                let cur = *sel + delta;
                *sel = if cur < -1 { n - 1 } else { cur.min(n - 1) };
            }
            _ => return Flow::Continue,
        }
        Flow::Continue
    }

    fn push_char(&mut self, c: char) -> Flow {
        match &mut self.screen {
            Screen::Recovery { input, error, .. } => {
                input.push(c);
                *error = None;
            }
            Screen::Backfill { input, .. } => input.push(c),
            Screen::Main { step } => match step {
                MainStep::Category { .. } => {}
                MainStep::Participants {
                    input: field,
                    suggestions,
                    sel,
                } => {
                    field.push(c);
                    let names = crate::db::activities::distinct_participants(&self.conn)
                        .unwrap_or_default();
                    *suggestions = fuzzy::rank(&names, field.trim(), 8);
                    *sel = -1;
                }
                MainStep::Description { input } => input.push(c),
            },
        }
        Flow::Continue
    }

    fn suggestions_for(&self, input: &str) -> Vec<String> {
        if input.trim().is_empty() {
            return Vec::new();
        }
        let names = crate::db::activities::distinct_participants(&self.conn).unwrap_or_default();
        fuzzy::rank(&names, input.trim(), 8)
    }
}

fn render(f: &mut Frame, app: &App) {
    let area = f.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(0)])
        .split(area);
    let now = Local::now();
    let plural = if app.today_count == 1 { "activity" } else { "activities" };
    let header = Paragraph::new(Line::from(vec![
        Span::styled(
            " PAT ",
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!(
            "{}  ·  {} {} logged today",
            now.format("%Y-%m-%d %H:%M"),
            app.today_count,
            plural
        )),
    ]))
    .block(Block::default().borders(Borders::ALL));
    f.render_widget(header, chunks[0]);

    let hint = Style::default().fg(Color::DarkGray);
    let lines: Vec<Line> = match &app.screen {
        Screen::Recovery {
            activity,
            input,
            error,
        } => {
            let mut v = vec![
                Line::from(format!(
                    "Your previous session ('{}' started at {} on {}) was not ended.",
                    activity.category,
                    activity.start_time.format("%H:%M"),
                    activity.start_time.format("%Y-%m-%d"),
                )),
                Line::from("Enter end time (HH:MM):"),
                Line::from(""),
                Line::from(format!("> {input}")),
            ];
            if let Some(e) = error {
                v.push(Line::styled(e.clone(), Style::default().fg(Color::Red)));
            }
            v.push(Line::from(""));
            v.push(Line::styled(
                "Enter: set end time · Esc: leave open and continue",
                hint,
            ));
            v
        }
        Screen::Backfill { activity, input } => vec![
            Line::from(format!(
                "Add a note for your previous '{}' (Enter to skip):",
                activity.category
            )),
            Line::from(""),
            Line::from(format!("> {input}")),
            Line::from(""),
            Line::styled("Enter: save (empty = skip) · Esc: skip", hint),
        ],
        Screen::Main { step } => match step {
            MainStep::Category { selected } => {
                let mut v = Vec::new();
                for (i, cat) in app.cfg.selectable_categories().iter().enumerate() {
                    let cursor = if i == *selected { "❯ " } else { "  " };
                    if cat == "end" {
                        v.push(Line::from(Span::styled(
                            format!("{cursor}{cat}"),
                            Style::default().fg(Color::Red),
                        )));
                    } else {
                        v.push(Line::from(format!("{cursor}{cat}")));
                    }
                }
                v.push(Line::from(""));
                v.push(Line::styled(
                    "↑/↓ or j/k: move · Enter: select · Esc: quit",
                    hint,
                ));
                v
            }
            MainStep::Participants {
                input,
                suggestions,
                sel,
            } => {
                let mut v = vec![
                    Line::from("Participants (optional — fuzzy autocomplete from history):"),
                    Line::from(""),
                    Line::from(format!("> {input}")),
                ];
                if !suggestions.is_empty() {
                    v.push(Line::from(""));
                    for (i, s) in suggestions.iter().enumerate() {
                        let marker = if *sel == i as isize { "❯ " } else { "  " };
                        v.push(Line::from(format!("{marker}{s}")));
                    }
                }
                v.push(Line::from(""));
                v.push(Line::styled(
                    "type to filter · ↑/↓: suggestions · Tab: accept · Enter: confirm · Esc: back",
                    hint,
                ));
                v
            }
            MainStep::Description { input } => vec![
                Line::from("Description (optional):"),
                Line::from(""),
                Line::from(format!("> {input}")),
                Line::from(""),
                Line::styled("Enter: save · Esc: back", hint),
            ],
        },
    };
    let body = Paragraph::new(lines).block(
        Block::default()
            .borders(Borders::ALL)
            .title(" pat "),
    );
    f.render_widget(body, chunks[1]);
}

/// spec §2: bare `pat` opens the interactive TUI.
pub fn run_main(cfg: &Config, paths: &Paths) -> Result<()> {
    enable_raw_mode()?;
    let mut out = io::stdout();
    execute!(out, EnterAlternateScreen)?;
    // Restore terminal on panic so the user's shell is never left broken.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
        hook(info);
    }));
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let mut app = App::new(cfg, paths)?;
    let mut flow = Flow::Continue;
    while !matches!(flow, Flow::Quit | Flow::Exit(_)) {
        terminal.draw(|f| render(f, &app))?;
        if event::poll(Duration::from_millis(150))? {
            if let Event::Key(k) = event::read()? {
                flow = app.key(k);
            }
        }
    }
    execute!(out, LeaveAlternateScreen)?;
    disable_raw_mode()?;
    if let Flow::Exit(msg) = flow {
        println!("{msg}");
    }
    Ok(())
}

// -------------------------------------------------------------- setup TUI

pub enum SetupScreen {
    Categories { selected: usize, mode: CatMode, error: Option<String> },
    DbFolder { mode: DbMode, error: Option<String> },
}

pub enum CatMode {
    None,
    Add(String),
    Rename { idx: usize, text: String },
    ConfirmDelete { idx: usize },
}

pub enum DbMode {
    None,
    Path(String),
    MoveChoice,
}

struct SetupApp {
    cfg: Config,
    paths: Paths,
    screen: SetupScreen,
    /// Set when the new db path is chosen and the old one must be moved/fresh.
    pending_new_db: Option<std::path::PathBuf>,
}

impl SetupApp {
    fn new(cfg: &Config, paths: &Paths) -> Self {
        Self {
            cfg: cfg.clone(),
            paths: paths.clone(),
            screen: SetupScreen::Categories {
                selected: 0,
                mode: CatMode::None,
                error: None,
            },
            pending_new_db: None,
        }
    }

    fn key(&mut self, k: KeyEvent) -> Flow {
        if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c') {
            return Flow::Quit;
        }
        match k.code {
            KeyCode::Esc => self.escape(),
            KeyCode::Enter => self.enter(),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Up => self.move_sel(-1),
            KeyCode::Down => self.move_sel(1),
            KeyCode::Char(c) => self.push_char(c),
            _ => Flow::Continue,
        }
    }

    fn escape(&mut self) -> Flow {
        match &mut self.screen {
            SetupScreen::Categories { mode, error, .. } => {
                *error = None;
                match std::mem::replace(mode, CatMode::None) {
                    CatMode::None => {
                        self.screen = SetupScreen::DbFolder {
                            mode: DbMode::None,
                            error: None,
                        };
                        Flow::Continue
                    }
                    other => {
                        *mode = CatMode::None;
                        let _ = other;
                        Flow::Continue
                    }
                }
            }
            SetupScreen::DbFolder { mode, error } => {
                *error = None;
                match std::mem::replace(mode, DbMode::None) {
                    DbMode::None => Flow::Quit, // leaving setup saves config
                    _ => Flow::Continue,
                }
            }
        }
    }

    fn enter(&mut self) -> Flow {
        match &mut self.screen {
            SetupScreen::Categories { selected, mode, error } => {
                let taken = std::mem::replace(mode, CatMode::None);
                match taken {
                    CatMode::Add(text) => {
                        let name = text.trim().to_string();
                        match config::validate_new_category(&self.cfg, &name) {
                            Ok(()) => {
                                self.cfg.categories.push(name);
                                *error = None;
                                Flow::Continue
                            }
                            Err(e) => {
                                *error = Some(e);
                                Flow::Continue
                            }
                        }
                    }
                    CatMode::Rename { idx, text } => {
                        let name = text.trim().to_string();
                        if name.is_empty()
                            || config::RESERVED_CATEGORIES.contains(&name.as_str())
                            || (name != self.cfg.categories[idx]
                                && self.cfg.categories.iter().any(|c| c == &name))
                        {
                            *error = Some(format!(
                                "invalid name (reserved: {}, duplicates not allowed)",
                                config::RESERVED_CATEGORIES.join(", ")
                            ));
                        } else {
                            self.cfg.categories[idx] = name;
                            *error = None;
                        }
                        Flow::Continue
                    }
                    CatMode::ConfirmDelete { idx } => {
                        self.cfg.categories.remove(idx);
                        *selected = (*selected).min(self.cfg.categories.len().saturating_sub(1));
                        Flow::Continue
                    }
                    CatMode::None => {
                        // Enter on the list starts a rename of the selection
                        if !self.cfg.categories.is_empty() {
                            let idx = *selected;
                            let text = self.cfg.categories[idx].clone();
                            *mode = CatMode::Rename { idx, text };
                        }
                        Flow::Continue
                    }
                }
            }
            SetupScreen::DbFolder { mode, error } => {
                let taken = std::mem::replace(mode, DbMode::None);
                match taken {
                    DbMode::Path(text) => {
                        let folder = text.trim().to_string();
                        if folder.is_empty() {
                            *error = Some("Path cannot be empty".to_string());
                            *mode = DbMode::None;
                            return Flow::Continue;
                        }
                        let new_dir = std::path::PathBuf::from(folder);
                        let new_db = new_dir.join("pat.db");
                        let old_db = self.cfg.db_path(&self.paths);
                        *error = None;
                        if old_db.exists() && old_db != new_db {
                            self.pending_new_db = Some(new_db);
                            *mode = DbMode::MoveChoice;
                        } else {
                            self.cfg.db_path = Some(new_db);
                        }
                        Flow::Continue
                    }
                    DbMode::MoveChoice => {
                        *error = Some("Use m (move) or f (fresh) — not Enter".to_string());
                        *mode = DbMode::MoveChoice;
                        Flow::Continue
                    }
                    DbMode::None => Flow::Continue,
                }
            }
        }
    }

    fn backspace(&mut self) -> Flow {
        match &mut self.screen {
            SetupScreen::Categories { mode, .. } => match mode {
                CatMode::Add(t) => {
                    t.pop();
                }
                CatMode::Rename { text, .. } => {
                    text.pop();
                }
                _ => {}
            },
            SetupScreen::DbFolder { mode, .. } => {
                if let DbMode::Path(t) = mode {
                    t.pop();
                }
            }
        }
        Flow::Continue
    }

    fn move_sel(&mut self, delta: isize) -> Flow {
        if let SetupScreen::Categories { selected, mode: CatMode::None, .. } = &mut self.screen {
            let n = self.cfg.categories.len() as isize;
            if n == 0 {
                return Flow::Continue;
            }
            let cur = *selected as isize + delta;
            *selected = cur.clamp(0, n - 1) as usize;
        }
        Flow::Continue
    }

    fn push_char(&mut self, c: char) -> Flow {
        match &mut self.screen {
            SetupScreen::Categories { selected, mode, error } => {
                // Command keys only when no input is active.
                match mode {
                    CatMode::None => match c {
                        'a' => *mode = CatMode::Add(String::new()),
                        'd' if !self.cfg.categories.is_empty() => {
                            *mode = CatMode::ConfirmDelete { idx: *selected }
                        }
                        'r' if !self.cfg.categories.is_empty() => {
                            let idx = *selected;
                            let text = self.cfg.categories[idx].clone();
                            *mode = CatMode::Rename { idx, text };
                        }
                        'y' if matches!(mode, CatMode::ConfirmDelete { .. }) => {
                            if let CatMode::ConfirmDelete { idx } = mode {
                                self.cfg.categories.remove(*idx);
                                *selected = (*selected).min(self.cfg.categories.len().saturating_sub(1));
                            }
                            *mode = CatMode::None;
                        }
                        'n' if matches!(mode, CatMode::ConfirmDelete { .. }) => {
                            *mode = CatMode::None;
                        }
                        _ => {}
                    },
                    CatMode::Add(t) => t.push(c),
                    CatMode::Rename { text, .. } => text.push(c),
                    CatMode::ConfirmDelete { .. } => match c {
                        'y' => {
                            if let CatMode::ConfirmDelete { idx } = mode {
                                self.cfg.categories.remove(*idx);
                                *selected = (*selected).min(self.cfg.categories.len().saturating_sub(1));
                            }
                            *mode = CatMode::None;
                        }
                        'n' => *mode = CatMode::None,
                        _ => {}
                    },
                }
                if !matches!(mode, CatMode::None) {
                    *error = None;
                }
            }
            SetupScreen::DbFolder { mode, error } => {
                if let DbMode::MoveChoice = mode {
                    match c {
                        'm' => {
                            if let Some(new_db) = self.pending_new_db.take() {
                                let old_db = self.cfg.db_path(&self.paths);
                                match config::move_database(&old_db, &new_db) {
                                    Ok(()) => {
                                        self.cfg.db_path = Some(new_db);
                                        *error = None;
                                    }
                                    Err(e) => *error = Some(format!("move failed: {e}")),
                                }
                            }
                            *mode = DbMode::None;
                        }
                        'f' => {
                            if let Some(new_db) = self.pending_new_db.take() {
                                self.cfg.db_path = Some(new_db);
                            }
                            *error = None;
                            *mode = DbMode::None;
                        }
                        _ => {}
                    }
                    return Flow::Continue;
                }
                if let DbMode::None = mode {
                    if c == 'c' {
                        *mode = DbMode::Path(String::new());
                        *error = None;
                    }
                }
                if let DbMode::Path(t) = mode {
                    t.push(c);
                }
            }
        }
        Flow::Continue
    }
}

fn render_setup(f: &mut Frame, app: &SetupApp) {
    let area = f.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(0)])
        .split(area);
    let header = Paragraph::new(Line::from(vec![
        Span::styled(
            " PAT SETUP ",
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        ),
        Span::raw("categories & database folder"),
    ]))
    .block(Block::default().borders(Borders::ALL));
    f.render_widget(header, chunks[0]);

    let hint = Style::default().fg(Color::DarkGray);
    let err_style = Style::default().fg(Color::Red);
    let mut lines: Vec<Line> = Vec::new();
    match &app.screen {
        SetupScreen::Categories { selected, mode, error } => {
            lines.push(Line::styled("Categories (start/end are system-reserved)", Style::default().add_modifier(Modifier::BOLD)));
            lines.push(Line::from(""));
            for (i, cat) in app.cfg.categories.iter().enumerate() {
                let cursor = if i == *selected { "❯ " } else { "  " };
                lines.push(Line::from(format!("{cursor}{cat}")));
            }
            lines.push(Line::from(""));
            match mode {
                CatMode::None => {
                    lines.push(Line::styled(
                        "a: add · Enter/r: rename · d: delete (y/n) · Esc: database folder",
                        hint,
                    ));
                }
                CatMode::Add(t) => lines.push(Line::from(format!("New category: > {t}"))),
                CatMode::Rename { idx, text } => {
                    lines.push(Line::from(format!(
                        "Rename '{}' to: > {text}",
                        app.cfg.categories.get(*idx).map(|s| s.as_str()).unwrap_or("?")
                    )));
                }
                CatMode::ConfirmDelete { idx } => {
                    let name = app.cfg.categories.get(*idx).map(|s| s.as_str()).unwrap_or("?");
                    lines.push(Line::from(format!("Delete '{name}'? (y/n)")));
                }
            }
            if let Some(e) = error {
                lines.push(Line::styled(e.clone(), err_style));
            }
        }
        SetupScreen::DbFolder { mode, error } => {
            lines.push(Line::styled("Database folder", Style::default().add_modifier(Modifier::BOLD)));
            lines.push(Line::from(""));
            lines.push(Line::from(format!(
                "pat.db: {}",
                app.cfg.db_path(&app.paths).display()
            )));
            lines.push(Line::from(""));
            match mode {
                DbMode::None => lines.push(Line::styled("c: change folder · Esc: save & exit", hint)),
                DbMode::Path(t) => lines.push(Line::from(format!("New folder path: > {t}"))),
                DbMode::MoveChoice => {
                    lines.push(Line::from("Database exists at the old location."));
                    lines.push(Line::from("m: move it   ·   f: start fresh   ·   Esc: cancel"));
                }
            }
            if let Some(e) = error {
                lines.push(Line::styled(e.clone(), err_style));
            }
        }
    }
    let body = Paragraph::new(lines)
        .block(Block::default().borders(Borders::ALL).title(" setup "));
    f.render_widget(body, chunks[1]);
}

/// spec §2/§3.C: `pat setup` — manage categories and the database folder.
pub fn run_setup(cfg: &Config, paths: &Paths) -> Result<()> {
    enable_raw_mode()?;
    let mut out = io::stdout();
    execute!(out, EnterAlternateScreen)?;
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
        hook(info);
    }));
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let mut app = SetupApp::new(cfg, paths);
    let mut flow = Flow::Continue;
    while !matches!(flow, Flow::Quit) {
        terminal.draw(|f| render_setup(f, &app))?;
        if event::poll(Duration::from_millis(150))? {
            if let Event::Key(k) = event::read()? {
                flow = app.key(k);
            }
        }
    }
    execute!(out, LeaveAlternateScreen)?;
    disable_raw_mode()?;
    // Persist config on exit (categories and/or db folder changes).
    app.cfg.save(&app.paths)?;
    let _ = io::stdout().flush();
    println!("✓ Setup saved to {}", app.paths.config_file.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_hhmm_accepts_valid_and_rejects_invalid() {
        // spec §3.A.1: HH:MM 24h input
        assert_eq!(parse_hhmm("18:45"), Some((18, 45)));
        assert_eq!(parse_hhmm("9:05"), Some((9, 5)));
        assert_eq!(parse_hhmm(" 07:30 "), Some((7, 30)));
        assert_eq!(parse_hhmm("24:00"), None);
        assert_eq!(parse_hhmm("12:60"), None);
        assert_eq!(parse_hhmm("abc"), None);
        assert_eq!(parse_hhmm("1:2:3"), None);
        assert_eq!(parse_hhmm(""), None);
    }

    #[test]
    fn build_local_matches_host_timezone_day() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 17).unwrap();
        let end = build_local(d, 18, 45).unwrap();
        assert_eq!(end.format("%Y-%m-%d %H:%M").to_string(), "2026-12-17 18:45");
    }
}
