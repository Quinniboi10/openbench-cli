use crate::{
    Mode,
    api::{Api, selector},
    cli::Status,
    config::Profile,
    plain, ui,
};
use anyhow::{Context, Result, bail, ensure};
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    style::{Color as TermColor, Stylize},
};
use ratatui::{
    style::Color,
    text::{Line, Span},
    widgets::Paragraph,
};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, IsTerminal, Write},
    num::NonZeroU32,
    sync::LazyLock,
    time::{Duration, Instant},
};

#[derive(Deserialize, Serialize)]
struct Revision {
    name: String,
    sha: String,
    bench: u64,
}

#[derive(Deserialize, Serialize)]
struct Test {
    id: u64,
    test_mode: String,
    author: String,
    dev_engine: String,
    base_engine: String,
    dev: Revision,
    base: Revision,
    dev_time_control: String,
    base_time_control: String,
    dev_options: String,
    base_options: String,
    #[serde(default)]
    dev_netname: String,
    #[serde(default)]
    base_netname: String,
    info: String,
    approved: bool,
    finished: bool,
    deleted: bool,
    passed: bool,
    failed: bool,
    games: u64,
    max_games: u64,
    tri: [u64; 3],
    penta: [u64; 5],
    use_tri: bool,
    elolower: f64,
    eloupper: f64,
    lowerllr: f64,
    currentllr: f64,
    upperllr: f64,
}

#[derive(Serialize)]
struct Summary {
    id: u64,
    engine: String,
    name: String,
    author: String,
    state: &'static str,
    test_mode: String,
    games: Option<u64>,
    elo: Option<f64>,
    llr: Option<f64>,
}

impl Test {
    fn state(&self) -> &'static str {
        if self.deleted {
            "Deleted"
        } else if self.passed {
            "Passed"
        } else if self.failed {
            "Failed"
        } else if self.finished {
            "Finished"
        } else if self.approved {
            "Running"
        } else {
            "Pending"
        }
    }

    fn elo(&self) -> Option<f64> {
        if self.state() == "Pending" {
            return None;
        }
        if self.use_tri {
            elo(&self.tri)
        } else {
            elo(&self.penta)
        }
    }
}

fn elo(counts: &[u64]) -> Option<f64> {
    let n = counts.iter().map(|&v| v as f64).sum::<f64>();
    if n < 2.0 {
        return None;
    }
    let points = counts
        .iter()
        .enumerate()
        .map(|(i, &c)| i as f64 * c as f64)
        .sum::<f64>();
    let score = (points / (n * (counts.len() - 1) as f64)).clamp(0.001, 0.999);
    Some(400.0 * (score / (1.0 - score)).log10())
}

// Workload listings have no JSON endpoint. Follow the section headings
// and workload links in document order, regardless of table boundaries.
fn summaries(page: &Html, mine: Option<&str>) -> Result<Vec<Summary>> {
    let link = selector("a[href]");
    let engine = selector(".owner-engine, .test-engine");
    let stats = selector(".statblock");
    let mut tests = Vec::new();
    let mut section = None;
    for row in page.select(&selector("h2, th, tr")) {
        if row.value().name() != "tr" {
            let heading = text(row);
            match heading.split_whitespace().next() {
                Some("Active") => section = Some("Running"),
                Some("Pending") => section = Some("Pending"),
                Some("Awaiting") if heading.starts_with("Awaiting approval") => {
                    section = Some("Pending")
                }
                Some("Finished") => return Ok(tests),
                _ => (),
            }
            continue;
        }
        // Ignore column headings, priority groups, and test notes.
        let stat = row.select(&stats).next();
        let Some((id, name)) = row.select(&link).find_map(|a| {
            let id = a
                .attr("href")?
                .trim_matches('/')
                .strip_prefix("test/")?
                .parse::<u64>()
                .ok()?;
            Some((id, text(a)))
        }) else {
            if stat.is_none()
                || row.select(&link).any(|a| {
                    a.attr("href")
                        .is_some_and(|s| s.starts_with("/tune/") || s.starts_with("/datagen/"))
                })
            {
                continue;
            }
            bail!("Invalid workload link on the OpenBench index");
        };
        let state = section.context("Unknown OpenBench test table section")?;
        // The displayed author can be capitalized and truncated.
        let author = row
            .select(&link)
            .find_map(|a| a.attr("href")?.trim_matches('/').strip_prefix("user/"))
            .context("Missing test author")?;
        if mine.is_some_and(|u| u != author) {
            continue;
        }
        let engine = text(row.select(&engine).next().context("Missing test engine")?);
        let stat = text(stat.context("Missing OpenBench statistics")?);
        let (mode, games, elo, llr) = parse_stats(&stat, state == "Pending")?;
        tests.push(Summary {
            id,
            name,
            engine,
            author: author.into(),
            state,
            test_mode: mode.into(),
            games,
            elo,
            llr,
        });
    }
    bail!("Incomplete OpenBench test list (missing Finished section)")
}

