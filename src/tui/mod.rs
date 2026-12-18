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
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, BorderType, Paragraph},
    Frame, Terminal,
};

use crate::config::{self, Config, Paths};
use crate::db::{self, activities::Activity};
use crate::fuzzy;

/// Visual theme — palette + hash mirrored from the web dashboard
/// (src/frontend/app.js) so a category looks identical in both UIs.
mod theme {
    use ratatui::style::Color;

    pub const PALETTE: [(u8, u8, u8); 8] = [
        (0x4F, 0x8E, 0xF7), // blue
        (0xF7, 0x6E, 0x6E), // red
        (0x5B, 0xC9, 0x8C), // green
        (0xE8, 0xB8, 0x4D), // amber
        (0xB0, 0x7C, 0xE8), // purple
        (0x4D, 0xC3, 0xE8), // cyan
        (0xE8, 0x7C, 0xB0), // pink
        (0x8C, 0xE8, 0x4D), // lime
    ];
    pub const ACCENT: Color = Color::Rgb(0x4F, 0x8E, 0xF7);
    pub const PURPLE: Color = Color::Rgb(0xB0, 0x7C, 0xE8);
    pub const CYAN: Color = Color::Rgb(0x4D, 0xC3, 0xE8);
    pub const DANGER: Color = Color::Rgb(0xF7, 0x6E, 0x6E);
    pub const SUCCESS: Color = Color::Rgb(0x5B, 0xC9, 0x8C);
    pub const WARN: Color = Color::Rgb(0xE8, 0xB8, 0x4D);
    pub const DIM: Color = Color::Rgb(0x6B, 0x76, 0x88);
    pub const FAINT: Color = Color::Rgb(0x45, 0x50, 0x63);
    pub const BORDER: Color = Color::Rgb(0x2A, 0x34, 0x46);
    pub const SEL_BG: Color = Color::Rgb(0x1D, 0x27, 0x38);
    pub const TEXT: Color = Color::Rgb(0xE8, 0xED, 0xF5);

    /// Same hash as the dashboard: categories map to identical colors everywhere.
    pub fn category_color(cat: &str) -> Color {
        let mut h: u32 = 0;
        for c in cat.chars() {
            h = h.wrapping_mul(31).wrapping_add(c as u32);
        }
        let (r, g, b) = PALETTE[(h % PALETTE.len() as u32) as usize];
        Color::Rgb(r, g, b)
    }
}

/// Keybinding hint bar: key in accent bold, description dim, "·" separators.
fn hint_bar(items: &[(&str, &str)]) -> Line<'static> {
    let mut spans = Vec::new();
    for (i, (key, desc)) in items.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled("  ·  ", Style::default().fg(theme::FAINT)));
        }
        spans.push(Span::styled(
            (*key).to_string(),
            Style::default().fg(theme::ACCENT).add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::raw(" "));
        spans.push(Span::styled((*desc).to_string(), Style::default().fg(theme::DIM)));
    }
    Line::from(spans)
}

/// Step indicator for the 3-step main flow.
fn step_bar(current: usize) -> Line<'static> {
    let names = ["Category", "Participants", "Description"];
    let mut spans = vec![Span::styled(
        format!("Step {}/3   ", current + 1),
        Style::default().fg(theme::DIM),
    )];
    for (i, name) in names.iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled("   ", Style::default()));
            spans.push(Span::styled("→", Style::default().fg(theme::FAINT)));
            spans.push(Span::styled("   ", Style::default()));
        }
        if i < current {
            spans.push(Span::styled(
                format!("✓ {name}"),
                Style::default().fg(theme::SUCCESS),
            ));
        } else if i == current {
            spans.push(Span::styled(
                format!("❯ {name}"),
                Style::default()
                    .fg(theme::ACCENT)
                    .add_modifier(Modifier::BOLD),
            ));
        } else {
            spans.push(Span::styled(
                format!("· {name}"),
                Style::default().fg(theme::DIM),
            ));
        }
    }
    Line::from(spans)
}

/// Text input line with prompt + block cursor.
fn input_line(text: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            "> ",
            Style::default().fg(theme::ACCENT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(text.to_string(), Style::default().fg(theme::TEXT)),
        Span::styled("▏", Style::default().fg(theme::ACCENT)),
    ])
}

fn error_line(msg: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled("✗ ", Style::default().fg(theme::DANGER)),
        Span::styled(msg.to_string(), Style::default().fg(theme::DANGER)),
    ])
}

fn section_title(icon: &str, title: &str, icon_color: ratatui::style::Color, sub: Option<&str>) -> Line<'static> {
    let mut spans = vec![
        Span::styled(
            format!("{icon} "),
            Style::default().fg(icon_color).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            title.to_string(),
            Style::default().fg(theme::TEXT).add_modifier(Modifier::BOLD),
        ),
    ];
    if let Some(s) = sub {
        spans.push(Span::styled(
            format!("   {s}"),
            Style::default().fg(theme::DIM),
        ));
    }
    Line::from(spans)
}

