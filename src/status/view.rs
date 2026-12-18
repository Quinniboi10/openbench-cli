//! Terminal presentation only. Script output never passes through this module.
mod dashboard;
mod graph;
mod inspection;

pub(super) use dashboard::{Entry, print_table, queue};
pub(super) use inspection::print_test;
pub(super) use inspection::{details, overview};

use super::{
    Kind, Test,
    history::History,
    print_lines, signed, span, state_tone, tone,
    watch::{Graph, Watch},
    workers::Capacity,
};
use crate::{plain, ui};
use ratatui::{
    Frame,
    layout::{Margin, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Padding},
};
use std::time::{Duration, Instant};

pub(super) const LAVENDER: Color = Color::Rgb(196, 181, 232);
pub(super) const MUTED: Color = Color::Rgb(139, 151, 174);
pub(super) const RULE: Color = Color::Rgb(100, 112, 137);

pub(super) fn count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i != 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub(super) fn duration(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m {:02}s", secs / 60, secs % 60),
        _ => format!("{}h {:02}m", secs / 3600, secs / 60 % 60),
    }
}

// Truncate on grapheme boundaries and measure terminal cells, including wide
// characters in names. Always sanitize server-provided text before displaying it.
pub(super) fn fit(text: &str, width: usize) -> String {
    let text = plain(text);
    let line = Line::from(text.as_str());
    if line.width() <= width {
        return text;
    }
    let mut out = String::new();
    let mut used = 0;
    for g in line.styled_graphemes(Style::default()) {
        used += Span::raw(g.symbol).width();
        if used >= width {
            break;
        }
        out.push_str(g.symbol);
    }
    if width > 0 {
        out.push('…');
    }
    out
}

pub(super) fn pad(area: Rect) -> Rect {
    area.inner(Margin::new(u16::from(area.width >= 42), 0))
}

pub(super) fn row(area: Rect, i: u16) -> Rect {
    Rect::new(
        area.x,
        area.y.saturating_add(i),
        area.width,
        u16::from(i < area.height),
    )
}

pub(super) fn panel(frame: &mut Frame<'_>, area: Rect, title: Line<'_>) -> Rect {
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(RULE)
        .title(title)
        .padding(Padding::horizontal(1));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    inner
}

pub(super) fn title(text: &str) -> Line<'static> {
    Line::from(span(format!(" {text} "), ui::BLUE).bold())
}

pub(super) fn rule(width: usize) -> Line<'static> {
    Line::from("─".repeat(width).fg(RULE))
}

pub(super) fn columns(left: Line<'static>, right: Line<'static>, width: usize) -> Line<'static> {
    let space = width.saturating_sub(left.width() + right.width());
    if space == 0 {
        return left;
    }
    let mut line = left + Span::raw(" ".repeat(space));
    line.extend(right);
    line
}

fn capacity_values(load: Option<Capacity>) -> (String, String, String) {
    let Some(c) = load else {
        return ("—".into(), "—".into(), "—".into());
    };
    (
        c.workers.to_string(),
        c.threads.map_or_else(|| "—".into(), count),
        c.mnps.map_or_else(|| "—".into(), |n| format!("{n:.1}")),
    )
}

fn capacity_line(load: Option<Capacity>, width: usize) -> Line<'static> {
    let (workers, threads, speed) = capacity_values(load);
    let speed = if load.is_some_and(|v| v.mnps.is_some_and(|n| n > 0.0)) {
        format!("≈{speed}")
    } else {
        speed
    };
    let plural = |n: &str| if n == "1" { "" } else { "s" };
    let full = format!(
        "{workers} worker{} · {threads} thread{} · {speed} MNPS",
        plural(&workers),
        plural(&threads)
    );
    if width >= Span::raw(&full).width() {
        Line::from(full.fg(ui::BLUE))
    } else {
        Line::from(format!("{workers}w  {threads}t  {speed} MNPS").fg(ui::BLUE))
    }
}

fn activity(history: &History) -> String {
    match history.added() {
        Some(n) => format!("+{} games since refresh", count(n)),
        None => "Collecting samples".into(),
    }
}

fn speed(history: &History) -> String {
    history
        .rate()
        .map_or_else(|| "—".into(), |rate| format!("{rate:.1}"))
}

fn hourly(history: &History) -> String {
    history
        .hourly()
        .map_or_else(|| "—".into(), |r| count(r.round() as u64))
}

fn eta(history: &History, remaining: u64) -> String {
    history.eta(remaining).map_or_else(
        || "ETA —".into(),
        |s| {
            if s >= 86400 {
                format!("ETA ~{}d {:02}h", s / 86400, s / 3600 % 24)
            } else {
                format!("ETA ~{}", duration(s))
            }
        },
    )
}

#[derive(Clone, Copy, Default)]
pub(super) struct Window(usize);

impl Window {
    const RANGES: [(&'static str, u64); 5] = [
        ("All", 0),
        ("6h", 21600),
        ("1h", 3600),
        ("30m", 1800),
        ("5m", 300),
    ];

    pub fn zoom(&mut self, closer: bool) {
        self.0 = if closer {
            (self.0 + 1).min(Self::RANGES.len() - 1)
        } else {
            self.0.saturating_sub(1)
        };
    }

    pub fn label(self) -> &'static str {
        Self::RANGES[self.0].0
    }

