use crate::{
    Mode,
    config::{self, Config},
    plain,
};
use anyhow::{Result, ensure};
use crossterm::{
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, List, ListItem, ListState, Paragraph, Wrap},
};
use std::{
    io::{self, Stdout},
    num::NonZeroU32,
};

pub const BLUE: Color = Color::Rgb(157, 191, 232);
pub const YELLOW: Color = Color::Rgb(229, 200, 144);
pub const GREEN: Color = Color::Rgb(166, 216, 168);
pub const RED: Color = Color::Rgb(232, 155, 155);

pub fn style(color: bool, tone: Color) -> Style {
    if color {
        Style::default().fg(tone)
    } else {
        Style::default()
    }
}

pub struct Screen {
    pub terminal: Terminal<CrosstermBackend<Stdout>>,
    color: bool,
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.terminal.show_cursor();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
        let _ = terminal::disable_raw_mode();
    }
}

fn key() -> Result<KeyEvent> {
    loop {
        match event::read()? {
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c') {
                    anyhow::bail!("Cancelled");
                }
                return Ok(k);
            }
            Event::Resize(..) => return Ok(KeyEvent::from(KeyCode::Null)),
            _ => (),
        }
    }
}

fn columns(area: Rect) -> [Rect; 3] {
    Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(1),
        Constraint::Length(2),
    ])
    .areas(area)
}

impl Screen {
    pub fn open(mode: Mode) -> Result<Self> {
        ensure!(
            mode.interactive,
            "This command requires an interactive terminal"
        );
        let screen = Self {
            terminal: Terminal::new(CrosstermBackend::new(io::stdout()))?,
            color: mode.color,
        };
        terminal::enable_raw_mode()?;
        execute!(io::stdout(), EnterAlternateScreen)?;
        Ok(screen)
    }

    pub fn set_color(&mut self, color: bool) {
        self.color = color;
    }

    pub fn progress(&mut self, label: &str) -> Result<()> {
        self.terminal.draw(|frame| {
            let area = frame.area();
            let line = Rect::new(area.x, area.y + area.height / 2, area.width, 1);
            frame.render_widget(
                Paragraph::new(plain(label))
                    .centered()
                    .style(style(self.color, BLUE)),
                line,
            );
        })?;
        Ok(())
    }

    /// Explicit typed confirmation for actions that cannot be undone.
    pub fn confirm_yes(&mut self, title: &str, lines: &[String]) -> Result<bool> {
        let mut answer = String::new();
        let mut offset = 0u16;
        let text: Vec<_> = lines
            .iter()
            .map(|s| Line::from(format!("  {}", plain(s))))
            .collect();
        loop {
            self.terminal.draw(|frame| {
                let area = frame.area();
                let width = area.width.min(92);
                let cols = usize::from(width.saturating_sub(2)).max(1);
                let rows = text
                    .iter()
                    .map(|l| l.width().div_ceil(cols).max(1))
                    .sum::<usize>();
                let height = area
                    .height
                    .min((rows + 7).min(usize::from(u16::MAX)) as u16);
                let rect = Rect::new(
                    area.x + (area.width - width) / 2,
                    area.y + (area.height - height) / 2,
                    width,
                    height,
                );
                let block = Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(style(self.color, YELLOW))
                    .title(format!(" {} ", plain(title)));
                let body = block.inner(rect);
                frame.render_widget(block, rect);
                let [info, prompt, hint] = Layout::vertical([
                    Constraint::Min(1),
                    Constraint::Length(1),
                    Constraint::Length(1),
                ])
                .areas(body);
                offset = offset.min(rows.saturating_sub(info.height as usize) as u16);
                frame.render_widget(
                    Paragraph::new(text.clone())
                        .wrap(Wrap { trim: false })
                        .scroll((offset, 0)),
                    info,
                );
                let label = if cols < 42 {
                    " Type yes   "
                } else {
                    "  Type yes to confirm   "
                };
                frame.render_widget(
                    Line::from(vec![
                        Span::raw(label),
                        Span::styled(format!("{answer}▏"), style(self.color, YELLOW)),
                    ]),
                    prompt,
                );
                let keys = if rows > info.height as usize {
                    " ↑↓ Scroll   Esc Cancel"
                } else {
                    "  Enter Confirm   Esc Cancel"
                };
                frame.render_widget(Line::from(keys).style(style(self.color, BLUE)), hint);
            })?;
            match key()?.code {
                KeyCode::Esc => return Ok(false),
                KeyCode::Enter => return Ok(answer == "yes"),
                KeyCode::Up => offset = offset.saturating_sub(1),
                KeyCode::Down => offset = offset.saturating_add(1),
                KeyCode::Backspace => {
                    answer.pop();
                }
                KeyCode::Char(c) if !c.is_control() && answer.len() < 16 => answer.push(c),
                _ => (),
            }
        }
    }

