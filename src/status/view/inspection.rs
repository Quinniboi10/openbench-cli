use super::*;
use crate::status::revision_lines;
use ratatui::widgets::Paragraph;

pub(super) fn llr_bar(width: usize, llr: f64, (low, high): (f64, f64)) -> Line<'static> {
    let left = format!("{low:+.2} ├");
    let right = format!("┤ {high:+.2}");
    let n = width.saturating_sub(Span::raw(&left).width() + Span::raw(&right).width());
    if high <= low || n < 3 {
        return Line::from(format!("LLR {llr:+.2}"));
    }
    let pos = |x: f64| (((x - low) / (high - low)).clamp(0., 1.) * (n - 1) as f64).round() as usize;
    let mut cells = vec!['─'; n];
    if low < 0.0 && high > 0.0 {
        cells[pos(0.)] = '┼';
    }
    let at = pos(llr);
    Line::from(left.fg(ui::RED))
        + cells[..at].iter().collect::<String>().fg(RULE)
        + "●".fg(tone(Some(llr))).bold()
        + cells[at + 1..].iter().collect::<String>().fg(RULE)
        + right.fg(ui::GREEN)
}

pub(super) fn progress(width: usize, games: u64, target: u64) -> Line<'static> {
    if target == 0 {
        return Line::from("Game target unavailable".fg(MUTED));
    }
    let fraction = (games as f64 / target as f64).min(1.0);
    let label = format!("  {:.1}%", fraction * 100.0);
    let n = width.saturating_sub(label.len());
    let filled = (fraction * n as f64).round() as usize;
    Line::from("━".repeat(filled).fg(ui::BLUE)) + "─".repeat(n - filled).fg(RULE) + label.bold()
}

pub(super) fn distribution(width: usize, [l, d, w]: [u64; 3]) -> Line<'static> {
    let total = l as f64 + d as f64 + w as f64;
    if total == 0.0 {
        return rule(width);
    }
    let wins = (w as f64 / total * width as f64).round() as usize;
    let losses = ((l as f64 / total * width as f64).round() as usize).min(width - wins);
    Line::from("█".repeat(wins).fg(ui::GREEN))
        + "░".repeat(width - wins - losses).fg(MUTED)
        + "▓".repeat(losses).fg(ui::RED)
}

pub(super) fn outcomes([l, d, w]: [u64; 3], width: usize) -> Line<'static> {
    let total = l as f64 + d as f64 + w as f64;
    let label = |n, word: &str| {
        if width >= 72 && total > 0.0 {
            format!("{} {word} ({:.1}%)", count(n), 100.0 * n as f64 / total)
        } else if width >= 43 {
            format!("{} {word}", count(n))
        } else {
            format!("{} {}", count(n), word[..1].to_uppercase())
        }
    };
    let left = label(w, "wins");
    let mid = label(d, "draws");
    let right = label(l, "losses");
    let gap = width
        .saturating_sub(left.len() + mid.len() + right.len())
        .max(2);
    Line::from(left.fg(ui::GREEN))
        + Span::raw(" ".repeat(gap / 2))
        + mid.fg(MUTED)
        + Span::raw(" ".repeat(gap - gap / 2))
        + right.fg(ui::RED)
}

fn score(t: &Test) -> Line<'static> {
    let mut line = Line::from(span(format!("{} Elo", signed(t.elo())), tone(t.elo())).bold());
    if t.test_mode == "SPRT" {
        line += span(
            format!("    {:+.2} LLR", t.currentllr),
            tone(Some(t.currentllr)),
        )
        .bold();
    }
    line
}

fn revisions(t: &Test) -> String {
    if t.base_engine == t.dev_engine {
        format!("{}  vs  {}", t.dev.name, t.base.name)
    } else {
        format!("{}  vs  {} {}", t.dev.name, t.base_engine, t.base.name)
    }
}

