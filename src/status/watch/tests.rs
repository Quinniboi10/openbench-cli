use super::*;
use ratatui::{Terminal, backend::TestBackend, style::Color};
use serde_json::json;

const DELAY: Duration = Duration::from_secs(5);

fn watch(now: Instant) -> Watch<'static> {
    Watch::new(
        "MattBench",
        "quinn",
        Kind::Test,
        &Status {
            id: None,
            mine: false,
            watch: true,
            json: false,
            interval: None,
        },
        now,
    )
}

pub(in crate::status) fn sample() -> Test {
    serde_json::from_value(json!({
        "id":1842, "test_mode":"SPRT", "author":"quinn",
        "dev_engine":"Prelude","base_engine":"Prelude",
        "dev":{"name":"rewrite-lmr","sha":"de1f762bc713b9a20","bench":1234567},
        "base":{"name":"rewrite","sha":"10fa4b9ad62792f8a","bench":7654321},
        "dev_options":"Threads=1 Hash=16", "base_options":"Threads=1 Hash=16",
        "dev_time_control":"8.0+0.08","base_time_control":"8.0+0.08",
        "dev_netname":"prelude09","base_netname":"prelude09",
        "info":"Improve late move reductions in non-PV nodes",
        "approved":true,"finished":false,"deleted":false,"passed":false,"failed":false,
        "games":12840,"tri":[2812,7060,2968],"use_tri":true,"penta":[0,0,0,0,0],
        "max_games":20000,"elolower":0.,"eloupper":5.,
        "lowerllr":-2.94,"upperllr":2.94,"currentllr":1.36
    }))
    .unwrap()
}

pub(in crate::status) fn row(id: u64) -> Summary {
    let mut t = sample();
    if id == 1841 {
        t.dev_engine = "Chaos".into();
        t.dev.name = "see-pruning".into();
        t.author = "engine-dev".into();
        t.games = 8240;
        t.currentllr = -0.83;
        t.tri = [1920, 4451, 1869];
    }
    let running = id != 1845;
    Summary {
        id,
        engine: t.dev_engine.clone(),
        name: if running {
            t.dev.name.clone()
        } else {
            "null-move-rewrite".into()
        },
        author: t.author.clone(),
        state: if running { "Running" } else { "Pending" },
        test_mode: "SPRT".into(),
        games: running.then_some(t.games),
        max_games: None,
        elo: if running { t.elo() } else { None },
        llr: running.then_some(t.currentllr),
        tri: running.then_some(t.tri),
    }
}

pub(in crate::status) fn datagen_row(id: u64, games: u64, target: u64) -> Summary {
    Summary {
        test_mode: "DATAGEN".into(),
        games: Some(games),
        max_games: Some(target),
        elo: None,
        llr: None,
        tri: None,
        ..row(id)
    }
}

fn render(w: &mut Watch<'_>, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let now = w.last_update + Duration::from_secs(2);
    terminal.draw(|f| view::draw(f, w, now, false)).unwrap();
    let buffer = terminal.backend().buffer();
    assert!(
        buffer
            .content
            .iter()
            .all(|c| c.fg == Color::Reset && c.bg == Color::Reset)
    );
    buffer
        .content
        .chunks(width as usize)
        .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn stable_selection_filter_and_preview_cache() {
    let start = Instant::now();
    let mut w = watch(start);
    let update = |w: &mut Watch<'_>, ids: &[u64]| {
        w.update(
            Snapshot::List(ids.iter().map(|&id| row(id)).collect()),
            start,
            DELAY,
        );
    };
    update(&mut w, &[1845, 1841, 1842]);
    assert_eq!(w.selected(), Some(1841));
    w.key(KeyCode::Down.into(), start);
    assert_eq!(w.selected(), Some(1842));
    assert_eq!(w.request(start), Some(Request::Workers));
    w.receive(
        Request::Workers,
        Ok(Snapshot::Workers(Workers::default())),
        start,
        DELAY,
    )
    .unwrap();
    assert_eq!(w.request(start), None);
    assert_eq!(
        w.request(start + Duration::from_secs(1)),
        Some(Request::Preview(1842))
    );
    w.receive(
        Request::Preview(1842),
        Ok(Snapshot::Test(Box::new(sample()))),
        start,
        DELAY,
    )
    .unwrap();
    assert_eq!(w.request(start + Duration::from_secs(1)), None);
    update(&mut w, &[1842, 1841, 1845]);
    assert_eq!(w.cursor, 0);
    assert_eq!(w.selected(), Some(1842));
    w.key(KeyCode::Char('m').into(), start);
    assert_eq!(w.visible().len(), 2);
    assert_eq!(w.selected(), Some(1842));
    update(&mut w, &[1841, 1845]);
    assert_eq!(w.selected(), Some(1845));
    assert!(!w.histories.contains_key(&1842) && !w.previews.contains_key(&1842));
    update(&mut w, &[1841]);
    assert!(render(&mut w, 80, 24).contains("Press m"));
    w.key(KeyCode::Char('m').into(), start);
    assert_eq!(w.selected(), Some(1841));
}

