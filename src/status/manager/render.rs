use super::{
    Board, Config, Kind, Notice, Page, Snapshot, layout,
    view::{self, Chart, LAVENDER, MUTED, RULE, columns, duration, fit, pad, row, rule},
};
use crate::{plain, ui};
use ratatui::{
    Frame,
    layout::Rect,
    style::Stylize,
    text::{Line, Span},
    widgets::{Block, BorderType, Clear, Paragraph, Wrap},
};
use std::time::{Duration, Instant};

fn heading(board: &Board, servers: &Snapshot<'_>, area: Rect) -> Line<'static> {
    let width = area.width as usize;
    let mut left = Line::from("OpenBench".fg(ui::BLUE).bold());
    if let Some(target) = &board.inspecting {
        left += "  /  ".fg(RULE);
        left += fit(&target.server, width / 3).bold();
        left += format!("  #{}  ", target.job.1).fg(LAVENDER);
        if let Some(test) = servers[target.server.as_str()]
            .inspection
            .as_ref()
            .and_then(|i| i.test.as_ref())
        {
            left += test.state().fg(super::state_tone(test.state())).bold();
        }
    } else {
        left += "  /  ".fg(RULE);
        left += fit(board.filter.as_deref().unwrap_or("All servers"), width / 3).bold();
        left += " ▾".fg(MUTED);
        if board.mine {
            left += "   Mine".fg(LAVENDER).bold();
        }
    }
    let live = servers
        .values()
        .filter(|s| s.updated.is_some() && s.error.is_none())
        .count();
    let all = servers.len();
    let tone = if live == all && all > 0 {
        ui::GREEN
    } else {
        ui::YELLOW
    };
    let status = if width >= left.width() + 19 {
        format!("● {live}/{all} connected")
    } else {
        format!("{live}/{all}")
    };
    columns(left, Line::from(status.fg(tone)), width)
}

fn footer(b: &Board, servers: &Snapshot<'_>, width: usize) -> Line<'static> {
    let mut actions = if let Some(target) = &b.inspecting {
        let mut keys = vec![
            ("Esc", "Back"),
            ("d", if b.details { "Overview" } else { "Details" }),
        ];
        if let Some(t) = servers[target.server.as_str()]
            .inspection
            .as_ref()
            .and_then(|i| i.test.as_ref())
        {
            if !b.details && t.state() != "Pending" {
                keys.extend([("g", "Graph"), ("[ ]", b.window.label())]);
            }
            if !t.finished && !t.deleted {
                keys.push(("x", "Stop"));
            }
            if t.is_datagen() && t.finished && !t.deleted {
                keys.push(("a", "Download"));
            }
        }
        keys
    } else if b.nav {
        vec![("Tab", "Navigate"), ("Enter", "Open"), ("s", "Server")]
    } else {
        match b.page {
            Page::Tests | Page::DataGen => {
                let mut keys = vec![
                    ("n", "New"),
                    ("Enter", "Inspect"),
                    ("s", "Server"),
                    ("m", if b.mine { "All" } else { "Mine" }),
                ];
                if b.page == Page::DataGen {
                    keys.push(("a", "Download"));
                }
                keys.extend([("p", "Dry run"), ("i", "By ID"), ("Tab", "Pages")]);
                keys
            }
            Page::Presets => vec![("Enter", "Browse presets"), ("Tab", "Pages")],
            Page::Servers => vec![("n", "Add"), ("Enter", "Manage"), ("Tab", "Pages")],
            Page::Settings => vec![("Enter", "Preferences"), ("Tab", "Pages")],
        }
    };
    actions.push(("r", "Refresh"));
    let mut line = Line::default();
    for (key, label) in actions {
        if line.width() + key.len() + label.len() + 4 + 14 > width {
            break;
        }
        line += key.fg(ui::BLUE).bold();
        line += format!(" {label}   ").fg(MUTED);
    }
    line += "?".fg(ui::BLUE).bold();
    line += " Help   ".fg(MUTED);
    line += "q".fg(ui::BLUE).bold();
    line + " Quit".fg(MUTED)
}

fn tools(
    frame: &mut Frame<'_>,
    area: Rect,
    b: &Board,
    servers: &Snapshot<'_>,
    cfg: &Config,
    now: Instant,
) {
    let mut rows = Vec::new();
    match b.page {
        Page::Servers => {
            for (&name, s) in servers {
                let profile = &cfg.servers[name];
                let age = s
                    .updated
                    .map(|t| format!("  ·  {} ago", duration(now.duration_since(t).as_secs())))
                    .unwrap_or_default();
                rows.push((
                    name.to_owned(),
                    format!("{}   {}{age}", profile.username, s.status()),
                ));
            }
            rows.push((
                "+ Add server".into(),
                "Verify a new OpenBench account".into(),
            ));
        }
        Page::Presets => {
            rows.push(("Tests".into(), "View SPRT and fixed-game settings".into()));
            rows.push(("DataGen".into(), "View self-play settings".into()));
        }
        Page::Settings => {
            let name = cfg.default_server.as_deref().unwrap_or("none");
            rows.push((
                "Preferences".into(),
                format!(
                    "Default server {name}   ·   Refresh every {}s",
                    cfg.display.refresh_interval
                ),
            ));
        }
        _ => unreachable!(),
    }
    let width = area.width as usize;
    let cap = usize::from(area.height.saturating_sub(3)).max(1);
    let start = (b.cursor + 1).saturating_sub(cap);
    let gutter = (width / 3).min(26);
    for (i, (title, note)) in rows.iter().enumerate().skip(start).take(cap) {
        let active = b.cursor == i;
        let lead = if active { "› " } else { "  " };
        let text = fit(title, gutter.saturating_sub(2));
        let mut line =
            Line::from(lead.fg(LAVENDER)) + text.fg(if active { LAVENDER } else { ui::BLUE });
        line += Span::raw(" ".repeat(gutter.saturating_sub(line.width())));
        line += fit(note, width.saturating_sub(gutter)).fg(MUTED);
        if active {
            line = line.bold();
        }
        frame.render_widget(line, row(area, (i - start) as u16));
    }
    if b.page == Page::Servers
        && area.height >= 4
        && let Some((&name, state)) = servers.iter().nth(b.cursor)
    {
        frame.render_widget(
            Line::from(fit(&cfg.servers[name].url, width).fg(MUTED)),
            row(area, area.height - 3),
        );
        if let Some(error) = &state.error {
            frame.render_widget(
                Line::from(fit(error, width).fg(ui::YELLOW)),
                row(area, area.height - 2),
            );
        }
    }
}

fn inspect(frame: &mut Frame<'_>, area: Rect, b: &mut Board, servers: &Snapshot<'_>, now: Instant) {
    let target = b.inspecting.as_ref().unwrap();
    let state = &servers[target.server.as_str()];
    let Some(i) = &state.inspection else { return };
    let Some(t) = &i.test else {
        let label = i.error.as_deref().unwrap_or("Loading workload…");
        frame.render_widget(
            Paragraph::new(plain(label))
                .style(ui::YELLOW)
                .wrap(Wrap { trim: true }),
            area,
        );
        return;
    };
    let job = state.job(i.id);
    let load = job.and_then(|j| j.load);
    if b.details {
        view::details(frame, area, t, &mut b.offset, load);
    } else {
        let chart = Chart {
            graph: b.graph.unwrap_or_else(|| super::Graph::first(&t.test_mode)),
            window: Some(b.window),
        };
        let history = job.map_or(&i.history, |j| &j.history);
        let flash = state
            .updated
            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(950));
        view::overview(frame, area, t, history, chart, flash, load);
    }
}

fn popup(frame: &mut Frame<'_>, area: Rect, notice: &Notice) {
    let width = area.width.min(72);
    let lines = notice
        .lines
        .iter()
        .map(|s| Line::from(plain(s)))
        .collect::<Vec<_>>();
    let height = (lines
        .iter()
        .map(|l| {
            l.width()
                .div_ceil(usize::from(width.saturating_sub(6)).max(1))
                .max(1)
        })
        .sum::<usize>()
        + 5)
    .min(area.height as usize) as u16;
    let rect = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, rect);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(notice.tone)
        .title(format!(" {} ", fit(&notice.title, width.saturating_sub(4) as usize)).bold());
    let inner = pad(block.inner(rect));
    frame.render_widget(block, rect);
    frame.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }),
        Rect {
            y: inner.y + 1,
            height: inner.height.saturating_sub(2),
            ..inner
        },
    );
    frame.render_widget(
        Line::from("Enter Dismiss".fg(ui::BLUE)).right_aligned(),
        row(inner, inner.height.saturating_sub(1)),
    );
}