fn body_block(title: &str) -> Block<'_> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme::BORDER))
        .title(Span::styled(
            format!(" {title} "),
            Style::default().fg(theme::DIM),
        ))
}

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
    /// Template picker — first screen of the logging flow when templates exist.
    /// Index 0 is always "Skip" (goes to normal category selection).
    Template { selected: usize },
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
            } else if !cfg.templates.is_empty() {
                // Templates exist: they are the first screen of the logging flow.
                Screen::Template { selected: 0 }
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
    fn advance(&mut self) -> Flow {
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
        let in_list = matches!(
            self.screen,
            Screen::Main {
                step: MainStep::Category { .. }
            } | Screen::Template { .. }
        );
        match k.code {
            KeyCode::Esc => self.escape(),
            KeyCode::Enter => self.enter(),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Tab => self.tab(),
            KeyCode::Up => self.move_sel(-1),
            KeyCode::Down => self.move_sel(1),
            KeyCode::Char('k') if in_list => self.move_sel(-1),
            KeyCode::Char('j') if in_list => self.move_sel(1),
            KeyCode::Char(c) => self.push_char(c),
            _ => Flow::Continue,
        }
    }

    /// Skip path: go straight to the main form. A skipped backfill note is
    /// offered again on the next `pat` run (spec §3.B.3: blank descriptions
    /// "can be left blank ... and filled in on the next pat run").
    fn goto_main(&mut self) -> Flow {
        self.screen = Screen::Main {
            step: MainStep::Category { selected: 0 },
        };
        Flow::Continue
    }

    fn escape(&mut self) -> Flow {
        match &self.screen {
            Screen::Recovery { .. } => self.advance(),
            Screen::Backfill { .. } => self.goto_main(),
            Screen::Template { .. } => self.goto_main(),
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
                        self.advance()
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
                // spec §3.A.2 / D6: Enter with empty input skips the note;
                // it is offered again on the next run (spec §3.B.3).
                if input.trim().is_empty() {
                    self.goto_main()
                } else if let Err(e) =
                    crate::db::activities::update_description(&self.conn, activity.id, input.trim())
                {
                    Flow::Exit(format!("error: {e}"))
                } else {
                    self.advance()
                }
            }
            Screen::Template { selected } => {
                if selected == 0 {
                    // Skip: mem::replace already put us on Main/Category.
                    Flow::Continue
                } else if let Some(t) = self.cfg.templates.get(selected - 1).cloned() {
                    // Fixed category + participants; description step is pre-filled.
                    self.category = t.category.clone();
                    self.participants = t.participants.clone();
                    self.screen = Screen::Main {
                        step: MainStep::Description {
                            input: t.description.clone(),
                        },
                    };
                    Flow::Continue
                } else {
                    Flow::Continue
                }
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
            Screen::Template { .. } => {}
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
            && *sel >= 0
            && (*sel as usize) < suggestions.len()
        {
            *input = suggestions[*sel as usize].clone();
            *sel = -1;
        }
        Flow::Continue
    }

    fn move_sel(&mut self, delta: isize) -> Flow {
        match &mut self.screen {
            Screen::Template { selected } => {
                // +1 for the Skip entry.
                let n = (self.cfg.templates.len() + 1) as isize;
                let cur = *selected as isize + delta;
                *selected = cur.clamp(0, n - 1) as usize;
            }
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
            Screen::Template { .. } => {}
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
}

fn screen_label(screen: &Screen) -> &'static str {
    match screen {
        Screen::Recovery { .. } => "recovery · previous session",
        Screen::Backfill { .. } => "backfill · previous note",
        Screen::Template { .. } => "template · pick or skip",
        Screen::Main {
            step: MainStep::Category { .. },
        } => "new activity · category",
        Screen::Main {
            step: MainStep::Participants { .. },
        } => "new activity · participants",
        Screen::Main {
            step: MainStep::Description { .. },
        } => "new activity · description",
    }
}

/// Big ASCII "PAT" banner (ANSI-shadow style, 6 rows), one palette color
/// per letter — like the Hermes TUI's hero header.
fn pat_banner() -> Vec<Line<'static>> {
    const P: [&str; 6] = ["██████╗ ", "██╔══██╗", "██████╔╝", "██╔═══╝ ", "██║     ", "╚═╝     "];
    const A: [&str; 6] = [" █████╗ ", "██╔══██╗", "███████║", "██╔══██║", "██║  ██║", "╚═╝  ╚═╝"];
    const T: [&str; 6] = ["████████╗", "╚══██╔══╝", "   ██║   ", "   ██║   ", "   ██║   ", "   ╚═╝   "];
    (0..6)
        .map(|i| {
            Line::from(vec![
                Span::styled(P[i], Style::default().fg(theme::ACCENT)),
                Span::raw(" "),
                Span::styled(A[i], Style::default().fg(theme::PURPLE)),
                Span::raw(" "),
                Span::styled(T[i], Style::default().fg(theme::CYAN)),
            ])
        })
        .collect()
}

fn render_header(f: &mut Frame, area: Rect, app: &App) {
    let now = Local::now();
    let plural = if app.today_count == 1 {
        "activity"
    } else {
        "activities"
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme::BORDER));
    if area.height >= 8 && area.width >= 46 {
        // Hero header: big ASCII PAT banner with session info beside it.
        let inner = block.inner(area); // compute before the block is moved into render_widget
        f.render_widget(block, area);
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(28), Constraint::Min(0)])
            .split(inner);
        f.render_widget(Paragraph::new(pat_banner()), cols[0]);
        let info = Paragraph::new(vec![
            Line::from(Span::styled(
                "Personal Activity Tracker",
                Style::default().fg(theme::TEXT).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                now.format("%a %Y-%m-%d %H:%M").to_string(),
                Style::default().fg(theme::TEXT),
            )),
            Line::from(Span::styled(
                format!("{} {} logged today", app.today_count, plural),
                Style::default().fg(theme::DIM),
            )),
        ]);
        f.render_widget(info, cols[1]);
    } else {
        // Compact fallback for small terminals.
        let line = Line::from(vec![
            Span::styled(
                "◉ PAT",
                Style::default().fg(theme::ACCENT).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "  Personal Activity Tracker",
                Style::default().fg(theme::DIM),
            ),
            Span::styled(
                format!("     {}   ", now.format("%a %Y-%m-%d %H:%M")),
                Style::default().fg(theme::TEXT),
            ),
            Span::styled(
                format!("·  {} {} today", app.today_count, plural),
                Style::default().fg(theme::DIM),
            ),
        ]);
        f.render_widget(Paragraph::new(line).block(block), area);
    }
}