pub(in crate::status) fn print_test(name: &str, t: &Test, color: bool) {
    let width = crossterm::terminal::size()
        .map_or(80, |s| s.0 as usize)
        .clamp(30, 96);
    let symbol = match t.state() {
        "Passed" | "Completed" => "✓",
        "Failed" => "✗",
        "Running" => "●",
        _ => "◇",
    };
    let heading = Line::from(span(
        format!("{symbol} {}   ", t.state().to_uppercase()),
        state_tone(t.state()),
    )) + span(format!("{} #{}", t.dev_engine, t.id), LAVENDER);
    let mut lines = vec![
        columns(
            heading,
            Line::from(span(format!("{name}  /  {}", t.test_mode), MUTED)),
            width,
        ),
        rule(width),
        Line::from(plain(&revisions(t))),
        Line::from(plain(&t.info).fg(MUTED)),
        Line::default(),
    ];
    if t.state() == "Pending" {
        lines.push(Line::from("Awaiting approval".fg(ui::YELLOW)));
        if t.is_datagen() {
            lines.push(Line::from(format!("Target  {} games", count(t.max_games))));
        }
    } else if t.is_datagen() {
        lines.push(Line::from(
            format!("{} / {} games", count(t.games), count(t.max_games)).fg(ui::BLUE),
        ));
        lines.push(progress(width, t.games, t.max_games));
        lines.push(outcomes(t.tri, width));
    } else {
        let target = if t.test_mode == "GAMES" {
            format!(" / {}", count(t.max_games))
        } else {
            String::new()
        };
        lines.push(score(t) + format!("    {}{target} games", count(t.games)).fg(ui::BLUE));
        if t.test_mode == "SPRT" {
            lines.push(llr_bar(width, t.currentllr, (t.lowerllr, t.upperllr)));
        } else {
            lines.push(progress(width, t.games, t.max_games));
        }
        lines.push(outcomes(t.tri, width));
    }
    if t.test_mode == "SPRT" {
        let verdict = if t.passed {
            "  ·  Accepted H1"
        } else if t.failed {
            "  ·  Accepted H0"
        } else {
            ""
        };
        lines.push(Line::from(
            format!("SPRT [{:.2}, {:.2}]{verdict}", t.elolower, t.eloupper)
                .fg(state_tone(t.state())),
        ));
    }
    lines.push(Line::default());
    lines.extend(revision_lines(t));
    print_lines(lines, color);
}

pub(in crate::status) fn details(
    frame: &mut Frame<'_>,
    area: Rect,
    t: &Test,
    offset: &mut (u16, u16),
    capacity: Option<Capacity>,
) {
    let area = panel(
        frame,
        area,
        title(if t.is_datagen() {
            "DataGen details"
        } else {
            "Test details"
        }),
    );
    let mut lines = vec![
        Line::from(span(
            format!("{}  ·  {}  ·  by {}", t.dev_engine, t.test_mode, t.author),
            LAVENDER,
        )),
        Line::from(plain(&t.info)),
        Line::default(),
    ];
    lines.extend(revision_lines(t));
    lines.push(Line::default());
    lines.push(Line::from(plain(&format!("Dev SHA    {}", t.dev.sha))));
    lines.push(Line::from(plain(&format!("Base SHA   {}", t.base.sha))));
    if t.test_mode == "SPRT" {
        lines.push(Line::from(format!(
            "SPRT       [{:.2}, {:.2}] Elo    LLR bounds [{:+.2}, {:+.2}]",
            t.elolower, t.eloupper, t.lowerllr, t.upperllr
        )));
    } else {
        lines.push(Line::from(format!(
            "Target     {} games",
            count(t.max_games)
        )));
    }
    if t.state() != "Pending" {
        lines.push(Line::default());
        if t.is_datagen() {
            lines.push(Line::from(
                format!("Generated  {} games", count(t.games)).fg(ui::BLUE),
            ));
        } else {
            lines.push(score(t) + format!("    {} games", count(t.games)).fg(ui::BLUE));
        }
        lines.push(outcomes(t.tri, 64));
        if !t.is_datagen() || !t.use_tri {
            lines.push(Line::from(format!("Pentanomial   {:?}", t.penta)));
        }
        if t.state() == "Running" {
            lines.push(capacity_line(capacity, area.width as usize));
        }
    }
    let width = lines
        .iter()
        .map(Line::width)
        .max()
        .unwrap_or(0)
        .min(u16::MAX as usize) as u16;
    offset.0 = offset
        .0
        .min((lines.len() as u16).saturating_sub(area.height));
    offset.1 = offset.1.min(width.saturating_sub(area.width));
    frame.render_widget(Paragraph::new(lines).scroll(*offset), area);
}