fn text(node: ElementRef<'_>) -> String {
    node.text().collect::<Vec<_>>().join(" ").trim().to_owned()
}

type Stats = (&'static str, Option<u64>, Option<f64>, Option<f64>);

fn parse_stats(stat: &str, pending: bool) -> Result<Stats> {
    static RESULT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(LLR|Elo):\s*([+-]?[0-9.]+)").unwrap());
    static WLD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"Games:\s*(\d+)\s+W:\s*(\d+)\s+L:\s*(\d+)\s+D:\s*(\d+)").unwrap()
    });
    let result = RESULT.captures(stat).context("Invalid test statistics")?;
    let sprt = &result[1] == "LLR";
    let mode = if sprt { "SPRT" } else { "GAMES" };
    if pending {
        return Ok((mode, None, None, None));
    }
    let metric = result[2].parse::<f64>()?;
    let counts = WLD.captures(stat).context("Missing win/loss/draw counts")?;
    let games = counts[1].parse()?;
    let rating = if sprt {
        elo(&[counts[3].parse()?, counts[4].parse()?, counts[2].parse()?])
    } else {
        (games > 0).then_some(metric)
    };
    Ok((mode, Some(games), rating, sprt.then_some(metric)))
}

fn signed(value: Option<f64>) -> String {
    value.map_or_else(|| "—".into(), |v| format!("{v:+.2}"))
}

fn tone(value: Option<f64>) -> Color {
    match value {
        Some(v) if v > 0.0 => ui::GREEN,
        Some(v) if v < 0.0 => ui::RED,
        _ => Color::Reset,
    }
}

fn state_tone(s: &str) -> Color {
    match s {
        "Passed" => ui::GREEN,
        "Failed" | "Deleted" => ui::RED,
        "Pending" => ui::YELLOW,
        _ => ui::BLUE,
    }
}

fn span(s: String, color: Color) -> Span<'static> {
    Span::styled(plain(&s), ui::style(true, color))
}

fn abbreviated(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        format!("{}…", s.chars().take(n - 1).collect::<String>())
    } else {
        s.to_owned()
    }
}

fn table(name: &str, tests: &[Summary]) -> Vec<Line<'static>> {
    // Reserve the right side for statistics on an 80-column terminal.
    let width = if io::stdout().is_terminal() {
        crossterm::terminal::size().map_or(80, |s| s.0 as usize)
    } else {
        100
    };
    let branch_width = width.saturating_sub(64).clamp(10, 42);
    let mut lines = vec![
        Line::from(span(
            format!(
                "OpenBench  /  {name}    {} {}",
                tests.len(),
                if tests.len() == 1 { "test" } else { "tests" }
            ),
            ui::BLUE,
        )),
        Line::default(),
        Line::from(format!(
            "{:>6}  {:10} {:branch_width$} {:10} {:7} {:>8} {:>8} {:>7}",
            "ID", "Engine", "Branch", "Author", "State", "Games", "Elo", "LLR"
        )),
    ];
    for t in tests {
        lines.push(Line::from(vec![
            Span::raw(plain(&format!(
                "{:>6}  {:10} {:branch_width$} {:10} ",
                t.id,
                abbreviated(&t.engine, 10),
                abbreviated(&t.name, branch_width),
                abbreviated(&t.author, 10)
            ))),
            span(format!("{:7}", t.state), state_tone(t.state)),
            Span::raw(format!(
                " {:>8}",
                t.games.map_or_else(|| "—".into(), |n| n.to_string())
            )),
            span(format!(" {:>8}", signed(t.elo)), tone(t.elo)),
            span(format!(" {:>7}", signed(t.llr)), tone(t.llr)),
        ]));
    }
    lines
}