fn render_footer(f: &mut Frame, area: Rect, label: &str) {
    let line = Line::from(vec![
        Span::styled(
            format!(" {label}"),
            Style::default().fg(theme::DIM),
        ),
        Span::raw("        "),
        Span::styled(
            "Ctrl-C",
            Style::default().fg(theme::ACCENT).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled("quit anywhere", Style::default().fg(theme::DIM)),
    ]);
    f.render_widget(Paragraph::new(line), area);
}

fn render(f: &mut Frame, app: &App) {
    let area = f.area();
    // Hero banner needs 8 rows (6 art + borders); small terminals keep the
    // compact 3-row header. Threshold leaves >= 10 rows for the body + footer.
    let header_h = if area.height >= 19 && area.width >= 46 { 8 } else { 3 };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(header_h), Constraint::Min(0), Constraint::Length(1)])
        .split(area);
    render_header(f, chunks[0], app);
    render_footer(f, chunks[2], screen_label(&app.screen));

    let lines: Vec<Line> = match &app.screen {
        Screen::Recovery {
            activity,
            input,
            error,
        } => {
            let mut v = vec![
                section_title("⚠", "Unfinished session", theme::WARN, None),
                Line::from(""),
                Line::from(vec![
                    Span::styled(
                        format!("● {}  ", activity.category),
                        Style::default().fg(theme::category_color(&activity.category)),
                    ),
                    Span::styled(
                        format!(
                            "started {} · {}",
                            activity.start_time.format("%H:%M"),
                            activity.start_time.format("%Y-%m-%d")
                        ),
                        Style::default().fg(theme::TEXT),
                    ),
                ]),
                Line::from(""),
                Line::styled(
                    "Your previous session was not ended. Enter its end time:",
                    Style::default().fg(theme::DIM),
                ),
                Line::from(""),
                input_line(input),
            ];
            if let Some(e) = error {
                v.push(error_line(e));
            }
            v.push(Line::from(""));
            v.push(hint_bar(&[
                ("Enter", "set end time"),
                ("Esc", "leave open & continue"),
            ]));
            v
        }
        // spec §3.A.2: quick 1-line prompt with the exact spec wording.
        Screen::Backfill { activity, input } => vec![
            Line::from(""),
            Line::styled(
                format!(
                    "Add a note for your previous '{}' (Enter to skip):",
                    activity.category
                ),
                Style::default().fg(theme::TEXT),
            ),
            Line::from(""),
            input_line(input),
        ],
        Screen::Template { selected } => {
            let mut v = vec![
                section_title(
                    "◧",
                    "Template?",
                    theme::ACCENT,
                    Some("fixed category + participants"),
                ),
                Line::from(""),
            ];
            let n = app.cfg.templates.len();
            for i in 0..=n {
                let is_sel = i == *selected;
                let marker = Span::styled(
                    if is_sel { "❯ " } else { "  " },
                    Style::default().fg(if is_sel { theme::ACCENT } else { theme::BORDER }),
                );
                if i == 0 {
                    v.push(Line::from(vec![
                        marker,
                        Span::styled(
                            "Skip — choose category manually",
                            Style::default().fg(if is_sel { theme::TEXT } else { theme::DIM }),
                        ),
                    ]));
                } else {
                    let t = &app.cfg.templates[i - 1];
                    let mut label = format!("{} — {}", t.name, t.category);
                    if !t.participants.is_empty() {
                        label.push_str(&format!(" · {}", t.participants));
                    }
                    v.push(Line::from(vec![
                        marker,
                        Span::styled(
                            label,
                            Style::default().fg(if is_sel { theme::TEXT } else { theme::DIM }),
                        ),
                    ]));
                }
            }
            v.push(Line::from(""));
            v.push(hint_bar(&[("Enter", "select"), ("Esc", "skip")]));
            v
        }
        Screen::Main { step } => match step {
            MainStep::Category { selected } => {
                let mut v = vec![step_bar(0), Line::from("")];
                for (i, cat) in app.cfg.selectable_categories().iter().enumerate() {
                    let is_sel = i == *selected;
                    let mut spans = vec![Span::styled(
                        if is_sel { "❯ " } else { "  " },
                        Style::default().fg(if is_sel {
                            theme::ACCENT
                        } else {
                            theme::BORDER
                        }),
                    )];
                    if cat == "end" {
                        spans.push(Span::styled(
                            "■ ",
                            Style::default().fg(theme::DANGER),
                        ));
                        spans.push(Span::styled(
                            "end",
                            Style::default().fg(theme::DANGER).add_modifier(Modifier::BOLD),
                        ));
                        spans.push(Span::styled(
                            "    close today's session",
                            Style::default().fg(theme::DIM),
                        ));
                    } else {
                        spans.push(Span::styled(
                            "● ",
                            Style::default().fg(theme::category_color(cat)),
                        ));
                        let mut name_style = Style::default().fg(theme::TEXT);
                        if is_sel {
                            name_style = name_style.add_modifier(Modifier::BOLD);
                        }
                        spans.push(Span::styled(cat.clone(), name_style));
                    }
                    let mut line = Line::from(spans);
                    if is_sel {
                        line = line.style(Style::default().bg(theme::SEL_BG));
                    }
                    v.push(line);
                }
                v.push(Line::from(""));
                v.push(hint_bar(&[
                    ("↑/↓ or j/k", "move"),
                    ("Enter", "select"),
                    ("Esc", "quit"),
                ]));
                v
            }
            MainStep::Participants {
                input,
                suggestions,
                sel,
            } => {
                let mut v = vec![
                    step_bar(1),
                    Line::from(""),
                    Line::from(vec![
                        Span::styled("Logging: ", Style::default().fg(theme::DIM)),
                        Span::styled(
                            format!("● {}", app.category),
                            Style::default().fg(theme::category_color(&app.category)),
                        ),
                    ]),
                    Line::from(""),
                    Line::from(vec![
                        Span::styled(
                            "Participants",
                            Style::default().fg(theme::TEXT).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            "  (optional — fuzzy autocomplete from history)",
                            Style::default().fg(theme::DIM),
                        ),
                    ]),
                    Line::from(""),
                    input_line(input),
                ];
                if !suggestions.is_empty() {
                    v.push(Line::from(""));
                    for (i, s) in suggestions.iter().enumerate() {
                        let is_sel = *sel == i as isize;
                        let mut spans = vec![Span::styled(
                            if is_sel { "❯ " } else { "  " },
                            Style::default().fg(if is_sel {
                                theme::ACCENT
                            } else {
                                theme::BORDER
                            }),
                        )];
                        if is_sel {
                            spans.push(Span::styled(
                                "● ",
                                Style::default().fg(theme::category_color(s)),
                            ));
                            spans.push(Span::styled(
                                s.clone(),
                                Style::default().fg(theme::TEXT).add_modifier(Modifier::BOLD),
                            ));
                        } else {
                            spans.push(Span::styled("● ", Style::default().fg(theme::DIM)));
                            spans.push(Span::styled(
                                s.clone(),
                                Style::default().fg(theme::TEXT),
                            ));
                        }
                        let mut line = Line::from(spans);
                        if is_sel {
                            line = line.style(Style::default().bg(theme::SEL_BG));
                        }
                        v.push(line);
                    }
                }
                v.push(Line::from(""));
                v.push(hint_bar(&[
                    ("type", "filter"),
                    ("↑/↓", "suggestions"),
                    ("Tab", "accept"),
                    ("Enter", "confirm"),
                    ("Esc", "back"),
                ]));
                v
            }
            MainStep::Description { input } => {
                let mut head = vec![
                    step_bar(2),
                    Line::from(""),
                    Line::from(vec![
                        Span::styled("Logging: ", Style::default().fg(theme::DIM)),
                        Span::styled(
                            format!("● {}", app.category),
                            Style::default().fg(theme::category_color(&app.category)),
                        ),
                    ]),
                ];
                if !app.participants.is_empty() {
                    head.push(Line::from(vec![
                        Span::styled("With: ", Style::default().fg(theme::DIM)),
                        Span::styled(
                            app.participants.clone(),
                            Style::default().fg(theme::TEXT),
                        ),
                    ]));
                }
                head.push(Line::from(""));
                head.push(Line::from(vec![
                    Span::styled(
                        "Description",
                        Style::default().fg(theme::TEXT).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("  (optional)", Style::default().fg(theme::DIM)),
                ]));
                head.push(Line::from(""));
                head.push(input_line(input));
                head.push(Line::from(""));
                head.push(hint_bar(&[("Enter", "save"), ("Esc", "back")]));
                head
            }
        },
    };
    let body = Paragraph::new(lines).block(body_block(" pat "));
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
        if event::poll(Duration::from_millis(150))? && let Event::Key(k) = event::read()? {
            flow = app.key(k);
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
    Templates { selected: usize, mode: TplMode, error: Option<String> },
    DbFolder { mode: DbMode, error: Option<String> },
}

/// Template management on the setup Templates page.
pub enum TplMode {
    None,
    Add {
        step: TplStep,
        name: String,
        category_idx: usize,
        participants: String,
        description: String,
    },
    ConfirmDelete { idx: usize },
}

pub enum TplStep {
    Name,
    Category,
    Participants,
    Description,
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
            KeyCode::Enter => {
                let on_categories_list =
                    matches!(self.screen, SetupScreen::Categories { mode: CatMode::None, .. });
                let on_templates_list = matches!(
                    self.screen,
                    SetupScreen::Templates {
                        mode: TplMode::None,
                        ..
                    }
                );
                let flow = self.enter();
                if on_categories_list {
                    // Enter on the categories list advances to the templates page.
                    self.screen = SetupScreen::Templates {
                        selected: 0,
                        mode: TplMode::None,
                        error: None,
                    };
                } else if on_templates_list {
                    // Enter on the templates list advances to the database folder page.
                    self.screen = SetupScreen::DbFolder {
                        mode: DbMode::None,
                        error: None,
                    };
                }
                flow
            }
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
                    // Esc with no active input saves and exits (run_setup persists).
                    CatMode::None => Flow::Quit,
                    other => {
                        *mode = CatMode::None;
                        let _ = other;
                        Flow::Continue
                    }
                }
            }
            SetupScreen::Templates { mode, error, .. } => {
                *error = None;
                match std::mem::replace(mode, TplMode::None) {
                    // Esc with no active input saves and exits (run_setup persists).
                    TplMode::None => Flow::Quit,
                    other => {
                        *mode = TplMode::None;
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
                        // Enter on the list itself = "next" (navigation handled in key()).
                        Flow::Continue
                    }
                }
            }
            SetupScreen::Templates { selected, mode, error } => {
                let taken = std::mem::replace(mode, TplMode::None);
                match taken {
                    TplMode::Add {
                        step,
                        name,
                        category_idx,
                        participants,
                        description,
                    } => {
                        let next = match step {
                            TplStep::Name => {
                                if name.trim().is_empty() {
                                    *error = Some("Template name cannot be empty".to_string());
                                    Some(TplStep::Name)
                                } else {
                                    *error = None;
                                    Some(TplStep::Category)
                                }
                            }
                            TplStep::Category => {
                                *error = None;
                                Some(TplStep::Participants)
                            }
                            TplStep::Participants => {
                                *error = None;
                                Some(TplStep::Description)
                            }
                            TplStep::Description => {
                                let category = self
                                    .cfg
                                    .categories
                                    .get(category_idx)
                                    .cloned()
                                    .unwrap_or_default();
                                match config::validate_template(&self.cfg, name.trim(), &category)
                                {
                                    Ok(()) => {
                                        self.cfg.templates.push(config::Template {
                                            name: name.trim().to_string(),
                                            category,
                                            participants: participants.trim().to_string(),
                                            description: description.trim().to_string(),
                                        });
                                        *error = None;
                                        None
                                    }
                                    Err(e) => {
                                        *error = Some(e);
                                        Some(TplStep::Name)
                                    }
                                }
                            }
                        };
                        *mode = match next {
                            Some(s) => TplMode::Add {
                                step: s,
                                name,
                                category_idx,
                                participants,
                                description,
                            },
                            None => TplMode::None,
                        };
                        Flow::Continue
                    }
                    TplMode::ConfirmDelete { idx } => {
                        self.cfg.templates.remove(idx);
                        *selected = (*selected).min(self.cfg.templates.len().saturating_sub(1));
                        *error = None;
                        Flow::Continue
                    }
                    // Enter on the list itself = "next" (navigation handled in key()).
                    TplMode::None => Flow::Continue,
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
                    // Enter (or Esc) with no active input saves and exits.
                    DbMode::None => Flow::Quit,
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
            SetupScreen::Templates { mode, .. } => {
                if let TplMode::Add {
                    step,
                    name,
                    participants,
                    description,
                    ..
                } = mode
                {
                    match step {
                        TplStep::Name => {
                            name.pop();
                        }
                        TplStep::Participants => {
                            participants.pop();
                        }
                        TplStep::Description => {
                            description.pop();
                        }
                        TplStep::Category => {}
                    }
                }
            }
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
        if let SetupScreen::Templates {
            selected,
            mode: TplMode::None,
            ..
        } = &mut self.screen
        {
            let n = self.cfg.templates.len() as isize;
            if n > 0 {
                let cur = *selected as isize + delta;
                *selected = cur.clamp(0, n - 1) as usize;
            }
        }
        if let SetupScreen::Templates {
            mode:
                TplMode::Add {
                    step: TplStep::Category,
                    category_idx,
                    ..
                },
            ..
        } = &mut self.screen
        {
            let n = self.cfg.categories.len() as isize;
            if n > 0 {
                let cur = *category_idx as isize + delta;
                *category_idx = cur.clamp(0, n - 1) as usize;
            }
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
            SetupScreen::Templates { selected, mode, error } => {
                match mode {
                    // Command keys only when no input is active.
                    TplMode::None => match c {
                        'a' => {
                            *mode = TplMode::Add {
                                step: TplStep::Name,
                                name: String::new(),
                                category_idx: 0,
                                participants: String::new(),
                                description: String::new(),
                            }
                        }
                        'd' if !self.cfg.templates.is_empty() => {
                            *mode = TplMode::ConfirmDelete { idx: *selected }
                        }
                        _ => {}
                    },
                    TplMode::Add {
                        step,
                        name,
                        participants,
                        description,
                        ..
                    } => match step {
                        TplStep::Name => name.push(c),
                        TplStep::Participants => participants.push(c),
                        TplStep::Description => description.push(c),
                        TplStep::Category => {}
                    },
                    TplMode::ConfirmDelete { .. } => match c {
                        'y' => {
                            if let TplMode::ConfirmDelete { idx } = mode {
                                self.cfg.templates.remove(*idx);
                                *selected = (*selected)
                                    .min(self.cfg.templates.len().saturating_sub(1));
                            }
                            *mode = TplMode::None;
                        }
                        'n' => *mode = TplMode::None,
                        _ => {}
                    },
                }
                if !matches!(mode, TplMode::None) {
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
                if let DbMode::None = mode && c == 'c' {
                    *mode = DbMode::Path(String::new());
                    *error = None;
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
        .constraints([Constraint::Length(3), Constraint::Min(0), Constraint::Length(1)])
        .split(area);

    // Header
    let header_line = Line::from(vec![
        Span::styled(
            "◉ PAT SETUP",
            Style::default().fg(theme::ACCENT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            "  categories, templates & database folder",
            Style::default().fg(theme::DIM),
        ),
    ]);
    let header_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme::BORDER));
    f.render_widget(Paragraph::new(header_line).block(header_block), chunks[0]);

    let (label, lines) = match &app.screen {
        SetupScreen::Categories { selected, mode, error } => {
            let mut v = vec![
                section_title(
                    "≡",
                    "Categories",
                    theme::ACCENT,
                    Some("start / end are system-reserved"),
                ),
                Line::from(""),
            ];
            for (i, cat) in app.cfg.categories.iter().enumerate() {
                let is_sel = i == *selected;
                let mut spans = vec![Span::styled(
                    if is_sel { "❯ " } else { "  " },
                    Style::default().fg(if is_sel {
                        theme::ACCENT
                    } else {
                        theme::BORDER
                    }),
                )];
                spans.push(Span::styled(
                    "● ",
                    Style::default().fg(theme::category_color(cat)),
                ));
                let mut name_style = Style::default().fg(theme::TEXT);
                if is_sel {
                    name_style = name_style.add_modifier(Modifier::BOLD);
                }
                spans.push(Span::styled(cat.clone(), name_style));
                let mut line = Line::from(spans);
                if is_sel {
                    line = line.style(Style::default().bg(theme::SEL_BG));
                }
                v.push(line);
            }
            v.push(Line::from(""));
            match mode {
                CatMode::None => {
                    v.push(hint_bar(&[
                        ("a", "add"),
                        ("r", "rename"),
                        ("d", "delete (y/n)"),
                        ("Enter", "next"),
                        ("Esc", "save & exit"),
                    ]));
                }
                CatMode::Add(_) => {
                    if let CatMode::Add(t) = mode {
                        v.push(Line::from(vec![
                            Span::styled(
                                "New category   ",
                                Style::default().fg(theme::DIM),
                            ),
                            Span::styled(
                                format!("● {t}"),
                                Style::default().fg(theme::category_color(t)),
                            ),
                            Span::styled("▏", Style::default().fg(theme::ACCENT)),
                        ]));
                        v.push(hint_bar(&[("Enter", "save"), ("Esc", "cancel")]));
                    }
                }
                CatMode::Rename { idx, text } => {
                    let old = app
                        .cfg
                        .categories
                        .get(*idx)
                        .map(|s| s.as_str())
                        .unwrap_or("?");
                    v.push(Line::from(vec![
                        Span::styled(
                            format!("Rename '{old}' to   "),
                            Style::default().fg(theme::DIM),
                        ),
                        Span::styled(text.clone(), Style::default().fg(theme::TEXT)),
                        Span::styled("▏", Style::default().fg(theme::ACCENT)),
                    ]));
                    v.push(hint_bar(&[("Enter", "save"), ("Esc", "cancel")]));
                }
                CatMode::ConfirmDelete { idx } => {
                    let name = app
                        .cfg
                        .categories
                        .get(*idx)
                        .map(|s| s.as_str())
                        .unwrap_or("?");
                    v.push(Line::from(vec![
                        Span::styled("Delete '", Style::default().fg(theme::DANGER)),
                        Span::styled(
                            name.to_string(),
                            Style::default().fg(theme::DANGER).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled("'?   ", Style::default().fg(theme::DANGER)),
                        Span::styled(
                            "y",
                            Style::default().fg(theme::SUCCESS).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(" confirm   ", Style::default().fg(theme::DIM)),
                        Span::styled(
                            "n",
                            Style::default().fg(theme::ACCENT).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(" cancel", Style::default().fg(theme::DIM)),
                    ]));
                }
            }
            if let Some(e) = error {
                v.push(error_line(e));
            }
            ("categories", v)
        }
        SetupScreen::Templates { selected, mode, error } => {
            let mut v = vec![
                section_title(
                    "◧",
                    "Templates",
                    theme::ACCENT,
                    Some("one-keystroke logging presets"),
                ),
                Line::from(""),
            ];
            match mode {
                TplMode::None => {
                    for (i, t) in app.cfg.templates.iter().enumerate() {
                        let is_sel = i == *selected;
                        let mut spans = vec![Span::styled(
                            if is_sel { "❯ " } else { "  " },
                            Style::default().fg(if is_sel { theme::ACCENT } else { theme::BORDER }),
                        )];
                        let mut label = format!("{} — {}", t.name, t.category);
                        if !t.participants.is_empty() {
                            label.push_str(&format!(" · {}", t.participants));
                        }
                        spans.push(Span::styled(
                            label,
                            Style::default().fg(if is_sel { theme::TEXT } else { theme::DIM }),
                        ));
                        v.push(Line::from(spans));
                    }
                    if app.cfg.templates.is_empty() {
                        v.push(Line::styled(
                            "No templates yet — press 'a' to add one.",
                            Style::default().fg(theme::DIM),
                        ));
                    }
                    v.push(Line::from(""));
                    v.push(hint_bar(&[
                        ("a", "add"),
                        ("d", "delete"),
                        ("Enter", "next"),
                        ("Esc", "save & exit"),
                    ]));
                }
                TplMode::Add {
                    step,
                    name,
                    category_idx,
                    participants,
                    description,
                } => match step {
                    TplStep::Name => {
                        v.push(Line::from(vec![
                            Span::styled("Template name   ", Style::default().fg(theme::DIM)),
                            Span::styled(name.clone(), Style::default().fg(theme::TEXT)),
                            Span::styled("▏", Style::default().fg(theme::ACCENT)),
                        ]));
                        v.push(hint_bar(&[("Enter", "next"), ("Esc", "cancel")]));
                    }
                    TplStep::Category => {
                        v.push(Line::from("Category:"));
                        for (i, cat) in app.cfg.categories.iter().enumerate() {
                            let is_sel = i == *category_idx;
                            v.push(Line::from(vec![
                                Span::styled(
                                    if is_sel { "❯ " } else { "  " },
                                    Style::default().fg(if is_sel {
                                        theme::ACCENT
                                    } else {
                                        theme::BORDER
                                    }),
                                ),
                                Span::styled(
                                    cat.clone(),
                                    Style::default().fg(if is_sel {
                                        theme::TEXT
                                    } else {
                                        theme::DIM
                                    }),
                                ),
                            ]));
                        }
                        v.push(hint_bar(&[
                            ("↑/↓", "choose"),
                            ("Enter", "next"),
                            ("Esc", "cancel"),
                        ]));
                    }
                    TplStep::Participants => {
                        v.push(Line::from(vec![
                            Span::styled(
                                format!("Participants for '{}'   ", name.trim()),
                                Style::default().fg(theme::DIM),
                            ),
                            Span::styled(participants.clone(), Style::default().fg(theme::TEXT)),
                            Span::styled("▏", Style::default().fg(theme::ACCENT)),
                        ]));
                        v.push(hint_bar(&[("Enter", "next"), ("Esc", "cancel")]));
                    }
                    TplStep::Description => {
                        v.push(Line::from(vec![
                            Span::styled(
                                format!("Default description for '{}'   ", name.trim()),
                                Style::default().fg(theme::DIM),
                            ),
                            Span::styled(description.clone(), Style::default().fg(theme::TEXT)),
                            Span::styled("▏", Style::default().fg(theme::ACCENT)),
                        ]));
                        v.push(hint_bar(&[("Enter", "save"), ("Esc", "cancel")]));
                    }
                },
                TplMode::ConfirmDelete { idx } => {
                    let name = app
                        .cfg
                        .templates
                        .get(*idx)
                        .map(|t| t.name.as_str())
                        .unwrap_or("?");
                    v.push(Line::from(vec![
                        Span::styled("Delete template '", Style::default().fg(theme::DANGER)),
                        Span::styled(
                            name.to_string(),
                            Style::default().fg(theme::DANGER).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled("'?   ", Style::default().fg(theme::DANGER)),
                        Span::styled(
                            "y",
                            Style::default().fg(theme::SUCCESS).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(" confirm   ", Style::default().fg(theme::DIM)),
                        Span::styled(
                            "n",
                            Style::default().fg(theme::ACCENT).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(" cancel", Style::default().fg(theme::DIM)),
                    ]));
                }
            }
            if let Some(e) = error {
                v.push(error_line(e));
            }
            ("templates", v)
        }
        SetupScreen::DbFolder { mode, error } => {
            let mut v = vec![
                section_title("▸", "Database folder", theme::ACCENT, None),
                Line::from(""),
                Line::from(vec![
                    Span::styled("pat.db   ", Style::default().fg(theme::DIM)),
                    Span::styled(
                        app.cfg.db_path(&app.paths).display().to_string(),
                        Style::default().fg(theme::TEXT),
                    ),
                ]),
                Line::from(""),
            ];
            match mode {
                DbMode::None => {
                    v.push(hint_bar(&[
                        ("c", "change folder"),
                        ("Enter / Esc", "save & exit"),
                    ]));
                }
                DbMode::Path(t) => {
                    v.push(Line::from(vec![
                        Span::styled(
                            "New folder path   ",
                            Style::default().fg(theme::DIM),
                        ),
                        Span::styled(t.clone(), Style::default().fg(theme::TEXT)),
                        Span::styled("▏", Style::default().fg(theme::ACCENT)),
                    ]));
                    v.push(hint_bar(&[("Enter", "continue"), ("Esc", "cancel")]));
                }
                DbMode::MoveChoice => {
                    v.push(Line::styled(
                        "A database already exists at the old location.",
                        Style::default().fg(theme::WARN),
                    ));
                    v.push(Line::from(""));
                    v.push(hint_bar(&[
                        ("m", "move it to the new folder"),
                        ("f", "start fresh (old file stays)"),
                        ("Esc", "cancel"),
                    ]));
                }
            }
            if let Some(e) = error {
                v.push(error_line(e));
            }
            ("database folder", v)
        }
    };
    let body = Paragraph::new(lines).block(body_block(" setup "));
    f.render_widget(body, chunks[1]);
    render_footer(f, chunks[2], &format!("setup · {label}"));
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
        if event::poll(Duration::from_millis(150))? && let Event::Key(k) = event::read()? {
            flow = app.key(k);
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

    #[test]
    fn theme_palette_matches_dashboard() {
        // The TUI and dashboard must agree on category colors (same palette +
        // hash algorithm as colorFor() in src/frontend/app.js). Anchor value:
        // hash("work") % 8 == 1 -> second palette entry.
        use ratatui::style::Color;
        assert_eq!(theme::category_color("work"), Color::Rgb(0xF7, 0x6E, 0x6E));
        assert_eq!(theme::PALETTE.len(), 8);
    }

    #[test]
    fn banner_is_six_rows_of_uniform_width() {
        let lines = pat_banner();
        assert_eq!(lines.len(), 6);
        let widths: Vec<usize> = lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.chars().count()).sum())
            .collect();
        assert!(
            widths.windows(2).all(|w| w[0] == w[1]),
            "banner rows must align: {widths:?}"
        );
        assert_eq!(widths[0], 27); // 8 + 1 + 8 + 1 + 9
    }
}
