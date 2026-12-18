mod history;
pub(crate) mod manager;
mod view;
mod watch;
mod workers;

use crate::{
    Mode,
    api::{Api, selector},
    cli::{Kind, Status},
    config::Profile,
    plain, ui,
};
use anyhow::{Context, Result, bail, ensure};
use crossterm::style::{Color as TermColor, Stylize};
use history::History;
use ratatui::{
    style::Color,
    text::{Line, Span},
};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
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
    #[serde(flatten, skip_serializing)]
    datagen: Generation,
}

#[derive(Deserialize, Serialize)]
struct Generation {
    book_name: Option<String>,
    upload_pgns: Option<String>,
    genfens_args: Option<String>,
    play_reverses: Option<bool>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    max_games: Option<u64>,
    elo: Option<f64>,
    llr: Option<f64>,
    #[serde(skip)]
    tri: Option<[u64; 3]>,
}

impl Test {
    fn is_datagen(&self) -> bool {
        self.test_mode == "DATAGEN"
    }

    fn state(&self) -> &'static str {
        if self.deleted {
            "Deleted"
        } else if self.is_datagen() && self.finished {
            if self.games >= self.max_games {
                "Completed"
            } else {
                "Stopped"
            }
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
        if self.is_datagen() || self.state() == "Pending" {
            return None;
        }
        if self.use_tri {
            elo(&self.tri)
        } else {
            elo(&self.penta)
        }
    }

    fn json(&self, history: &mut History) -> Result<serde_json::Value> {
        let mut value = serde_json::to_value(self)?;
        value["state"] = self.state().into();
        if self.is_datagen() {
            let fields = value.as_object_mut().unwrap();
            for key in [
                "elolower",
                "eloupper",
                "lowerllr",
                "currentllr",
                "upperllr",
                "passed",
                "failed",
            ] {
                fields.remove(key);
            }
            if let serde_json::Value::Object(settings) = serde_json::to_value(&self.datagen)? {
                fields.extend(settings);
            }
            history.observe_test(self, Instant::now());
            generation_progress(&mut value, history, self.max_games, self.state());
        } else {
            value["elo"] = self.elo().into();
        }
        Ok(value)
    }
}

fn generation_progress(value: &mut serde_json::Value, history: &History, target: u64, state: &str) {
    let games = history.points.back().map(|s| s.games);
    value["progress_percent"] = games.map(|n| percent(n, target)).into();
    value["games_per_hour"] = history.hourly().into();
    let eta = games
        .filter(|_| state == "Running")
        .and_then(|n| history.eta(target.saturating_sub(n)));
    value["eta_seconds"] = eta.into();
}

fn percent(games: u64, target: u64) -> f64 {
    100.0 * games.min(target) as f64 / target as f64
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
fn summaries(page: &Html, kind: Kind, mine: Option<&str>) -> Result<Vec<Summary>> {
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
        let Some((id, name)) = row
            .select(&link)
            .find_map(|a| Some((workload_id(a, kind)?, text(a))))
        else {
            if stat.is_none()
                || row.select(&link).any(|a| {
                    a.attr("href")
                        .and_then(|s| s.trim_matches('/').split_once('/'))
                        .is_some_and(|(path, _)| {
                            matches!(path, "tune" | "test" | "datagen") && path != kind.path()
                        })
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
        let stats = match kind {
            Kind::Test => parse_stats(&stat, state == "Pending")?,
            Kind::DataGen => generation_stats(&stat, state == "Pending")?,
        };
        tests.push(Summary {
            id,
            name,
            engine,
            author: author.into(),
            state,
            test_mode: stats.mode.into(),
            games: stats.games,
            max_games: stats.max_games,
            elo: stats.elo,
            llr: stats.llr,
            tri: stats.tri,
        });
    }
    bail!("Incomplete OpenBench test list (missing Finished section)")
}

fn workload_id(link: ElementRef<'_>, kind: Kind) -> Option<u64> {
    let (path, id) = link.attr("href")?.trim_matches('/').split_once('/')?;
    if path != kind.path() {
        return None;
    }
    id.parse().ok()
}

fn text(node: ElementRef<'_>) -> String {
    node.text().collect::<Vec<_>>().join(" ").trim().to_owned()
}

#[derive(Default)]
struct Stats {
    mode: &'static str,
    games: Option<u64>,
    max_games: Option<u64>,
    elo: Option<f64>,
    llr: Option<f64>,
    tri: Option<[u64; 3]>,
}

fn generation_stats(stat: &str, pending: bool) -> Result<Stats> {
    // With reverse games the server shows pentanomial counts instead of W/L/D.
    // The Generated line is present in both formats.
    static GENERATED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"Generated\s+([0-9]+)\s*/\s*([0-9]+)\s+Games\b").unwrap());
    let counts = GENERATED
        .captures(stat)
        .context("Invalid DataGen statistics")?;
    let games = counts[1].parse()?;
    let target = counts[2].parse()?;
    ensure!(target > 0, "Invalid DataGen game target");
    Ok(Stats {
        mode: "DATAGEN",
        games: (!pending).then_some(games),
        max_games: Some(target),
        ..Stats::default()
    })
}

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
        return Ok(Stats {
            mode,
            ..Stats::default()
        });
    }
    let metric = result[2].parse::<f64>()?;
    let counts = WLD.captures(stat).context("Missing win/loss/draw counts")?;
    let games = counts[1].parse()?;
    let tri = [counts[3].parse()?, counts[4].parse()?, counts[2].parse()?];
    let rating = if sprt {
        elo(&tri)
    } else {
        (games > 0).then_some(metric)
    };
    Ok(Stats {
        mode,
        games: Some(games),
        max_games: None,
        elo: rating,
        llr: sprt.then_some(metric),
        tri: Some(tri),
    })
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
        "Passed" | "Completed" => ui::GREEN,
        "Failed" | "Deleted" => ui::RED,
        "Pending" | "Stopped" => ui::YELLOW,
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

