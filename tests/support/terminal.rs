//! Exercise the real terminal paths with an isolated Linux pseudo-terminal.
use super::Lab;
use rustix::{
    fs::{OFlags, fcntl_setfl},
    pty::{self, OpenptFlags},
    termios::{Winsize, tcsetwinsize},
};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::process::CommandExt,
    process::Stdio,
    thread,
    time::{Duration, Instant},
};

fn terminal(lab: &Lab, args: &[&str], steps: &[(&str, &[u8])]) -> String {
    let log = capture(lab, args, steps, false);
    let fullscreen = !args.contains(&"status") || args.contains(&"--watch");
    assert_eq!(log.contains("\x1b[?1049h"), fullscreen);
    assert_eq!(log.contains("\x1b[?1049l"), fullscreen);
    assert!(!log.contains("38;2;"), "NO_COLOR was ignored");
    log
}

fn capture(lab: &Lab, args: &[&str], steps: &[(&str, &[u8])], color: bool) -> String {
    let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
    let mut master = File::from(pty::openpt(flags).unwrap());
    pty::grantpt(&master).unwrap();
    pty::unlockpt(&master).unwrap();
    let slave = pty::ioctl_tiocgptpeer(&master, flags).unwrap();
    tcsetwinsize(
        &slave,
        Winsize {
            ws_row: 30,
            ws_col: 108,
            ws_xpixel: 0,
            ws_ypixel: 0,
        },
    )
    .unwrap();
    fcntl_setfl(&master, OFlags::NONBLOCK).unwrap();
    let mut cmd = lab.cmd(args);
    // Detach from the caller's /dev/tty so crossterm measures the test PTY.
    // SAFETY: the child only calls the async-signal-safe setsid syscall before exec.
    unsafe {
        cmd.pre_exec(|| rustix::process::setsid().map(|_| ()).map_err(Into::into));
    }
    if color {
        cmd.env_remove("NO_COLOR");
    } else {
        cmd.env("NO_COLOR", "1");
    }
    let mut child = cmd
        .env("TERM", "xterm-256color")
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave))
        .spawn()
        .unwrap();
    let mut log = Vec::new();
    let mut sent = 0;
    let mut since = 0;
    let start = Instant::now();
    loop {
        let mut chunk = [0; 4096];
        if let Ok(n) = master.read(&mut chunk)
            && n > 0
        {
            log.extend_from_slice(&chunk[..n]);
        } else if child.try_wait().unwrap().is_some() {
            break;
        }
        if let Some((when, keys)) = steps.get(sent)
            && String::from_utf8_lossy(&log[since..]).contains(when)
        {
            master.write_all(keys).unwrap();
            since = log.len();
            sent += 1;
        }
        if start.elapsed() > Duration::from_secs(6) {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("terminal command {args:?} stalled after {sent} key sequences");
        }
        thread::sleep(Duration::from_millis(10));
    }
    let status = child.wait().unwrap();
    let log = String::from_utf8_lossy(&log).into_owned();
    assert!(status.success(), "terminal command {args:?} failed");
    assert_eq!(sent, steps.len());
    lab.assert_no_secret(&log);
    log
}

#[test]
fn shashin_fits_the_terminal_and_leaves_the_prompt_unstyled() {
    let lab = Lab::new();
    let art = capture(&lab, &["shashin"], &[], true);
    assert!(art.contains("\x1b[38;2;") && art.contains(";48;2;"));
    assert!(!art.contains("\x1b[2J") && !art.contains("\x1b[?"));
    assert_eq!(art.lines().count(), 29);
    for row in art.lines() {
        assert_eq!(row.matches('▀').count(), 74);
        assert!(row.ends_with("\x1b[0m"));
    }
    let plain = capture(&lab, &["shashin"], &[], false);
    assert!(plain.is_ascii() && !plain.contains('\x1b'));
    assert_eq!(plain.lines().count(), art.lines().count());
    assert_eq!(plain, capture(&lab, &["--headless", "shashin"], &[], true));
    assert!(lab.state.lock().unwrap().requests.is_empty());
}

#[test]
fn status_snapshot_stays_in_the_shell() {
    let lab = Lab::new();
    let list = terminal(&lab, &["status"], &[]);
    assert!(list.contains("1 running") && list.contains("Awaiting approval"));
    assert!(list.contains("Chaos") && list.contains("-0.12") && !list.contains("Trend"));
    let detail = terminal(&lab, &["status", "1"], &[]);
    assert!(detail.contains("Prelude #1") && detail.contains("patch  vs  main"));
    assert!(detail.contains("1234567") && detail.contains("7654321"));
    assert!(lab.writes().is_empty());
}

#[test]
fn dashboard_inspects_tests_and_returns_to_the_filtered_list() {
    let lab = Lab::new();
    let log = terminal(
        &lab,
        &["status", "--watch"],
        &[
            ("Inspect", b"\r"),
            ("Performance", b"g"),
            ("Elo", b"d"),
            ("Bench", b"\x1b"),
            ("Inspect", b"m"),
            ("All", b"\r"),
            ("approval", b"q"),
        ],
    );
    assert!(log.contains("Workers") && log.contains("Threads") && log.contains("Graph"));
    assert!(!log.contains("Trend"));
    assert!(lab.writes().is_empty());
    let state = lab.state.lock().unwrap();
    for id in [1, 2] {
        assert!(
            state
                .requests
                .contains(&format!("GET /api/workload/{id}/info/"))
        );
    }
}

