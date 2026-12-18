use super::*;
use crate::status::{Summary, watch::Preview};

fn totals(rows: &[&Summary], width: usize) -> Line<'static> {
    let running = rows.iter().filter(|r| r.state == "Running").count();
    let pending = rows.len() - running;
    let games = rows
        .iter()
        .filter_map(|r| r.games)
        .fold(0u64, u64::saturating_add);
    let mut line = Line::from(format!("{running} running").fg(ui::BLUE).bold())
        + Span::raw("   ")
        + format!("{pending} pending").fg(ui::YELLOW);
    if width >= 46 {
        line += format!("   {} games", count(games)).fg(MUTED);
    }
    line
}

fn field(text: &str, width: usize, right: bool) -> String {
    let text = fit(text, width);
    let space = " ".repeat(width.saturating_sub(Span::raw(&text).width()));
    if right { space + &text } else { text + &space }
}

pub(in crate::status) struct Entry<'a> {
    pub server: &'a str,
    pub row: &'a Summary,
    pub history: &'a History,
    pub preview: Option<&'a Preview>,
    pub capacity: Option<Capacity>,
    pub flash: bool,
    pub stale: bool,
}

struct Table {
    width: usize,
    kind: Kind,
    live: bool,
    server_width: usize,
}

impl Table {
    fn line(
        &self,
        data: Option<&Summary>,
        selected: bool,
        entry: Option<&Entry<'_>>,
    ) -> Line<'static> {
        let width = self.width;
        let mut line = Line::default();
        let live = self.live;
        let history = entry.map(|e| e.history);
        let flash = entry.is_some_and(|e| e.flash);
        if live {
            line += if selected {
                "› ".fg(LAVENDER).bold()
            } else {
                Span::raw("  ")
            };
        }
        if self.server_width > 0 {
            let label = entry.map_or("Server", |e| e.server);
            let tone = if entry.is_some_and(|e| e.stale) {
                ui::YELLOW
            } else {
                ui::BLUE
            };
            line += span(field(label, self.server_width - 1, false), tone);
            line += Span::raw(" ");
        }
        let total_width = width;
        let width = width.saturating_sub(self.server_width);
        let id = if width >= 96 { 8 } else { 6 };
        let engine = if width >= 58 {
            (width / 8).clamp(9, 16) + 2
        } else {
            0
        };
        let capacity = match (live, width) {
            (true, 104..) => 27,
            (true, 76..) => 18,
            _ => 0,
        };
        let datagen = self.kind == Kind::DataGen;
        let games = if width >= 45 {
            if datagen { 12 } else { 11 }
        } else {
            0
        };
        let metrics = if datagen {
            if width >= 52 { 20 } else { 9 }
        } else if width >= 38 {
            17
        } else {
            8
        };
        let room =
            total_width.saturating_sub(line.width() + id + 2 + engine + games + metrics + capacity);
        let author = if !live && width >= 74 {
            (width / 8).min(16) + 2
        } else if live && width >= 90 && room >= 21 {
            (room - 11).min(18)
        } else {
            0
        };
        let branch = room.saturating_sub(author);
        let number = data.map_or_else(|| "ID".into(), |t| t.id.to_string());
        line += span(
            field(&number, id, true),
            if selected { LAVENDER } else { MUTED },
        );
        line += Span::raw("  ");
        if engine > 0 {
            line += Span::raw(field(
                data.map_or("Engine", |t| &t.engine),
                engine - 2,
                false,
            ));
            line += Span::raw("  ");
        }
        line += Span::raw(field(data.map_or("Branch", |t| &t.name), branch, false));
        if author > 0 {
            line += span(
                format!(
                    "  {}",
                    field(data.map_or("Author", |t| &t.author), author - 2, false)
                ),
                MUTED,
            );
        }
        if let Some(t) = data
            && t.state == "Pending"
        {
            let mode = match t.test_mode.as_str() {
                "GAMES" => "Fixed".to_owned(),
                "DATAGEN" => format!("{} games", count(t.max_games.unwrap_or_default())),
                _ => "SPRT".to_owned(),
            };
            line += span(
                field(&mode, total_width.saturating_sub(line.width()), true),
                ui::YELLOW,
            );
        } else {
            let changed = history.and_then(History::previous).filter(|_| flash);
            let metric = |value, label: &str, n, old: Option<f64>| {
                let text = if data.is_none() {
                    label.to_owned()
                } else {
                    signed(value)
                };
                let mut cell = span(field(&text, n, true), tone(value));
                if changed.is_some() && old != value {
                    cell = cell.bold().underlined();
                }
                cell
            };
            if games > 0 {
                let n = data.and_then(|r| r.games);
                let text = n.map_or_else(|| "Games".into(), count);
                let mut cell = Span::raw(field(&text, games, true));
                if changed.is_some_and(|p| Some(p.games) != n) {
                    cell = cell.fg(LAVENDER).bold();
                }
                line += cell;
            }
            if datagen {
                if metrics > 9 {
                    let target = data
                        .and_then(|t| t.max_games)
                        .map_or_else(|| "Target".into(), count);
                    line += span(field(&target, metrics - 9, true), MUTED);
                }
                let progress = data.map_or_else(|| "Progress".into(), Summary::progress);
                line += span(field(&progress, 9, true), ui::BLUE);
            } else {
                if metrics > 8 {
                    line += metric(
                        data.and_then(|r| r.elo),
                        "Elo",
                        9,
                        changed.and_then(|p| p.elo),
                    );
                }
                if data.is_some_and(|t| t.test_mode == "GAMES") {
                    line += "   Fixed".fg(ui::BLUE);
                } else {
                    line += metric(
                        data.and_then(|r| r.llr),
                        "LLR",
                        8,
                        changed.and_then(|p| p.llr),
                    );
                }
            }
            if capacity > 0 {
                let load = entry.and_then(|e| e.capacity);
                let n = (capacity - 8) / 2;
                let heading = data.is_none();
                let (workers, threads, speed) = if heading {
                    if capacity == 27 {
                        ("Workers".into(), "Threads".into(), "≈MNPS".into())
                    } else {
                        ("Wkr".into(), "Thr".into(), "≈MNPS".into())
                    }
                } else {
                    capacity_values(load)
                };
                line += span(field(&workers, n, true), ui::BLUE);
                line += span(field(&threads, n, true), ui::BLUE);
                line += span(field(&speed, capacity - 2 * n, true), LAVENDER);
            }
        }
        if data.is_none() {
            for s in &mut line.spans {
                s.style = Style::default().fg(MUTED).bold();
            }
        } else if selected {
            line = line.bold();
        }
        line
    }

    fn pending(&self) -> Line<'static> {
        let label = "Awaiting approval  ";
        Line::from(label.fg(ui::YELLOW))
            + "─".repeat(self.width.saturating_sub(label.len())).fg(RULE)
    }
}