#[test]
fn dashboard_and_inspection_adapt_to_the_terminal() {
    let mut now = Instant::now();
    let mut w = watch(now);
    for (i, llr) in [-0.4, -0.87, -0.3, 0.2, 0.1, 0.8, 0.7, 1.1, 1.36]
        .into_iter()
        .enumerate()
    {
        let mut test = row(1842);
        test.llr = Some(llr);
        test.games = Some(12840 - (8 - i as u64) * 84);
        w.update(Snapshot::List(vec![test, row(1841), row(1845)]), now, DELAY);
        now += DELAY;
    }
    w.previews.insert(1842, Some(Preview::from(&sample())));
    let html =
        include_str!("../../../tests/fixtures/workers.html").replace("/test/1/", "/test/1842/");
    let workers = Workers::parse(&scraper::Html::parse_document(&html), Kind::Test).unwrap();
    w.receive(Request::Workers, Ok(Snapshot::Workers(workers)), now, DELAY)
        .unwrap();
    let dashboard = render(&mut w, 80, 24);
    assert!(!dashboard.contains("Trend"));
    let wide = render(&mut w, 108, 30);
    for col in ["Author", "Workers", "Threads", "≈MNPS"] {
        assert!(wide.contains(col), "{wide}");
    }
    assert!(render(&mut w, 56, 12).contains("31.6 MNPS"));

    for label in [
        "2 workers · 32 threads · ≈31.6 MNPS",
        "LLR history",
        "2,968 wins",
        "Awaiting approval",
        "16.8 games/s",
        "rewrite-lmr",
        "+1.36",
        "Inspect",
    ] {
        assert!(
            dashboard.contains(label),
            "{label} missing from {dashboard}"
        );
    }
    let sizes = [
        (1, 1),
        (32, 6),
        (42, 9),
        (56, 12),
        (68, 16),
        (80, 24),
        (110, 34),
    ];
    for (width, height) in sizes {
        let screen = render(&mut w, width, height);
        if width >= 30 {
            assert!(screen.contains("q Quit"), "{screen}");
        }
    }
    w.key(KeyCode::Enter.into(), now);
    let mut t = sample();
    t.games += 84;
    t.currentllr = 1.54;
    w.update(Snapshot::Test(Box::new(t)), now, DELAY);

    assert!(render(&mut w, 80, 24).contains("2 workers · 32 threads · ≈31.6 MNPS"));
    for label in [
        "LLR history",
        "Elo history",
        "Games per second",
        "Results over time",
    ] {
        for (width, height) in sizes {
            let text = render(&mut w, width, height);
            if width >= 30 {
                assert!(text.contains("q Quit"), "{text}");
            }
            if width >= 80 {
                assert!(text.contains(label), "{text}");
            }
        }
        w.key(KeyCode::Char('g').into(), now);
    }
    w.key(KeyCode::Char('d').into(), now);
    assert!(render(&mut w, 80, 24).contains("Bench 1234567"));
    w.key(KeyCode::Esc.into(), now);
    assert!(w.test.is_none());
    assert_eq!(w.selected(), Some(1842));
    assert_eq!(w.request(now), Some(Request::List));
}