    /// A menu returns an original row index even when filtered.
    pub fn menu(
        &mut self,
        title: &str,
        rows: &[(String, String)],
        start: usize,
        searchable: bool,
    ) -> Result<Option<usize>> {
        let accent = style(self.color, BLUE);
        let mut query = String::new();
        let mut pos = start;
        let mut state = ListState::default();
        loop {
            let search = query.to_lowercase();
            let matches: Vec<_> = rows
                .iter()
                .enumerate()
                .filter(|(_, (name, _))| search.is_empty() || name.to_lowercase().contains(&search))
                .collect();
            let len = matches.len();
            pos = pos.min(len.saturating_sub(1));
            state.select((len > 0).then_some(pos));
            let heading = if query.is_empty() {
                plain(title)
            } else {
                format!("{}   / {}", plain(title), plain(&query))
            };
            self.terminal.draw(|frame| {
                let [top, list, foot] = columns(frame.area());
                frame.render_widget(
                    Paragraph::new(format!("  OpenBench   /   {heading}"))
                        .style(accent.add_modifier(Modifier::BOLD)),
                    top,
                );
                let items = matches.iter().map(|(_, (name, val))| {
                    let text = if val.is_empty() {
                        Line::from(plain(name))
                    } else {
                        Line::from(vec![
                            Span::styled(format!("{:<20} ", plain(name)), accent),
                            Span::raw(plain(val)),
                        ])
                    };
                    let tone = if name.starts_with('!') {
                        style(self.color, YELLOW)
                    } else {
                        Style::default()
                    };
                    ListItem::new(text).style(tone)
                });
                let list_widget = List::new(items)
                    .highlight_symbol(" › ")
                    .highlight_style(accent.add_modifier(Modifier::REVERSED))
                    .block(Block::default().borders(Borders::TOP | Borders::BOTTOM));
                frame.render_stateful_widget(list_widget, list, &mut state);
                let hint = match (searchable, len) {
                    (true, 0) => "No matches   ",
                    (true, _) => "Type to filter   ",
                    _ => "Home Top   ",
                };
                let label = format!(
                    "  ↑↓ Move   {hint}Enter Select   Esc Back    {}/{}",
                    if len == 0 { 0 } else { pos + 1 },
                    len
                );
                frame.render_widget(
                    Paragraph::new(label)
                        .style(accent)
                        .wrap(Wrap { trim: true }),
                    foot,
                );
            })?;
            match key()?.code {
                KeyCode::Esc => return Ok(None),
                KeyCode::Enter if len > 0 => return Ok(Some(matches[pos].0)),
                KeyCode::Up | KeyCode::BackTab => {
                    pos = pos.checked_sub(1).unwrap_or(len.saturating_sub(1))
                }
                KeyCode::Down | KeyCode::Tab => pos = (pos + 1) % len.max(1),
                KeyCode::Home => pos = 0,
                KeyCode::End => pos = len,
                KeyCode::PageDown => pos += 10,
                KeyCode::PageUp => pos = pos.saturating_sub(10),
                KeyCode::Char(c) if searchable && !c.is_control() => {
                    query.push(c);
                    pos = 0;
                }
                KeyCode::Backspace if searchable => {
                    query.pop();
                    pos = 0;
                }
                _ => (),
            }
        }
    }