fn performance(frame: &mut Frame<'_>, area: Rect, test: &Test, h: &History, flash: bool) {
    let left_width = area.width / 2;
    let left = panel(
        frame,
        Rect::new(area.x, area.y, left_width, area.height),
        title("Performance"),
    );
    let right = panel(
        frame,
        Rect::new(
            area.x + left_width,
            area.y,
            area.width - left_width,
            area.height,
        ),
        title("Activity"),
    );
    let old = h.previous();
    let delta = |value: Option<f64>, last: Option<f64>| {
        let diff = value.zip(last).map(|(n, p)| n - p);
        let cell = span(signed(diff), tone(diff));
        if flash && diff.is_some_and(|n| n.abs() > 0.005) {
            cell.bold().underlined()
        } else {
            cell
        }
    };
    frame.render_widget(score(test), row(left, 0));
    let mut change = Line::from("Δ  ".fg(MUTED)) + delta(test.elo(), old.and_then(|s| s.elo));
    if test.test_mode == "SPRT" {
        change += " Elo   ".fg(MUTED);
        change += delta(Some(test.currentllr), old.and_then(|s| s.llr));
        change += " LLR".fg(MUTED);
    } else {
        change += " Elo since refresh".fg(MUTED);
    }
    frame.render_widget(change, row(left, 1));
    let games = format!("{} games", count(test.games)).bold();
    let games = if flash && h.added().is_some_and(|n| n > 0) {
        games.fg(LAVENDER)
    } else {
        games
    };
    frame.render_widget(
        columns(
            Line::from(games),
            Line::from(format!("{} games/s", speed(h)).fg(ui::BLUE)),
            right.width as usize,
        ),
        row(right, 0),
    );
    frame.render_widget(Line::from(activity(h).fg(MUTED)), row(right, 1));
}

fn settings(frame: &mut Frame<'_>, area: Rect, t: &Test) {
    for (i, (label, rev, net, tc)) in [
        ("DEV ", &t.dev, &t.dev_netname, &t.dev_time_control),
        ("BASE", &t.base, &t.base_netname, &t.base_time_control),
    ]
    .into_iter()
    .enumerate()
    {
        let sha = rev.sha.chars().take(9).collect::<String>();
        let left = Line::from(label.fg(ui::BLUE))
            + Span::raw("   ")
            + Span::raw(fit(&rev.name, area.width as usize / 3));
        let right = Line::from(span(format!("{sha}   {net}   {tc}"), MUTED));
        frame.render_widget(
            columns(left, right, area.width as usize),
            row(area, i as u16),
        );
    }
}