pub(in crate::status) fn print_table(name: &str, kind: Kind, tests: &[Summary], color: bool) {
    let width = crossterm::terminal::size()
        .map_or(80, |size| size.0 as usize)
        .clamp(30, 160);
    let table = Table {
        width,
        kind,
        live: false,
        server_width: 0,
    };
    let mut rows: Vec<_> = tests.iter().collect();
    rows.sort_by_key(|r| r.state == "Pending");
    let mut lines = vec![
        columns(
            Line::from(span(
                format!(
                    "{}  /  {}",
                    if kind == Kind::DataGen {
                        "DataGen"
                    } else {
                        "OpenBench"
                    },
                    fit(name, width / 3)
                ),
                ui::BLUE,
            )),
            totals(&rows, width),
            width,
        ),
        rule(width),
    ];
    if rows.is_empty() {
        lines.push(Line::from(format!(
            "No running or pending {}s.",
            kind.noun()
        )));
    } else {
        lines.push(table.line(None, false, None));
        let mut pending = false;
        for t in rows {
            if !pending && t.state == "Pending" {
                lines.push(table.pending());
                pending = true;
            }
            lines.push(table.line(Some(t), false, None));
        }
    }
    print_lines(lines, color);
}

pub(super) fn draw(frame: &mut Frame<'_>, area: Rect, w: &Watch<'_>, flash: bool) {
    let entries: Vec<_> = w
        .visible()
        .into_iter()
        .map(|r| Entry {
            server: "",
            row: r,
            history: &w.histories[&r.id],
            preview: w.previews.get(&r.id).and_then(Option::as_ref),
            capacity: w.capacity(r.id),
            flash,
            stale: false,
        })
        .collect();
    queue(frame, area, &entries, w.kind, w.cursor, w.mine, None);
}

