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
    drive(lab, args, steps, color, |_| {})
}

fn drive(
    lab: &Lab,
    args: &[&str],
    steps: &[(&str, &[u8])],
    color: bool,
    mut on_step: impl FnMut(usize),
) -> String {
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
            on_step(sent);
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

#[test]
fn manager_setup_verifies_the_profile_and_leaves_the_terminal_clean() {
    let lab = Lab::new();
    fs::remove_file(&lab.config).unwrap();
    terminal(&lab, &[], &[("Name", b"\x1b")]);
    assert!(!lab.config.exists());
    let input = format!("{}\r", lab.url);
    let log = terminal(
        &lab,
        &[],
        &[
            ("Name", b"home\r"),
            ("URL", input.as_bytes()),
            ("username", b"chessplayer\r"),
            ("Chaos", b"q"),
        ],
    );
    assert!(log.contains("Verified"));
    let profiles = fs::read_to_string(&lab.config).unwrap();
    lab.assert_no_secret(&profiles);
    assert!(profiles.contains("[servers.home]"));
    let state = lab.state.lock().unwrap();
    assert_eq!(
        &state.requests[..4],
        [
            "GET /api/config/",
            "GET /login/",
            "POST /login/",
            "GET /profile/"
        ]
    );
}

#[test]
fn manager_never_transfers_the_startup_password_to_a_replacement_profile() {
    let lab = Lab::new();
    let other = Lab::new();
    let url = format!("{}\r", other.url);
    terminal(
        &lab,
        &[],
        &[
            ("Chaos", b"\t\t\t"),
            ("Manage", b"\r"),
            ("Reconnect", b"\x1b[F\r"),
            ("confirm", b"yes\r"),
            ("Removed", b"n"),
            ("Name", b"lab\r"),
            ("URL", url.as_bytes()),
            ("username", b"chessplayer\r"),
            ("password", b"\x1b"),
            ("Manage", b"q"),
        ],
    );
    let config = fs::read_to_string(&lab.config).unwrap();
    assert!(!config.contains("[servers.lab]"));
    assert_eq!(other.state.lock().unwrap().requests, ["GET /api/config/"]);
}

#[test]
fn manager_sidebar_arrows_open_the_datagen_queue() {
    let lab = Lab::new();
    let log = terminal(
        &lab,
        &[],
        &[
            ("Chaos", b"\x1b[D"),
            ("Move", b"\x1b[B"),
            ("60.0%", b"\x1b[C\r"),
            ("Games per hour", b"q"),
        ],
    );
    assert!(log.contains("Sidebar"));
    assert!(lab.writes().is_empty());
}

#[test]
fn manager_polls_both_kinds_and_filtered_servers_with_overlapping_ids() {
    let lab = Lab::new();
    let second = Lab::new();
    lab.configure(&format!(
        "[servers.other]\nusername='other'\nurl='{}'",
        second.url
    ));
    let log = terminal(
        &lab,
        &["--server", "lab"],
        &[
            ("31.6", b"s"),
            ("Show server", b"\x1b[H\r"),
            ("2 running", b"\t"),
            ("60.0%", b"\r"),
            ("Games per hour", b"]"),
            ("6h", b"g"),
            ("latest", b"\x1b"),
            ("Inspect", b"q"),
        ],
    );
    assert!(log.contains("other") && log.contains("lab"));
    for l in [&lab, &second] {
        assert!(l.writes().is_empty());
        let s = l.state.lock().unwrap();
        assert_eq!(s.requests.iter().filter(|r| *r == "GET /index/").count(), 1);
        assert_eq!(
            s.requests.iter().filter(|r| *r == "GET /machines/").count(),
            1
        );
    }
}

#[test]
fn manager_creation_and_preview_reuse_validation_and_isolate_repositories() {
    let lab = Lab::new();
    lab.checkout();
    let preview = terminal(
        &lab,
        &[],
        &[
            ("Chaos", b"p"),
            ("Select", b"\r"),
            ("checkout", b"\r"),
            ("Finish", b"\r"),
            ("Inspect", b"q"),
        ],
    );
    assert!(preview.contains("3216531") && preview.contains("1234567"));
    assert!(lab.writes().is_empty());
    let log = terminal(
        &lab,
        &[],
        &[
            ("Chaos", b"n"),
            ("Select", b"\r"),
            ("checkout", b"chaos\r"),
            ("development", b"\r"),
            ("Clear", b"bad branch\r"),
            ("Invalid", b"\x15patch\r"),
            ("Submit", b"\x1b[H\r"),
            ("Submitted", b"q"),
        ],
    );
    assert!(log.contains("(server)"));
    assert_eq!(lab.writes(), ["POST /test/new/"]);
    let state = lab.state.lock().unwrap();
    let fields = &state.forms[0];
    for (key, value) in [
        ("dev_engine", "Chaos"),
        ("dev_branch", "patch"),
        ("base_branch", "trunk"),
        ("dev_bench", ""),
        ("base_bench", ""),
        ("info", ""),
    ] {
        assert_eq!(fields[key], value);
    }
}

#[test]
fn manager_stopping_needs_typed_confirmation_and_never_deletes() {
    let lab = Lab::new();
    terminal(
        &lab,
        &[],
        &[
            ("Chaos", b"\r"),
            ("Performance", b"x"),
            ("confirm", b"y\r"),
            ("Performance", b"q"),
        ],
    );
    assert!(lab.writes().is_empty());
    let log = terminal(
        &lab,
        &[],
        &[
            ("Chaos", b"\r"),
            ("Performance", b"x"),
            ("confirm", b"yes\r"),
            ("Dismiss", b"\rq"),
        ],
    );
    assert!(log.contains("preserved"));
    assert_eq!(lab.writes(), ["POST /test/1/STOP/"]);
}

#[test]
fn manager_rechecks_a_datagen_that_finishes_during_stop_confirmation() {
    let lab = Lab::new();
    let log = drive(
        &lab,
        &[],
        &[
            ("Chaos", b"\t"),
            ("60.0%", b"\r"),
            ("Games per hour", b"x"),
            ("confirm", b"yes\r"),
            ("Dismiss", b"q"),
        ],
        false,
        |step| {
            if step == 3 {
                lab.state.lock().unwrap().finish_datagen = Some(1);
            }
        },
    );
    // The terminal may move the cursor over the space between the words.
    assert!(log.contains("already") && log.contains("finished"));
    assert!(
        lab.state
            .lock()
            .unwrap()
            .requests
            .iter()
            .filter(|s| *s == "GET /api/workload/4/info/")
            .count()
            >= 2
    );
    assert!(lab.writes().is_empty());
}

#[test]
fn manager_browses_merged_presets_without_creating_a_workload() {
    let lab = Lab::new();
    lab.checkout();
    let log = terminal(
        &lab,
        &[],
        &[
            ("Chaos", b"\t\t"),
            ("Browse", b"\r"),
            ("Select", b"\r"),
            ("checkout", b"\r"),
            ("STC", b"stc\r"),
            ("book.epd", b"\x1b"),
            ("STC", b"\x1b"),
            ("Browse", b"q"),
        ],
    );
    assert!(log.contains("8.0+0.08"));
    assert!(lab.writes().is_empty());
}

#[test]
fn manager_offline_server_recovers_without_losing_the_session() {
    let lab = Lab::new();
    lab.state.lock().unwrap().index_failures = 1;
    let log = terminal(&lab, &[], &[("Offline", b"r"), ("Chaos", b"q")]);
    assert!(log.contains("connected"));
    assert!(lab.writes().is_empty());
}

#[test]
fn manager_retries_a_private_server_outage_without_asking_for_a_new_password() {
    let lab = Lab::new();
    lab.configure("[display]\nrefresh_interval=1");
    {
        let mut state = lab.state.lock().unwrap();
        state.private = true;
        state.login_unavailable = true;
    }
    let log = terminal(&lab, &[], &[("Offline", b""), ("Chaos", b"q")]);
    assert!(!log.contains("Login required"));
    assert!(lab.writes().is_empty());
}

#[test]
fn manager_can_save_a_completed_datagen_by_id() {
    let lab = Lab::new();
    let bytes = include_bytes!("../fixtures/7.pgn.tar");
    lab.state.lock().unwrap().archive = Some(bytes.to_vec());
    terminal(
        &lab,
        &[],
        &[
            ("Chaos", b"\t"),
            ("60.0%", b"a"),
            ("Select", b"\r"),
            ("ID", b"7\r"),
            ("archive", b"\r"),
            ("Saved", b"q"),
        ],
    );
    assert_eq!(fs::read(lab.repo.join("7.pgn.tar")).unwrap(), bytes);
    assert!(lab.writes().is_empty());
}

#[test]
fn manager_tracks_hidden_jobs_and_queues_results_while_editing_preferences() {
    let lab = Lab::new();
    lab.configure("[display]\nrefresh_interval=1");
    let mut observed_in_form = false;
    let log = drive(
        &lab,
        &[],
        &[
            ("Chaos", b","),
            ("Configuration", b"\x1b"),
            ("Dismiss", b"\rq"),
        ],
        false,
        |step| {
            if step != 1 {
                return;
            }
            {
                let mut server = lab.state.lock().unwrap();
                server.index = Some(
                    r#"<table><tr><th>Active</th></tr>
                <tr><td><a href="/user/other/">other</a><div class="owner-engine">Chaos</div></td>
                <td><a href="/test/1/">lmr</a></td><td class="statblock">LLR: -0.10<br>Games: 12 W: 2 L: 4 D: 6</td></tr>
                <tr><th>Finished</th></tr></table>"#,
                );
                server.finish_datagen = Some(1);
            }
            // Keep the editor open until the reader verifies the missing DataGen.
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(3) {
                if lab
                    .state
                    .lock()
                    .unwrap()
                    .requests
                    .iter()
                    .any(|s| s == "GET /api/workload/4/info/")
                {
                    observed_in_form = true;
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
        },
    );
    assert!(observed_in_form);
    assert!(log.contains("Completed"));
    assert!(lab.writes().is_empty());
}

#[test]
fn manager_server_filter_never_changes_which_account_is_mine() {
    let lab = Lab::new();
    let second = Lab::new();
    lab.configure(&format!(
        "[servers.other]\nusername='other'\nurl='{}'",
        second.url
    ));
    let log = terminal(
        &lab,
        &[],
        &[("2 running", b"m"), ("Mine", b"\r"), ("Performance", b"q")],
    );
    assert!(log.contains("Mine"));
    assert!(
        second
            .state
            .lock()
            .unwrap()
            .requests
            .iter()
            .any(|s| s == "GET /api/workload/1/info/")
    );
    assert!(lab.writes().is_empty() && second.writes().is_empty());
}

#[test]
fn manager_unavailable_login_leaves_the_healthy_server_usable() {
    let lab = Lab::new();
    let other = Lab::new();
    lab.state.lock().unwrap().private = true;
    lab.state.lock().unwrap().login_fails = true;
    lab.configure(&format!(
        "[servers.other]\nusername='other'\nurl='{}'",
        other.url
    ));
    let log = terminal(&lab, &[], &[("Login", b"\r"), ("Performance", b"q")]);
    assert!(log.contains("Chaos"));
    assert_eq!(
        lab.state
            .lock()
            .unwrap()
            .requests
            .iter()
            .filter(|s| *s == "POST /login/")
            .count(),
        1
    );
    assert!(other.writes().is_empty());
}

#[test]
fn manager_datagen_creation_offers_server_engine_and_review_even_with_a_filter() {
    let lab = Lab::new();
    lab.checkout();
    terminal(
        &lab,
        &["--server", "lab"],
        &[
            ("Chaos", b"\t"),
            ("60.0%", b"n"),
            ("Select", b"\r"),
            ("checkout", b"\r"),
            ("target", b"\r"),
            ("Clear", b"2500\r"),
            ("Submit", b"\x1b[H\r"),
            ("Submitted", b"q"),
        ],
    );
    assert_eq!(lab.writes(), ["POST /datagen/new/"]);
    let state = lab.state.lock().unwrap();
    assert_eq!(state.forms[0]["dev_engine"], "Prelude");
    assert_eq!(state.forms[0]["datagen_max_games"], "2500");
    assert_eq!(state.forms[0]["dev_branch"], state.forms[0]["base_branch"]);
}