#[test]
fn live_worker_totals_use_one_directory_read_and_follow_the_local_alias() {
    let lab = Lab::new();
    terminal(&lab, &["status", "--watch"], &[("31.6", b"q")]);
    {
        let mut state = lab.state.lock().unwrap();
        assert_eq!(
            state
                .requests
                .iter()
                .filter(|r| *r == "GET /machines/")
                .count(),
            1
        );
        state.requests.clear();
        state.workers_redirect = true;
    }
    let log = terminal(
        &lab,
        &["status", "1", "--watch", "--interval", "1"],
        &[("31.6", b"r"), ("since", b"q")],
    );
    assert!(log.contains("MNPS"));
    let state = lab.state.lock().unwrap();
    assert_eq!(
        state
            .requests
            .iter()
            .filter(|r| *r == "GET /machines/")
            .count(),
        1
    );
    assert!(state.requests.contains(&"GET /workers/".to_string()));
    assert!(state.requests.iter().all(|r| r.starts_with("GET ")));
}

#[test]
fn individual_watch_recovers_a_failed_read_and_leaves_final_result() {
    let lab = Lab::new();
    lab.state.lock().unwrap().fail_poll = Some(2);
    let log = terminal(&lab, &["status", "5", "--watch", "--interval", "1"], &[]);
    assert!(log.contains("60.0%") && log.contains("503"));
    let (_, final_result) = log.split_once("\x1b[?1049l").unwrap();
    assert!(final_result.contains("FINISHED") && final_result.contains("12 / 20 games"));
    assert_eq!(lab.state.lock().unwrap().polls, 3);
    assert!(lab.writes().is_empty());
}

#[test]
fn escape_cancels_without_creating_a_test() {
    let lab = Lab::new();
    lab.checkout();
    let before = fs::read(&lab.config).unwrap();
    terminal(&lab, &["new", "--preset", "STC"], &[("Submit", b"\x1b")]);
    terminal(&lab, &["config"], &[("Configuration", b"\x1b")]);
    assert_eq!(fs::read(&lab.config).unwrap(), before);
    assert!(lab.writes().is_empty());
}

#[test]
fn interactive_picker_and_preview_cannot_submit() {
    let lab = Lab::new();
    lab.checkout();
    lab.configure("");
    let log = terminal(
        &lab,
        &["new", "--dry-run"],
        &[("STC", b"stc\r"), ("Finish", b"\r")],
    );
    assert!(log.contains("No test submitted"));
    assert!(lab.writes().is_empty());
}

#[test]
fn interactive_review_submits_once_and_watch_can_quit() {
    let lab = Lab::new();
    lab.checkout();
    terminal(&lab, &["new"], &[("Submit", b"\r")]);
    assert_eq!(lab.writes(), ["POST /test/new/"]);
    terminal(&lab, &["status", "--watch"], &[("Refresh", b"q")]);
}

#[test]
fn datagen_review_can_supply_missing_games_preview_and_cancel() {
    let lab = Lab::new();
    lab.checkout();
    terminal(
        &lab,
        &["datagen", "new", "--games", "100"],
        &[("Submit DataGen", b"\x1b")],
    );
    let preview = terminal(
        &lab,
        &["datagen", "new", "--dry-run"],
        &[
            ("Set game target", b"\r"),
            ("Clear", b"5000\r"),
            ("Finish", b"\x1b[H\r"),
        ],
    );
    assert!(preview.contains("No DataGen submitted") && preview.contains("5000"));
    assert!(!preview.contains("SPRT bounds"));
    assert!(lab.writes().is_empty());
    terminal(
        &lab,
        &["datagen", "new", "--games", "100"],
        &[("Submit DataGen", b"\r")],
    );
    assert_eq!(lab.writes(), ["POST /datagen/new/"]);
}

#[test]
fn datagen_dashboard_and_final_summary_show_progress_instead_of_ratings() {
    let lab = Lab::new();
    let list = terminal(&lab, &["datagen", "status"], &[]);
    assert!(
        list.contains("Progress") && list.contains("Awaiting approval") && list.contains("60.0%")
    );
    let log = terminal(
        &lab,
        &["datagen", "status", "--watch", "--mine"],
        &[
            ("80.0", b"\r"),
            ("Graph", b"g"),
            // The graph titles share letters. Ratatui only repaints changed cells.
            ("latest", b"d"),
            ("Genfens", b"q"),
        ],
    );
    assert!(log.contains("ETA") && !log.contains("Elo") && !log.contains("LLR"));
    {
        let mut state = lab.state.lock().unwrap();
        state.polls = 0;
        state.finish_datagen = Some(2);
        state.workers_redirect = true;
    }
    let log = terminal(
        &lab,
        &["datagen", "status", "4", "--watch", "--interval", "1"],
        &[],
    );
    let (_, result) = log.split_once("\x1b[?1049l").unwrap();
    assert!(
        result.contains("COMPLETED")
            && result.contains("22 / 20 games")
            && result.contains("100.0%")
    );
    assert!(lab.writes().is_empty());
}

#[test]
fn editing_config_and_switching_preset_in_review() {
    let lab = Lab::new();
    lab.checkout();
    terminal(
        &lab,
        &["config"],
        &[
            ("Configuration", b"\t\r"),
            ("Clear", b"\x15LTC\r"),
            ("Configuration", b"\x1b[F\r"),
        ],
    );
    let saved = fs::read_to_string(&lab.config).unwrap();
    assert!(saved.contains("LTC"));
    terminal(
        &lab,
        &["new"],
        &[
            ("Submit", b"\t\t\t\r"),
            ("filter", b"stc\r"),
            ("Submit", b"\x1b[H\r"),
        ],
    );
    assert_eq!(
        lab.state.lock().unwrap().forms[0]["dev_time_control"],
        "8.0+0.08"
    );
    assert_eq!(saved, fs::read_to_string(&lab.config).unwrap());
}