#[test]
fn datagen_tracks_progress_and_speed_without_index_wdl() {
    let start = Instant::now();
    let mut w = watch(start);
    w.kind = Kind::DataGen;
    let target = 10_000_000;
    for i in 0..2 {
        let t = datagen_row(1842, 4_289_324 + i * 100, target);
        w.update(Snapshot::List(vec![t]), start + DELAY * i as u32, DELAY);
    }
    let now = start + DELAY * 2;
    let reading = w.rows[0].generation_json(&w.histories[&1842]).unwrap();
    assert_eq!(reading["eta_seconds"], 285529);
    assert_eq!(reading["games_per_hour"], 72000.);
    let list = render(&mut w, 108, 30);
    for expected in [
        "4,289,424",
        "10,000,000",
        "42.9%",
        "72,000 games/hour",
        "ETA ~3d 07h",
    ] {
        assert!(list.contains(expected), "{expected} missing from {list}");
    }
    w.key(KeyCode::Enter.into(), now);
    let mut t = sample();
    t.test_mode = "DATAGEN".into();
    t.max_games = target;
    t.games = 4_289_524;
    w.update(Snapshot::Test(Box::new(t)), now, DELAY);
    for graph in ["Games per hour", "Generated games", "Games per hour"] {
        for (width, height) in [(30, 6), (42, 10), (56, 12), (80, 24), (108, 30)] {
            let screen = render(&mut w, width, height);
            assert!(screen.contains("q Quit"), "{screen}");
            assert!(
                !screen.contains("LLR") && !screen.contains("Elo"),
                "{screen}"
            );
            if width >= 80 {
                for expected in [
                    graph,
                    "4,289,524 / 10,000,000 games",
                    "72,000 games/hour",
                    "ETA ~3d 07h",
                ] {
                    assert!(
                        screen.contains(expected),
                        "{expected} missing from {screen}"
                    );
                }
            }
        }
        w.key(KeyCode::Char('g').into(), now);
    }
}

#[test]
fn datagen_smooths_speed_graph_and_eta_but_keeps_game_counts_exact() {
    let start = Instant::now();
    let mut w = watch(start);
    w.kind = Kind::DataGen;
    let mut t = sample();
    t.test_mode = "DATAGEN".into();
    t.max_games = 15_000;
    let interval = Duration::from_secs(30);
    // A steady 10 games/s, followed by one batch at 50 games/s.
    for (i, games) in [0, 300, 1800].into_iter().enumerate() {
        let data = datagen_row(t.id, games, t.max_games);
        w.update(
            Snapshot::List(vec![data]),
            start + interval * i as u32,
            interval,
        );
    }
    let history = &w.histories[&t.id];
    let json = w.rows[0].generation_json(history).unwrap();
    assert_eq!(json["games_per_hour"], 108_000.);
    assert_eq!(json["eta_seconds"], 440);
    assert_eq!(json["games"], 1800);
    assert_eq!(json["progress_percent"], 12.);
    let list = render(&mut w, 108, 30);
    for expected in [
        "108,000 games/hour",
        "ETA ~7m 20s",
        "+1,500 games since refresh",
    ] {
        assert!(list.contains(expected), "{expected} missing from {list}");
    }

    // Switching from the queue to inspection must preserve the same estimate.
    let now = start + interval * 3;
    w.key(KeyCode::Enter.into(), now);
    t.games = 1800;
    w.update(Snapshot::Test(Box::new(t)), now, interval);
    let detail = render(&mut w, 108, 30);
    for expected in [
        "54,000 games/hour",
        "ETA ~14m 40s",
        "+0 games since refresh",
        "1,800 / 15,000 games",
        "116,640", // graph peak of 108,000 plus 8% padding
    ] {
        assert!(
            detail.contains(expected),
            "{expected} missing from {detail}"
        );
    }
}

#[test]
fn fixed_games_and_pending_have_distinct_views() {
    let now = Instant::now();
    let mut w = watch(now);
    let mut t = sample();
    t.approved = false;
    w.update(Snapshot::Test(Box::new(t)), now, DELAY);
    let text = render(&mut w, 80, 24);
    assert!(text.contains("Awaiting approval") && !text.contains("games/s"));
    w.test = None;
    let mut t = sample();
    t.test_mode = "GAMES".into();
    t.games -= 84;
    w.update(Snapshot::Test(Box::new(t)), now, DELAY);
    let text = render(&mut w, 80, 24);
    assert!(text.contains("ETA —"));
    let mut t = sample();
    t.test_mode = "GAMES".into();
    w.update(Snapshot::Test(Box::new(t)), now + DELAY, DELAY);
    let text = render(&mut w, 80, 24);

    assert!(text.contains("64.2%") && text.contains("ETA ~7m 07s") && !text.contains("LLR"));
    for _ in 0..3 {
        w.key(KeyCode::Char('g').into(), now);
        assert_ne!(w.graph, Graph::Llr);
    }
}