fn table(name: &str, kind: Kind, tests: &[Summary]) -> Vec<Line<'static>> {
    // Reserve the right side for statistics on an 80-column terminal.
    let width = if io::stdout().is_terminal() {
        crossterm::terminal::size().map_or(80, |s| s.0 as usize)
    } else {
        100
    };
    let branch_width = width
        .saturating_sub(if kind == Kind::DataGen { 70 } else { 64 })
        .clamp(10, 42);
    let stats = match kind {
        Kind::Test => format!("{:>8} {:>8} {:>7}", "Games", "Elo", "LLR"),
        Kind::DataGen => format!("{:>10} {:>10} {:>8}", "Games", "Target", "Progress"),
    };
    let mut lines = vec![
        Line::from(span(
            format!(
                "OpenBench  /  {name}    {} {}{}",
                tests.len(),
                kind.noun(),
                if tests.len() == 1 { "" } else { "s" }
            ),
            ui::BLUE,
        )),
        Line::default(),
        Line::from(format!(
            "{:>6}  {:10} {:branch_width$} {:10} {:7} {stats}",
            "ID", "Engine", "Branch", "Author", "State"
        )),
    ];
    for t in tests {
        let mut line = Line::from(vec![
            Span::raw(plain(&format!(
                "{:>6}  {:10} {:branch_width$} {:10} ",
                t.id,
                abbreviated(&t.engine, 10),
                abbreviated(&t.name, branch_width),
                abbreviated(&t.author, 10)
            ))),
            span(format!("{:7}", t.state), state_tone(t.state)),
        ]);
        let games = t.games.map_or_else(|| "—".into(), |n| n.to_string());
        if let Some(target) = t.max_games {
            line += Span::raw(format!(" {games:>10} {target:>10}"));
            line += span(format!(" {:>8}", t.progress()), ui::BLUE);
        } else {
            line += Span::raw(format!(" {games:>8}"));
            line += span(format!(" {:>8}", signed(t.elo)), tone(t.elo));
            line += span(format!(" {:>7}", signed(t.llr)), tone(t.llr));
        }
        lines.push(line);
    }
    lines
}

impl Summary {
    fn kind(&self) -> Kind {
        if self.test_mode == "DATAGEN" {
            Kind::DataGen
        } else {
            Kind::Test
        }
    }

    fn progress(&self) -> String {
        self.games.zip(self.max_games).map_or_else(
            || "—".into(),
            |(games, target)| format!("{:.1}%", percent(games, target)),
        )
    }

    fn generation_json(&self, history: &History) -> Result<serde_json::Value> {
        let mut row = serde_json::to_value(self)?;
        let fields = row.as_object_mut().unwrap();
        fields.remove("elo");
        fields.remove("llr");
        generation_progress(
            &mut row,
            history,
            self.max_games.context("Missing DataGen game target")?,
            self.state,
        );
        Ok(row)
    }
}