    pub fn choose(
        &mut self,
        title: &str,
        choices: &[String],
        current: &str,
    ) -> Result<Option<String>> {
        ensure!(!choices.is_empty(), "No choices available for {title}");
        let rows: Vec<_> = choices.iter().map(|s| (s.clone(), String::new())).collect();
        let pos = choices.iter().position(|s| s == current).unwrap_or(0);
        Ok(self
            .menu(title, &rows, pos, true)?
            .map(|i| choices[i].clone()))
    }

    pub fn edit(&mut self, title: &str, value: &str) -> Result<Option<String>> {
        self.input(title, value, false)
    }

    pub fn password(&mut self) -> Result<Option<String>> {
        self.input("OpenBench password", "", true)
    }

    fn input(&mut self, title: &str, value: &str, secret: bool) -> Result<Option<String>> {
        let accent = style(self.color, BLUE);
        let mut chars: Vec<_> = value.chars().collect();
        let mut pos = chars.len();
        loop {
            self.terminal.draw(|frame| {
                let [top, mid, foot] = columns(frame.area());
                frame.render_widget(
                    Paragraph::new(format!("  OpenBench   /   {}", plain(title))).style(accent),
                    top,
                );
                let masked;
                let chars = if secret {
                    masked = vec!['•'; chars.len()];
                    &masked
                } else {
                    &chars
                };
                let width = usize::from(mid.width.saturating_sub(6));
                let start = pos.saturating_sub(width);
                let line = Line::from(vec![
                    Span::raw(plain(&chars[start..pos].iter().collect::<String>())),
                    Span::styled(
                        plain(&chars.get(pos).unwrap_or(&' ').to_string()),
                        accent.add_modifier(Modifier::REVERSED),
                    ),
                    Span::raw(plain(
                        &chars[(pos + 1).min(chars.len())..]
                            .iter()
                            .collect::<String>(),
                    )),
                ]);
                frame.render_widget(
                    Paragraph::new(line).block(Block::default().borders(Borders::ALL)),
                    mid,
                );
                frame.render_widget(
                    Paragraph::new("  Enter Apply   Ctrl+U Clear   Esc Cancel").style(accent),
                    foot,
                );
            })?;
            let k = key()?;
            match k.code {
                KeyCode::Esc => return Ok(None),
                KeyCode::Enter => return Ok(Some(chars.into_iter().collect())),
                KeyCode::Left => pos = pos.saturating_sub(1),
                KeyCode::Right => pos = (pos + 1).min(chars.len()),
                KeyCode::Home => pos = 0,
                KeyCode::End => pos = chars.len(),
                KeyCode::Backspace if pos > 0 => {
                    pos -= 1;
                    chars.remove(pos);
                }
                KeyCode::Delete if pos < chars.len() => {
                    chars.remove(pos);
                }
                KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    chars.clear();
                    pos = 0;
                }
                KeyCode::Char(c) if !c.is_control() => {
                    chars.insert(pos, c);
                    pos += 1;
                }
                _ => (),
            }
        }
    }
}

pub fn pick(mode: Mode, title: &str, choices: &[String]) -> Result<String> {
    Screen::open(mode)?
        .choose(title, choices, "")?
        .ok_or_else(|| anyhow::anyhow!("Cancelled"))
}

pub fn confirm(question: &str) -> Result<bool> {
    Ok(matches!(
        config::prompt(&format!("{} [y/N]", plain(question)))?
            .to_lowercase()
            .as_str(),
        "y" | "yes"
    ))
}

fn optional(screen: &mut Screen, key: &str, field: &mut Option<String>) -> Result<()> {
    if let Some(value) = screen.edit(key, field.as_deref().unwrap_or(""))? {
        *field = (!value.is_empty()).then_some(value);
    }
    Ok(())
}

pub fn configure(cfg: &mut Config, mode: Mode) -> Result<()> {
    if preferences(cfg, &mut Screen::open(mode)?)? {
        println!("Saved {}", config::path()?.display());
    }
    Ok(())
}