pub(super) fn draw(
    frame: &mut Frame<'_>,
    b: &mut Board,
    servers: &Snapshot<'_>,
    cfg: &Config,
    now: Instant,
    color: bool,
) {
    let area = pad(frame.area());
    let width = area.width as usize;
    if area.height < 8 || width < 30 {
        frame.render_widget(Line::from("Resize terminal · q Quit"), row(area, 0));
        return;
    }
    frame.render_widget(heading(b, servers, area), row(area, 0));
    frame.render_widget(footer(b, servers, width), row(area, area.height - 1));
    frame.render_widget(rule(width), row(area, 1));
    let mut body = Rect::new(area.x, area.y + 2, area.width, area.height - 3);
    let error = servers.iter().find_map(|(&name, state)| {
        if b.inspecting
            .as_ref()
            .map(|t| &t.server)
            .or(b.filter.as_ref())
            .is_some_and(|s| s != name)
        {
            return None;
        }
        if let Some(message) = state.inspection.as_ref().and_then(|i| i.error.as_ref()) {
            return Some(format!("{name} · {message}"));
        }
        state.error.as_ref().map(|_| {
            let age = state
                .updated
                .map(|t| {
                    format!(
                        "  ·  Last update {} ago",
                        duration(now.duration_since(t).as_secs())
                    )
                })
                .unwrap_or_default();
            format!("{name} · {}{age}  ·  See Servers", state.status())
        })
    });
    let message = b
        .status
        .as_ref()
        .filter(|(_, until)| now < *until)
        .map(|(text, _)| text.as_str());
    if let Some(text) = message.or(error.as_deref()) {
        body.height -= 1;
        let tone = if message.is_some() {
            ui::BLUE
        } else {
            ui::YELLOW
        };
        frame.render_widget(
            Line::from(fit(text, width).fg(tone)),
            row(area, area.height - 2),
        );
    }
    if b.inspecting.is_some() {
        inspect(frame, body, b, servers, now);
    } else {
        let tests = b.entries(servers, Kind::Test, now);
        let datagens = b.entries(servers, Kind::DataGen, now);
        let content = layout::draw(frame, body, b, [tests.len(), datagens.len()]);
        if let Some(kind) = b.page.kind() {
            let entries = if kind == Kind::Test { tests } else { datagens };
            let visible = || {
                servers
                    .iter()
                    .filter(|(name, _)| b.filter.as_deref().is_none_or(|s| s == **name))
            };
            let unavailable = if servers.is_empty() {
                Some("Add a server on the Servers page.")
            } else if visible().any(|(_, s)| s.updated.is_none() && s.error.is_none()) {
                Some("Connecting to OpenBench…")
            } else if visible().any(|(_, s)| s.updated.is_none()) {
                Some("Queue unavailable · See Servers")
            } else {
                None
            };
            if entries.is_empty()
                && let Some(label) = unavailable
            {
                frame.render_widget(
                    Line::from(label.fg(MUTED)).centered(),
                    row(content, content.height / 2),
                );
            } else {
                view::queue(
                    frame,
                    content,
                    &entries,
                    kind,
                    b.cursor,
                    b.mine,
                    Some(b.window),
                );
            }
        } else {
            tools(frame, content, b, servers, cfg, now);
        }
    }
    if let Some(notice) = &b.notice {
        popup(frame, area, notice);
    }
    view::apply_color(frame, color);
}
