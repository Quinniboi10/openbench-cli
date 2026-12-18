use super::*;
use crate::status::watch::tests::{datagen_row, row, sample};
use feed::{Inspection, State};
use ratatui::{Terminal, backend::TestBackend};
use std::{collections::BTreeMap, sync::Mutex};

fn active() -> State {
    let mut state = State::default();
    state.username = "quinn".into();
    state
}

fn inspect(state: &mut State, id: JobId) {
    state.inspection = Some(Inspection {
        id,
        test: None,
        history: super::super::history::History::session(),
        error: None,
    });
}

fn render(b: &mut Board, servers: &Snapshot<'_>, now: Instant, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    let mut cfg = Config::default();
    for server in servers.keys() {
        cfg.servers.insert(
            server.to_string(),
            crate::config::Profile {
                username: "quinn".into(),
                url: "https://example.org/".into(),
                requires_login: false,
                default_preset: None,
                default_datagen_preset: None,
            },
        );
    }
    term.draw(|f| render::draw(f, b, servers, &cfg, now, false))
        .unwrap();
    let cells = &term.backend().buffer().content;
    assert!(
        cells
            .iter()
            .all(|c| c.fg == Color::Reset && c.bg == Color::Reset)
    );
    cells
        .chunks(usize::from(w))
        .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn duplicate_ids_are_scoped_to_the_server_and_kind_across_filters_and_refreshes() {
    let start = Instant::now();
    let a = Mutex::new(active());
    let b = Mutex::new(active());
    let mut servers = BTreeMap::from([
        ("MattBench", a.lock().unwrap()),
        ("OpenBench", b.lock().unwrap()),
    ]);
    let mut board = Board::new(None);
    for i in 0..=6 {
        let now = start + Duration::from_secs(10 * i);
        let mut test = row(1842);
        test.llr = Some(i as f64 * 0.3 - 0.5);
        test.games = Some(12000 + i * 140);
        servers
            .get_mut("MattBench")
            .unwrap()
            .observe(vec![test, datagen_row(1842, 1000 + i * 10, 1000000)], now);
        servers
            .get_mut("OpenBench")
            .unwrap()
            .observe(vec![row(1841), row(1845)], now);
        board.synchronize(&mut servers, now);
    }
    let now = start + Duration::from_secs(61);
    let first = render(&mut board, &servers, now, 108, 30);
    println!("{first}");
    for label in [
        "MattBench",
        "OpenBench",
        "Tests",
        "DataGen",
        "Chaos",
        "Prelude",
        "LLR",
        "2 running",
        "1 pending",
    ] {
        assert!(first.contains(label), "{label} missing from {first}");
    }
    let test = JobId(Kind::Test, 1842);
    assert_eq!(
        servers["MattBench"].job(test).unwrap().history.rate(),
        Some(14.)
    );
    assert_eq!(
        servers["MattBench"]
            .job(JobId(Kind::DataGen, 1842))
            .unwrap()
            .history
            .hourly(),
        Some(3600.)
    );
    board.key(KeyCode::Down.into(), &servers);
    board.synchronize(&mut servers, now);
    let current = board.selected.clone().unwrap();
    assert_eq!(current.server, "OpenBench");
    let mut duplicate = row(1842);
    duplicate.games = Some(100);
    servers
        .get_mut("OpenBench")
        .unwrap()
        .observe(vec![duplicate, row(1841)], now);
    board.synchronize(&mut servers, now);
    assert_eq!(board.selected.as_ref(), Some(&current));
    assert_eq!(servers["OpenBench"].job(test).unwrap().history.rate(), None);
    board.key(KeyCode::Char('m').into(), &servers);
    board.synchronize(&mut servers, now);
    assert_eq!(board.entries(&servers, Kind::Test, now).len(), 2);
    board.filter = Some("OpenBench".into());
    board.synchronize(&mut servers, now);
    assert_eq!(
        board.selected.unwrap(),
        Target {
            server: "OpenBench".into(),
            job: test
        }
    );
    assert_eq!(
        servers["MattBench"].job(test).unwrap().history.points.len(),
        7
    );
}

#[test]
fn stale_index_preserves_history_and_only_confirmed_completions_notify() {
    let at = Instant::now();
    let mut s = active();
    let id = JobId(Kind::Test, 1842);
    s.observe(vec![row(1842), row(1841)], at);
    s.failed(&anyhow::anyhow!("Unavailable"));
    assert_eq!(s.status(), "Offline");
    assert!(s.notices.is_empty());
    assert_eq!(s.job(id).unwrap().history.points.len(), 1);
    s.observe(vec![row(1842)], at + Duration::from_secs(10));
    assert_eq!(s.status(), "Connected");
    assert_eq!(s.job(id).unwrap().history.points.len(), 2);
    let mut other = sample();
    other.id = 1841;
    other.finished = true;
    other.author = "engine-dev".into();
    s.detail(JobId(Kind::Test, 1841), Ok(other), at);
    assert!(s.notices.is_empty());
    s.observe(vec![], at + Duration::from_secs(20));
    assert!(s.notices.is_empty());
    assert!(s.jobs.is_empty());
    let mut result = sample();
    result.finished = true;
    result.passed = true;
    s.detail(id, Ok(result), at + Duration::from_secs(21));
    assert_eq!(s.notices.len(), 1);
    assert!(s.notices.front().unwrap().title.contains("Passed"));
}

#[test]
fn inspection_keeps_finished_history_until_dismissal_and_does_not_notify_for_old_ids() {
    let at = Instant::now();
    let mut s = active();
    let id = JobId(Kind::Test, 1842);
    s.observe(vec![row(id.1)], at);
    inspect(&mut s, id);
    s.detail(id, Ok(sample()), at);
    s.observe(vec![], at + Duration::from_secs(10));
    let mut t = sample();
    t.finished = true;
    t.failed = true;
    t.games += 200;
    s.detail(id, Ok(t), at + Duration::from_secs(10));
    s.observe(vec![], at + Duration::from_secs(20));
    assert_eq!(s.notices.len(), 1);
    assert_eq!(s.job(id).unwrap().history.added(), Some(200));
    s.close();
    assert!(s.jobs.is_empty() && s.inspection.is_none());
    inspect(&mut s, id);
    let mut t = sample();
    t.finished = true;
    s.detail(id, Ok(t), at);
    assert_eq!(s.notices.len(), 1);
}

#[test]
fn zoom_filters_graph_readings_but_keeps_rates_and_counts() {
    let at = Instant::now();
    let id = JobId(Kind::DataGen, 1842);
    let data = Mutex::new(active());
    let mut servers = BTreeMap::from([("lab", data.lock().unwrap())]);
    let s = servers.get_mut("lab").unwrap();
    let mut t = sample();
    t.test_mode = "DATAGEN".into();
    t.games = 1200;
    t.max_games = 2000;
    for (secs, games) in [(0, 0), (30, 900), (900, 1000), (930, 1100), (960, 1200)] {
        s.observe(
            vec![datagen_row(id.1, games, t.max_games)],
            at + Duration::from_secs(secs),
        );
    }
    inspect(s, id);
    let now = at + Duration::from_secs(961);
    s.detail(id, Ok(t), now);
    let mut board = Board::new(None);
    board.inspecting = Some(Target {
        server: "lab".into(),
        job: id,
    });
    board.synchronize(&mut servers, now);
    let all = render(&mut board, &servers, now, 108, 30);
    for _ in 0..5 {
        board.key(KeyCode::Char(']').into(), &servers);
    }
    let zoomed = render(&mut board, &servers, now, 108, 30);
    assert!(
        all.contains("116,640") && !zoomed.contains("116,640"),
        "{zoomed}"
    );
    for screen in [&all, &zoomed] {
        for text in [
            "1,200 / 2,000 games",
            "+100 games since refresh",
            "games/hour",
            "ETA ~",
        ] {
            assert!(screen.contains(text), "{screen}");
        }
    }
    assert!(zoomed.contains("5m"));
    for _ in 0..4 {
        board.key(KeyCode::Char('[').into(), &servers);
    }
    assert_eq!(all, render(&mut board, &servers, now, 108, 30));
}

#[test]
fn navigation_and_pages_fit_small_and_wide_terminals() {
    let at = Instant::now();
    let data = Mutex::new(active());
    let mut servers = BTreeMap::from([("lab", data.lock().unwrap())]);
    servers
        .get_mut("lab")
        .unwrap()
        .observe(vec![row(1842), datagen_row(4, 22, 30)], at);
    let mut board = Board::new(None);
    board.key(KeyCode::Up.into(), &servers);
    assert!(board.nav);
    board.key(KeyCode::Enter.into(), &servers);
    assert!(!board.nav);
    for page in Page::ALL {
        assert_eq!(board.page, page);
        board.synchronize(&mut servers, at);
        for (width, height) in [
            (1, 1),
            (32, 8),
            (43, 10),
            (56, 18),
            (80, 24),
            (108, 30),
            (144, 48),
        ] {
            let text = render(&mut board, &servers, at, width, height);
            if width >= 32 {
                assert!(text.contains("q Quit"), "{text}");
            }
            if width == 80 {
                println!("{text}");
            }
        }
        board.key(KeyCode::Tab.into(), &servers);
    }
}

#[test]
fn post_submit_selection_ignores_existing_jobs_and_identical_ids_on_other_servers() {
    let now = Instant::now();
    let a = Mutex::new(active());
    let b = Mutex::new(active());
    let mut servers = BTreeMap::from([("one", a.lock().unwrap()), ("two", b.lock().unwrap())]);
    for server in servers.values_mut() {
        server.observe(vec![row(1842), row(1843)], now);
    }
    let mut board = Board::new(None);
    board.submitted = Some(Submitted {
        server: "two".into(),
        previous: [1842].into_iter().collect(),
        job: crate::create::Submission {
            engine: "Prelude".into(),
            dev: "rewrite-lmr".into(),
        },
        after: now,
    });
    board.synchronize(&mut servers, now);
    assert_eq!(
        board.selected.unwrap(),
        Target {
            server: "two".into(),
            job: JobId(Kind::Test, 1843)
        }
    );
}

#[test]
fn no_profiles_offline_and_empty_queues_have_distinct_messages() {
    let now = Instant::now();
    let mut b = Board::new(None);
    let data = Mutex::new(active());
    let mut snapshot = BTreeMap::new();
    assert!(render(&mut b, &snapshot, now, 80, 24).contains("Add a server"));
    snapshot.insert("lab", data.lock().unwrap());
    assert!(render(&mut b, &snapshot, now, 80, 24).contains("Connecting to"));
    snapshot
        .get_mut("lab")
        .unwrap()
        .failed(&anyhow::anyhow!("offline"));
    let error = render(&mut b, &snapshot, now, 80, 24);
    assert!(error.contains("Queue unavailable") && !error.contains("No running"));
    snapshot.get_mut("lab").unwrap().observe(Vec::new(), now);
    assert!(render(&mut b, &snapshot, now, 80, 24).contains("No running"));
}