pub(in crate::status) fn overview(
    frame: &mut Frame<'_>,
    area: Rect,
    t: &Test,
    h: &History,
    graph: Chart,
    flash: bool,
    capacity: Option<Capacity>,
) {
    let width = area.width as usize;
    let sprt = t.test_mode == "SPRT";
    let engine = span(format!("{}   ", fit(&t.dev_engine, width / 3)), LAVENDER).bold();
    let branches = fit(&revisions(t), width.saturating_sub(engine.width()));
    let heading = Line::from(engine) + Span::raw(branches);
    let by = Line::from(span(format!("{}  ·  {}", t.author, t.test_mode), MUTED));
    frame.render_widget(columns(heading, by, width), row(area, 0));
    let mut y = 1;
    if area.height >= 10 {
        frame.render_widget(Line::from(fit(&t.info, width).fg(MUTED)), row(area, y));
        y += 1;
    }
    if t.state() == "Pending" {
        frame.render_widget(
            Line::from("Awaiting approval".fg(ui::YELLOW).bold()),
            row(area, y),
        );
        let area = Rect::new(
            area.x,
            area.y + y + 1,
            area.width,
            area.height.saturating_sub(y + 1),
        );
        let mut lines = revision_lines(t);
        if t.is_datagen() {
            lines.insert(
                0,
                Line::from(format!("Target  {} games", count(t.max_games))),
            );
        }
        frame.render_widget(Paragraph::new(lines), area);
        return;
    }

    if t.is_datagen() {
        let left = Line::from(format!("{} / {} games", count(t.games), count(t.max_games)).bold());
        let remaining = t.max_games.saturating_sub(t.games);
        let right = if t.state() == "Running" {
            Line::from(eta(h, remaining).fg(MUTED))
        } else {
            Line::from(format!("{} remaining", count(remaining)).fg(MUTED))
        };
        frame.render_widget(columns(left, right, width), row(area, y));
        y += 1;
        frame.render_widget(progress(width, t.games, t.max_games), row(area, y));
        y += 1;
        if t.state() == "Running" {
            let mut rate = format!("{} games/hour", hourly(h)).fg(ui::BLUE);
            if flash && h.added().is_some_and(|n| n > 0) {
                rate = rate.bold().underlined();
            }
            frame.render_widget(
                columns(Line::from(rate), Line::from(activity(h).fg(MUTED)), width),
                row(area, y),
            );
            y += 1;
        }
    } else if area.height >= 15 && width >= 64 {
        performance(
            frame,
            Rect::new(area.x, area.y + y, area.width, 4),
            t,
            h,
            flash,
        );
        y += 4;
    } else {
        frame.render_widget(
            score(t)
                + if width < 37 {
                    format!("  {}", count(t.games))
                } else {
                    format!("   {} games", count(t.games))
                }
                .fg(ui::BLUE),
            row(area, y),
        );
        y += 1;
        if area.height >= 9 {
            frame.render_widget(
                Line::from(format!("{} games/s   {}", speed(h), activity(h)).fg(MUTED)),
                row(area, y),
            );
            y += 1;
        }
    }
    if t.state() == "Running" && (area.height >= 10 || t.is_datagen()) {
        frame.render_widget(capacity_line(capacity, width), row(area, y));
        y += 1;
    }
    if sprt {
        frame.render_widget(
            llr_bar(width, t.currentllr, (t.lowerllr, t.upperllr)),
            row(area, y),
        );
        y += 1;
    } else if !t.is_datagen() {
        frame.render_widget(progress(width, t.games, t.max_games), row(area, y));
        y += 1;
        let remaining = t.max_games.saturating_sub(t.games);
        let eta = h
            .eta(remaining)
            .map_or_else(|| "ETA —".into(), |s| format!("ETA ~{}", duration(s)));
        let label = format!("{} of {} games", count(t.games), count(t.max_games));
        let extra = if width >= 60 {
            format!("{} remaining   {eta}", count(remaining))
        } else {
            eta
        };
        frame.render_widget(
            columns(Line::from(label), Line::from(extra.fg(MUTED)), width),
            row(area, y),
        );
        y += 1;
    }
    let available = area.height.saturating_sub(y);
    let results = match available {
        0 => 0,
        1 => 1,
        2..=10 => 2,
        _ => 4,
    };
    let revisions = if available >= 12 || (4..=6).contains(&available) {
        2
    } else {
        0
    };
    let chart_height = available - results - revisions;
    if chart_height >= 5 {
        graph::draw(
            frame,
            Rect::new(area.x, area.y + y, area.width, chart_height),
            h,
            graph,
            Some((t.lowerllr, t.upperllr)),
        );
        y += chart_height;
    }
    if results > 0 {
        let rect = Rect::new(area.x, area.y + y, area.width, results);
        let inner = if results == 4 {
            panel(frame, rect, title("Results"))
        } else {
            rect
        };
        let n = inner.width as usize;
        if inner.height > 1 {
            frame.render_widget(distribution(n, t.tri), row(inner, 0));
        }
        frame.render_widget(
            outcomes(t.tri, n),
            row(inner, inner.height.saturating_sub(1)),
        );
        y += results;
    }
    if revisions > 0 {
        settings(
            frame,
            Rect::new(area.x, area.y + y, area.width, revisions),
            t,
        );
    }
}