#[test]
fn stale_inspection_cannot_replace_the_dashboard_and_refresh_is_read_only() {
    let now = Instant::now();
    let mut w = watch(now);
    w.update(Snapshot::List(vec![row(1842)]), now, DELAY);
    w.key(KeyCode::Enter.into(), now);
    assert_eq!(w.request(now), Some(Request::Inspect(1842)));
    w.busy = true;
    assert!(w.key(KeyCode::Esc.into(), now));
    assert_eq!(w.request(now), None);
    w.receive(
        Request::Inspect(1842),
        Ok(Snapshot::Test(Box::new(sample()))),
        now,
        DELAY,
    )
    .unwrap();
    assert!(w.test.is_none());
    assert_eq!(w.request(now), Some(Request::List));
    w.update(Snapshot::List(vec![row(1842)]), now, DELAY);
    w.key(KeyCode::Char('r').into(), now);
    assert_eq!(w.request(now), Some(Request::List));
    w.busy = true;
    assert!(!w.key(KeyCode::Char('q').into(), now));
}

#[test]
fn narrow_terminals_keep_the_quit_hint_and_selection_visible() {
    let now = Instant::now();
    let mut w = watch(now);
    let mut rows: Vec<_> = (100..130).map(row).collect();
    rows.push(row(1845));
    w.update(Snapshot::List(rows), now, DELAY);
    w.key(KeyCode::End.into(), now);
    for width in [30, 32, 38, 40, 48, 50, 52, 57, 68, 80] {
        let screen = render(&mut w, width, 16);
        assert!(
            screen.contains("1845") && screen.contains("q Quit"),
            "{screen}"
        );
    }
    w.key(KeyCode::Home.into(), now);
    let mut t = sample();
    t.dev.name = "棋譜\x1b[2J\nlong-name-with-controls".into();
    w.update(Snapshot::Test(Box::new(t)), now, DELAY);
    w.key(KeyCode::Char('d').into(), now);
    for width in [30, 32, 38, 40, 48, 50, 52, 57, 68, 80] {
        let screen = render(&mut w, width, 16);
        assert!(
            !screen.contains('\x1b') && screen.contains("q Quit"),
            "{screen}"
        );
    }
}

#[test]
fn live_frames_use_muted_colors_and_highlight_real_changes() {
    let now = Instant::now();
    let mut w = watch(now);
    w.update(Snapshot::List(vec![row(1842)]), now, DELAY);
    let mut changed = row(1842);
    changed.llr = Some(-0.16);
    w.update(Snapshot::List(vec![changed]), now + DELAY, DELAY);
    let mut terminal = Terminal::new(TestBackend::new(96, 24)).unwrap();
    for seconds in [0, 2] {
        terminal
            .draw(|f| view::draw(f, &mut w, now + DELAY + Duration::from_secs(seconds), true))
            .unwrap();
        let buffer = terminal.backend().buffer();
        assert!(buffer.content.iter().any(|c| c.fg == ui::RED));
        assert!(buffer.content.iter().any(|c| c.fg == ui::GREEN));
        assert_eq!(
            buffer
                .content
                .iter()
                .any(|c| c.modifier.contains(ratatui::style::Modifier::UNDERLINED)),
            seconds == 0
        );
    }
}

#[test]
fn worker_failures_clear_counts_without_disrupting_refresh_or_history() {
    let now = Instant::now();
    let mut w = watch(now);
    w.update(Snapshot::List(vec![row(1842)]), now, DELAY);
    w.update(Snapshot::Workers(Workers::default()), now, DELAY);
    assert_eq!(w.capacity(1842), Some(Capacity::default()));
    w.receive(
        Request::Workers,
        Err(anyhow::anyhow!("unavailable")),
        now + Duration::from_secs(1),
        DELAY,
    )
    .unwrap();
    assert!(w.capacity(1842).is_none());
    assert_eq!(w.histories[&1842].points.len(), 1);
    assert_eq!(w.next, now + DELAY);
    assert_eq!(w.request(now + DELAY), Some(Request::List));
    w.update(Snapshot::List(vec![row(1845)]), now + DELAY, DELAY);
    assert_eq!(w.request(now + DELAY), None);
}