pub fn preferences(cfg: &mut Config, screen: &mut Screen) -> Result<bool> {
    let mut pos = 0;
    let mut title = "Configuration".to_owned();
    loop {
        let mut rows = vec![
            (
                "Default server".into(),
                cfg.default_server.clone().unwrap_or_default(),
            ),
            (
                "Default preset".into(),
                cfg.default_preset.clone().unwrap_or_default(),
            ),
            (
                "Headless".into(),
                if cfg.headless {
                    "on · writes skip review"
                } else {
                    "off"
                }
                .into(),
            ),
            ("Git remote".into(), cfg.git.remote.clone()),
            ("Stacked branches".into(), cfg.git.detect_base.to_string()),
            (
                "Colors".into(),
                if cfg.display.color == config::Color::Auto {
                    "auto"
                } else {
                    "never"
                }
                .into(),
            ),
            (
                "Refresh (seconds)".into(),
                cfg.display.refresh_interval.to_string(),
            ),
            ("Server presets".into(), "Set a per-server default".into()),
            ("Engine rules".into(), "Set a base or preset".into()),
            (
                "DataGen preset".into(),
                cfg.default_datagen_preset.clone().unwrap_or_default(),
            ),
            ("Server DataGen".into(), "Set a per-server preset".into()),
            ("Engine DataGen".into(), "Set a per-engine preset".into()),
            ("Save preferences".into(), String::new()),
        ];
        if cfg.servers.is_empty() {
            rows[0].1 = "Run openbench server add NAME URL".into();
        }
        let Some(i) = screen.menu(&title, &rows, pos, false)? else {
            return Ok(false);
        };
        pos = i;
        title = "Configuration".into();
        match i {
            0 | 7 | 10 => {
                if cfg.servers.is_empty() {
                    title = "Add a server first with openbench server add".into();
                    continue;
                }
                let names = cfg.servers.keys().cloned().collect::<Vec<_>>();
                if let Some(name) = screen.choose(
                    "Server",
                    &names,
                    cfg.default_server.as_deref().unwrap_or(""),
                )? {
                    if i == 0 {
                        cfg.default_server = Some(name);
                    } else {
                        let server = cfg.servers.get_mut(&name).unwrap();
                        optional(
                            screen,
                            if i == 7 {
                                "Server preset"
                            } else {
                                "Server DataGen preset"
                            },
                            if i == 7 {
                                &mut server.default_preset
                            } else {
                                &mut server.default_datagen_preset
                            },
                        )?;
                    }
                }
            }
            1 => optional(screen, "Default preset", &mut cfg.default_preset)?,
            2 => cfg.headless = !cfg.headless,
            3 => {
                if let Some(name) = screen.edit("Git remote", &cfg.git.remote)? {
                    if config::valid_name(&name).is_ok() {
                        cfg.git.remote = name;
                    } else {
                        title = "Invalid Git remote".into();
                    }
                }
            }
            4 => cfg.git.detect_base = !cfg.git.detect_base,
            5 => {
                cfg.display.color = if cfg.display.color == config::Color::Auto {
                    config::Color::Never
                } else {
                    config::Color::Auto
                }
            }
            6 => {
                if let Some(s) = screen.edit(
                    "Refresh interval",
                    &cfg.display.refresh_interval.to_string(),
                )? {
                    if let Ok(n) = s.parse::<NonZeroU32>() {
                        cfg.display.refresh_interval = n;
                    } else {
                        title = "Enter a positive interval".into();
                    }
                }
            }
            8 | 11 => {
                if let Some(name) = screen.edit("Engine name", "")?
                    && !name.is_empty()
                {
                    let rule = cfg.engines.entry(name).or_default();
                    if i == 8 {
                        optional(screen, "Engine preset", &mut rule.default_preset)?;
                        optional(screen, "Base branch", &mut rule.base)?;
                    } else {
                        optional(
                            screen,
                            "Engine DataGen preset",
                            &mut rule.default_datagen_preset,
                        )?;
                    }
                }
            }
            9 => optional(screen, "DataGen preset", &mut cfg.default_datagen_preset)?,
            _ => {
                cfg.save()?;
                return Ok(true);
            }
        }
    }
}