fn revision_lines(t: &Test) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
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
    if t.is_datagen() {
        let g = &t.datagen;
        let reverses = match g.play_reverses {
            Some(true) => "yes",
            Some(false) => "no",
            None => "—",
        };
        lines.push(Line::from(plain(&format!(
            "Book   {}   Reverses  {reverses}   PGNs  {}",
            g.book_name.as_deref().unwrap_or("—"),
            g.upload_pgns.as_deref().unwrap_or("—"),
        ))));
        if let Some(args) = g.genfens_args.as_deref().filter(|s| !s.is_empty()) {
            lines.push(Line::from(plain(&format!("Genfens   {args}"))));
        }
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
    lines.extend(revision_lines(t));
    lines.push(Line::default());
    let pending = t.state() == "Pending";
    let games = if pending {
        "—".to_owned()
    } else {
        t.games.to_string()
    };
    let target = if t.test_mode != "SPRT" {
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
    if !t.is_datagen() {
        lines.push(Line::from(vec![
            Span::raw("Elo    "),
            span(signed(t.elo()), tone(t.elo())),
        ]));
    }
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
        let games = if t.is_datagen() {
            t.games.min(t.max_games)
        } else {
            t.games
        };
        let fraction = games as f64 / t.max_games as f64;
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

fn write_json(data: &impl Serialize) -> Result<()> {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, data)?;
    writeln!(out)?;
    out.flush()?;
    Ok(())
}

fn read_test(api: &mut Api, kind: Kind, id: u64, owner: Option<&str>) -> Result<Test> {
    let test: Test = api.workload(kind, id)?;
    ensure!(
        !test.is_datagen() || test.max_games > 0,
        "Invalid DataGen game target"
    );
    ensure!(
        owner.is_none_or(|u| u == test.author),
        "Workload #{id} does not match --mine"
    );
    Ok(test)
}

pub fn run(
    mut api: Api,
    name: &str,
    profile: &Profile,
    mode: Mode,
    kind: Kind,
    options: Status,
    refresh: NonZeroU32,
) -> Result<()> {
    let delay = Duration::from_secs(options.interval.unwrap_or(refresh).get().into());
    if options.watch && !options.json {
        ensure!(
            mode.interactive,
            "Watching without an interactive terminal requires --json"
        );
        return watch::run(api, name, &profile.username, mode, kind, options, delay);
    }
    let owner = options.mine.then_some(profile.username.as_str());
    let mut history = History::default();
    let mut histories = HashMap::new();
    loop {
        let finished = if let Some(id) = options.id {
            let test = read_test(&mut api, kind, id.get(), owner)?;
            if options.json {
                write_json(&test.json(&mut history)?)?;
            } else if mode.interactive {
                view::print_test(name, &test, mode.color);
            } else {
                print_lines(detail(name, &test), mode.color);
            }
            test.finished || test.deleted
        } else {
            let tests = summaries(&api.index()?, kind, owner)?;
            if options.json && kind == Kind::DataGen {
                history::observe_rows(&mut histories, &tests, Instant::now());
                let rows = tests
                    .iter()
                    .map(|t| t.generation_json(&histories[&t.id]))
                    .collect::<Result<Vec<_>>>()?;
                write_json(&rows)?;
            } else if options.json {
                write_json(&tests)?;
            } else if mode.interactive {
                view::print_table(name, kind, &tests, mode.color);
            } else {
                print_lines(table(name, kind, &tests), mode.color);
            }
            false
        };
        if !options.watch || finished {
            return Ok(());
        }
        std::thread::sleep(delay);
    }
}

fn stoppable(api: &mut Api, kind: Kind, id: u64) -> Result<Test> {
    let test = read_test(api, kind, id, None)?;
    ensure!(
        !test.deleted && !test.finished,
        "Workload #{id} is already finished or deleted"
    );
    Ok(test)
}

pub fn stop(api: &mut Api, name: &str, mode: Mode, kind: Kind, id: u64) -> Result<()> {
    mode.authorize_write()?;
    let test = stoppable(api, kind, id)?;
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
    api.stop(kind, id)?;
    println!("Stopped {} #{id}. Results preserved.", kind.noun());
    Ok(())
}