    fn includes(self, age: Duration) -> bool {
        self.0 == 0 || age <= Duration::from_secs(Self::RANGES[self.0].1)
    }
}

pub(super) struct Chart {
    pub graph: Graph,
    pub window: Option<Window>,
}

fn header(w: &Watch<'_>, width: usize, now: Instant) -> Line<'static> {
    let age = now.duration_since(w.last_update);
    let wait = w.next.saturating_duration_since(now).as_secs_f64().ceil() as u64;
    let (status, color) = if w.finished() {
        ("Finished".to_owned(), ui::BLUE)
    } else if w.busy {
        const SPIN: [char; 8] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠇'];
        (
            format!("{} Updating", SPIN[(age.as_millis() / 85) as usize % 8]),
            ui::BLUE,
        )
    } else if w.error.is_some() {
        (format!("Retry in {wait}s"), ui::YELLOW)
    } else {
        (format!("● Live  ·  {wait}s"), ui::GREEN)
    };
    let mut right = Line::default();
    if width >= 75 {
        right += format!("Updated {} ago   ", duration(age.as_secs())).fg(MUTED);
    }
    right += span(status, color);
    let mut left = if width < 42 && w.test.is_some() {
        Line::default()
    } else {
        Line::from(
            if w.kind == Kind::DataGen {
                "DataGen"
            } else {
                "OpenBench"
            }
            .fg(ui::BLUE)
            .bold(),
        )
    };
    if width >= 45 && (w.test.is_none() || width >= 54) {
        left += Span::raw("  /  ").fg(RULE);
        left += Span::raw(fit(w.name, (width / 5).min(28))).bold();
    }
    if let Some(test) = &w.test {
        left += span(format!("  #{}  ", test.id), LAVENDER);
        left += span(test.state().to_string(), state_tone(test.state())).bold();
    } else if w.mine {
        left += "  Mine".fg(LAVENDER).bold();
    }
    if left.width() + right.width() >= width {
        right = Line::from(
            if w.busy {
                "…".to_string()
            } else {
                format!("{wait}s")
            }
            .fg(color),
        );
    }
    columns(left, right, width)
}

fn footer(w: &Watch<'_>, width: usize, height: u16) -> Line<'static> {
    let mut keys = if w.test.is_none() {
        vec![
            ("↑↓", "Select"),
            ("Enter", "Inspect"),
            ("m", if w.mine { "All" } else { "Mine" }),
        ]
    } else {
        let mut actions = vec![("d", if w.details { "Overview" } else { "Details" })];
        if height >= 15 && w.test.as_ref().is_some_and(|t| t.state() != "Pending") {
            actions.push(("g", "Graph"));
        }
        if w.details {
            actions.push(("↑↓←→", "Scroll"));
        }
        if !w.direct {
            actions.push(("Esc", "Back"));
        }
        actions
    };
    if !w.finished() {
        keys.push(("r", "Refresh"));
    }
    keys.push(("q", "Quit"));
    let size = |keys: &[(&str, &str)], gap: usize| {
        let text = keys
            .iter()
            .map(|(k, v)| Span::raw(*k).width() + v.len() + 1);
        text.sum::<usize>() + gap * keys.len().saturating_sub(1)
    };
    // Keep complete hints, especially how to get out, at every width.
    for optional in ["r", "g", "↑↓", "↑↓←→", "m"] {
        if size(&keys, 1) <= width {
            break;
        }
        keys.retain(|(key, _)| *key != optional);
    }
    let separator = if size(&keys, 3) > width { " " } else { "   " };
    let mut line = Line::default();
    for (key, label) in keys {
        if !line.spans.is_empty() {
            line += Span::raw(separator);
        }
        line += key.fg(ui::BLUE).bold();
        line += format!(" {label}").fg(MUTED);
    }
    line
}

pub(super) fn draw(frame: &mut Frame<'_>, w: &mut Watch<'_>, now: Instant, color: bool) {
    let area = pad(frame.area());
    let width = area.width as usize;
    if area.height < 6 || width < 30 {
        frame.render_widget(Line::from("Resize terminal · q Quit"), row(area, 0));
        return;
    }
    frame.render_widget(header(w, width, now), row(area, 0));
    let footer_y = area.height - 1;
    frame.render_widget(footer(w, width, area.height), row(area, footer_y));
    let end = if let Some(err) = &w.error {
        frame.render_widget(
            Line::from(fit(err, width).fg(ui::YELLOW)),
            row(area, footer_y - 1),
        );
        footer_y - 1
    } else {
        footer_y
    };
    let area = Rect::new(area.x, area.y + 1, area.width, end - 1);
    let flash = now.duration_since(w.last_update) < Duration::from_millis(950);
    if let Some(test) = w.test.as_ref() {
        let capacity = w.capacity(test.id);
        if w.details {
            inspection::details(frame, area, test, &mut w.offset, capacity);
        } else {
            inspection::overview(
                frame,
                area,
                test,
                &w.histories[&test.id],
                Chart {
                    graph: w.graph,
                    window: None,
                },
                flash,
                capacity,
            );
        }
    } else {
        dashboard::draw(frame, area, w, flash);
    }
    apply_color(frame, color);
}

pub(super) fn apply_color(frame: &mut Frame<'_>, color: bool) {
    if !color {
        for cell in &mut frame.buffer_mut().content {
            cell.set_fg(Color::Reset).set_bg(Color::Reset);
        }
    }
}