fn detail(name: &str, t: &Test) -> Vec<Line<'static>> {
    let mut lines = vec![
        Line::from(vec![
            span(
                format!("OpenBench  /  {name}  /  #{}   {}   ", t.id, t.test_mode),
                ui::BLUE,
            ),
            span(t.state().into(), state_tone(t.state())),
        ]),
        Line::from(plain(&t.info)),
        Line::default(),
    ];
    for (label, engine, rev, net, tc, opts) in [
        (
            "Dev",
            &t.dev_engine,
            &t.dev,
            &t.dev_netname,
            &t.dev_time_control,
            &t.dev_options,
        ),
        (
            "Base",
            &t.base_engine,
            &t.base,
            &t.base_netname,
            &t.base_time_control,
            &t.base_options,
        ),
    ] {
        let network = if net.is_empty() {
            String::new()
        } else {
            format!("   {net}")
        };
        lines.push(Line::from(plain(&format!(
            "{label:<6} {engine}  {}  {}{network}",
            rev.name,
            rev.sha.chars().take(12).collect::<String>()
        ))));
        lines.push(Line::from(plain(&format!(
            "       {tc}  {opts}   Bench {}",
            rev.bench
        ))));
    }
    lines.push(Line::default());
    let pending = t.state() == "Pending";
    let games = if pending {
        "—".to_owned()
    } else {
        t.games.to_string()
    };
    let target = if t.test_mode == "GAMES" {
        format!(" / {}", t.max_games)
    } else {
        String::new()
    };
    lines.push(Line::from(format!("Games  {games}{target}")));
    if !pending {
        let [l, d, w] = t.tri;
        lines.push(Line::from(format!(
            "       {w} wins   {l} losses   {d} draws"
        )));
    }
    lines.push(Line::from(vec![
        Span::raw("Elo    "),
        span(signed(t.elo()), tone(t.elo())),
    ]));
    if t.test_mode == "SPRT" {
        let llr = (!pending).then_some(t.currentllr);
        lines.push(Line::from(vec![
            Span::raw("LLR    "),
            span(signed(llr), tone(llr)),
            Span::raw(format!("   ({:.2}, {:.2})", t.lowerllr, t.upperllr)),
        ]));
        lines.push(Line::from(format!(
            "SPRT   [{:.2}, {:.2}]",
            t.elolower, t.eloupper
        )));
        if !pending && t.upperllr > t.lowerllr {
            let position = (t.currentllr - t.lowerllr) / (t.upperllr - t.lowerllr);
            let marker = (position.clamp(0.0, 1.0) * 32.0).round() as usize;
            lines.push(Line::from(vec![
                Span::raw(format!("       {:.2} ├{}", t.lowerllr, "─".repeat(marker))),
                span("●".into(), tone(llr)),
                Span::raw(format!("{}┤ {:.2}", "─".repeat(32 - marker), t.upperllr)),
            ]));
        }
    } else if !pending && t.max_games > 0 {
        let fraction = t.games as f64 / t.max_games as f64;
        let filled = (fraction.min(1.0) * 32.0).round() as usize;
        lines.push(Line::from(vec![
            span(format!("       {}", "━".repeat(filled)), ui::BLUE),
            Span::raw(format!(
                "{}  {:.1}%",
                "─".repeat(32 - filled),
                fraction * 100.0
            )),
        ]));
    }
    lines
}

fn print_lines(lines: Vec<Line<'_>>, color: bool) {
    for line in lines {
        for part in line.spans {
            if color && let Some(Color::Rgb(r, g, b)) = part.style.fg {
                print!("{}", part.content.with(TermColor::Rgb { r, g, b }));
            } else {
                print!("{}", part.content);
            }
        }
        println!();
    }
}