pub(in crate::status) fn queue(
    frame: &mut Frame<'_>,
    area: Rect,
    entries: &[Entry<'_>],
    kind: Kind,
    cursor: usize,
    mine: bool,
    window: Option<Window>,
) {
    if area.is_empty() {
        return;
    }
    let rows: Vec<_> = entries.iter().map(|e| e.row).collect();
    let width = area.width as usize;
    let server_width = if entries.first().is_some_and(|e| !e.server.is_empty()) {
        (width / 7).clamp(7, 17)
    } else {
        0
    };
    let table = Table {
        width,
        kind,
        live: true,
        server_width,
    };
    let Some(selected) = rows.get(cursor) else {
        let text = if mine {
            format!(
                "No {}s of yours in the queue. Press m to show all.",
                kind.noun()
            )
        } else {
            format!("No running or pending {}s.", kind.noun())
        };
        frame.render_widget(
            Line::from(text.fg(MUTED)).centered(),
            row(area, area.height / 2),
        );
        return;
    };
    let position = Line::from(format!("{} / {}", cursor + 1, rows.len()).fg(MUTED));
    frame.render_widget(columns(totals(&rows, width), position, width), row(area, 0));
    let top = match area.height {
        0..=5 => 1,
        6..=10 => 2,
        _ => 3,
    };
    if top == 3 {
        frame.render_widget(rule(width), row(area, 1));
    }
    if top > 1 {
        frame.render_widget(table.line(None, false, None), row(area, top - 1));
    }
    let available = (area.height - top) as usize;
    let preview_height = match available {
        0..=6 => 0,
        7..=11 => 4,
        12..=17 => 6,
        _ => 8,
    };
    let capacity = available - preview_height;
    let first_pending = rows.partition_point(|t| t.state != "Pending");
    let active_line = cursor + usize::from(cursor >= first_pending);
    let total = rows.len() + usize::from(first_pending < rows.len());
    let start = active_line
        .saturating_sub(capacity / 2)
        .min(total.saturating_sub(capacity));
    for (y, i) in (start..total).take(capacity).enumerate() {
        if i == first_pending && y + 1 == capacity {
            break;
        }
        let line = if i == first_pending {
            table.pending()
        } else {
            let pos = i - usize::from(i > first_pending);
            let test = rows[pos];
            table.line(Some(test), pos == cursor, Some(&entries[pos]))
        };
        frame.render_widget(line, row(area, top + y as u16));
    }
    if preview_height > 0 {
        let height = preview_height as u16;
        let spare = capacity.saturating_sub(total + 1) as u16;
        let chart = if spare >= 6 && selected.state == "Running" {
            spare
        } else {
            0
        };
        let rect = Rect::new(area.x, area.bottom() - height - chart, area.width, height);
        let entry = &entries[cursor];
        preview(frame, rect, entry);
        if chart > 0 {
            let bounds = entry.preview.map(|p| p.bounds);
            let graph = Graph::first(&selected.test_mode);
            graph::draw(
                frame,
                Rect::new(area.x, rect.bottom(), area.width, chart),
                entry.history,
                Chart { graph, window },
                bounds,
            );
        }
    }
}

fn preview(frame: &mut Frame<'_>, area: Rect, entry: &Entry<'_>) {
    let selected = entry.row;
    let h = entry.history;
    let meta = entry.preview;
    let mut label = format!(
        "#{}  {}  ·  {}",
        selected.id, selected.engine, selected.test_mode
    );
    if !entry.server.is_empty() {
        label = format!("{}  {label}", entry.server);
    }
    let area = panel(frame, area, title(&label));
    let width = area.width as usize;
    let branch = meta.map_or_else(
        || selected.name.clone(),
        |v| format!("{}  vs  {}", selected.name, v.base),
    );
    let mut info = format!("by {}", selected.author);
    if let Some(v) = meta {
        info = format!("{}   {info}", v.tc);
    }
    let name = Line::from(fit(&branch, width * 2 / 3).fg(LAVENDER).bold());
    frame.render_widget(
        columns(name, Line::from(plain(&info).fg(MUTED)), width),
        row(area, 0),
    );
    if selected.state == "Pending" {
        frame.render_widget(Line::from("Awaiting approval".fg(ui::YELLOW)), row(area, 1));
        if let Some(meta) = meta
            && area.height >= 4
        {
            frame.render_widget(Line::from(fit(&meta.info, width)), row(area, 2));
            let settings = if selected.test_mode == "SPRT" {
                format!("LLR bounds  {:+.2} to {:+.2}", meta.bounds.0, meta.bounds.1)
            } else {
                format!("Target  {} games", count(meta.max_games))
            };
            frame.render_widget(Line::from(settings.fg(MUTED)), row(area, 3));
        }
        return;
    }
    if let Some(target) = selected.max_games {
        let games = selected.games.unwrap_or_default();
        let label = format!("{} / {} games", count(games), count(target));
        let remaining = target.saturating_sub(games);
        frame.render_widget(
            columns(
                Line::from(label.bold()),
                Line::from(eta(h, remaining).fg(MUTED)),
                width,
            ),
            row(area, 1),
        );
        if area.height >= 4 {
            frame.render_widget(inspection::progress(width, games, target), row(area, 2));
            let load = capacity_line(entry.capacity, width);
            let rate = Line::from(format!("{} games/hour", hourly(h)).fg(ui::BLUE));
            if area.height >= 6 {
                frame.render_widget(load, row(area, 3));
                if let Some(v) = meta {
                    frame.render_widget(Line::from(fit(&v.info, width)), row(area, 4));
                }
                frame.render_widget(
                    columns(rate, Line::from(activity(h).fg(MUTED)), width),
                    row(area, 5),
                );
            } else {
                frame.render_widget(columns(rate, load, width), row(area, 3));
            }
        }
        return;
    }
    let stats = Line::from(format!(
        "{} games   ",
        count(selected.games.unwrap_or_default())
    )) + span(
        format!("{} Elo   ", signed(selected.elo)),
        tone(selected.elo),
    ) + span(
        selected
            .llr
            .map_or_else(|| "Fixed games".into(), |llr| format!("{llr:+.2} LLR")),
        tone(selected.llr),
    );
    let room = width.saturating_sub(stats.width() + 1);
    let load = entry.capacity;
    let resources = capacity_line(load, room);
    // In a split terminal the scores already appear in the table above.
    let summary = if resources.width() <= room {
        columns(stats, resources, width)
    } else {
        capacity_line(load, width)
    };
    frame.render_widget(summary, row(area, 1));
    if area.height >= 4 {
        let meter = match (selected.llr, meta) {
            (Some(llr), Some(v)) => inspection::llr_bar(width, llr, v.bounds),
            (None, Some(v)) if v.max_games > 0 => {
                inspection::progress(width, selected.games.unwrap_or(0), v.max_games)
            }
            _ => inspection::distribution(width, selected.tri.unwrap_or_default()),
        };
        frame.render_widget(meter, row(area, 2));
        if area.height >= 6 {
            frame.render_widget(
                inspection::outcomes(selected.tri.unwrap_or_default(), width),
                row(area, 4),
            );
            if meta.is_some() {
                frame.render_widget(
                    inspection::distribution(width, selected.tri.unwrap_or_default()),
                    row(area, 3),
                );
            }
        }
        frame.render_widget(
            columns(
                Line::from(activity(h).fg(MUTED)),
                Line::from(format!("{} games/s", speed(h)).fg(ui::BLUE)),
                width,
            ),
            row(area, area.height - 1),
        );
    }
}