fn watch_frame(
    screen: &mut ui::Screen,
    lines: Vec<Line<'static>>,
    delay: Duration,
    offset: &mut (u16, u16),
) -> Result<bool> {
    let start = Instant::now();
    let width = lines.iter().map(Line::width).max().unwrap_or_default() as u16;
    loop {
        screen.terminal.draw(|frame| {
            let mut area = frame.area();
            area.height = area.height.saturating_sub(1);
            offset.0 = offset
                .0
                .min((lines.len() as u16).saturating_sub(area.height));
            offset.1 = offset.1.min(width.saturating_sub(area.width));
            frame.render_widget(Paragraph::new(lines.clone()).scroll(*offset), area);
            area.y += area.height;
            area.height = 1;
            frame.render_widget(
                Paragraph::new(format!(
                    "←↑↓→ Scroll    q Quit    r Refresh    Every {}s",
                    delay.as_secs()
                )),
                area,
            );
        })?;
        if start.elapsed() >= delay || !event::poll(delay.saturating_sub(start.elapsed()))? {
            return Ok(true);
        }
        if let Event::Key(k) = event::read()?
            && k.kind != KeyEventKind::Release
        {
            match k.code {
                KeyCode::Char('q') | KeyCode::Esc => return Ok(false),
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Ok(false);
                }
                KeyCode::Down => offset.0 = offset.0.saturating_add(1),
                KeyCode::Up => offset.0 = offset.0.saturating_sub(1),
                KeyCode::Right => offset.1 = offset.1.saturating_add(4),
                KeyCode::Left => offset.1 = offset.1.saturating_sub(4),
                KeyCode::Char('r') => return Ok(true),
                _ => (),
            }
        }
    }
}

fn write_json(data: &impl Serialize) -> Result<()> {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, data)?;
    writeln!(out)?;
    out.flush()?;
    Ok(())
}

pub fn run(
    api: &mut Api,
    name: &str,
    profile: &Profile,
    mode: Mode,
    options: Status,
    refresh: NonZeroU32,
) -> Result<()> {
    let tui = options.watch && !options.json;
    ensure!(
        !tui || mode.interactive,
        "Watching without an interactive terminal requires --json"
    );
    let delay = Duration::from_secs(options.interval.unwrap_or(refresh).get().into());
    let owner = options.mine.then_some(profile.username.as_str());
    let mut screen = None;
    let mut offset = (0, 0);
    loop {
        let (mut lines, finished) = if let Some(id) = options.id {
            let test: Test = api.workload(id.get())?;
            ensure!(
                owner.is_none_or(|u| u == test.author),
                "Test #{id} does not match --mine"
            );
            if options.json {
                let mut value = serde_json::to_value(&test)?;
                value["state"] = test.state().into();
                value["elo"] = test.elo().into();
                write_json(&value)?;
                (Vec::new(), test.finished || test.deleted)
            } else {
                (detail(name, &test), test.finished || test.deleted)
            }
        } else {
            let tests = summaries(&api.index()?, owner)?;
            if options.json {
                write_json(&tests)?;
                (Vec::new(), false)
            } else {
                (table(name, &tests), false)
            }
        };
        if !options.json && (!tui || finished) {
            drop(screen.take());
            print_lines(lines, mode.color);
            return Ok(());
        }
        if !options.watch || finished {
            return Ok(());
        }
        if tui {
            if !mode.color {
                for line in &mut lines {
                    for span in &mut line.spans {
                        span.style = Default::default();
                    }
                }
            }
            if screen.is_none() {
                screen = Some(ui::Screen::open(mode)?);
            }
            if !watch_frame(screen.as_mut().unwrap(), lines, delay, &mut offset)? {
                return Ok(());
            }
        } else {
            std::thread::sleep(delay);
        }
    }
}

pub fn stop(api: &mut Api, name: &str, mode: Mode, id: u64) -> Result<()> {
    mode.authorize_write()?;
    let test: Test = api.workload(id)?;
    ensure!(
        !test.deleted && !test.finished,
        "Test #{id} is already finished or deleted"
    );
    if mode.interactive
        && !ui::confirm(&format!(
            "Stop {name} #{id} ({} {}) and keep its results?",
            test.dev_engine, test.dev.name
        ))?
    {
        println!("Cancelled.");
        return Ok(());
    }
    api.require_login()?;
    api.stop(id)?;
    println!("Stopped test #{id}. Results preserved.");
    Ok(())
}
