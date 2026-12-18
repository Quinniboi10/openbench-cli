mod support;

use serde_json::Value;
use std::fs;
use support::Lab;

#[test]
fn shashin_is_hidden_and_prints_plain_art_without_a_server() {
    let lab = Lab::new();
    let (help, err) = lab.ok(&["--help"]);
    assert!(help.contains("status") && !help.contains("shashin"));
    assert!(err.is_empty());

    let (art, err) = lab.ok(&["shashin"]);
    assert!(err.is_empty());
    assert!(art.ends_with('\n') && art.contains('@') && art.contains('.'));
    assert!(art.lines().count() > 20);
    assert!(art.lines().all(|line| line.len() == 80
        && line.bytes().all(|b| b.is_ascii_graphic() || b == b' ')));
    assert!(lab.state.lock().unwrap().requests.is_empty());

    fs::remove_file(&lab.config).unwrap();
    assert_eq!(lab.ok(&["--headless", "shashin"]), (art, String::new()));
    assert!(!lab.config.exists());
    assert!(lab.error(&["shashin", "unexpected"]).contains("unexpected"));
}

#[test]
fn uncommitted_warning_only_for_staged_or_unstaged_changes() {
    let lab = Lab::new();
    lab.checkout();
    let preview = |expected| {
        let (out, err) = lab.ok(&["new", "--headless", "--dry-run"]);
        assert!(!out.contains("Uncommitted changes"));
        assert_eq!(
            err.matches("Uncommitted changes will not be tested")
                .count(),
            expected,
            "{err}"
        );
    };

    preview(0);
    let file = lab.repo.join("engine.cpp");
    fs::write(&file, "initial\n").unwrap();
    preview(0); // Untracked files alone are quiet.
    lab.git(&["add", "engine.cpp"]);
    preview(1);
    lab.git(&["commit", "-q", "-m", "Engine\nBench: 1234567"]);
    lab.git(&["update-ref", "refs/remotes/origin/patch", "HEAD"]);
    preview(0);
    fs::write(&file, "edited\n").unwrap();
    preview(1);
    fs::write(&file, "initial\n").unwrap();
    preview(0);
    assert!(lab.writes().is_empty());
}

#[test]
fn validates_login_even_when_config_is_public() {
    let lab = Lab::new();
    let original = fs::read(&lab.config).unwrap();
    let add = [
        "--headless",
        "server",
        "add",
        "second",
        &lab.url,
        "--username",
        "chessplayer",
    ];
    lab.state.lock().unwrap().login_fails = true;
    let err = lab.error(&add);
    assert!(err.contains("Account check failed") && err.contains("login failed"));
    assert_eq!(original, fs::read(&lab.config).unwrap());
    lab.state.lock().unwrap().login_fails = false;
    lab.ok(&add);
    let (list, err) = lab.ok(&["server", "list"]);
    assert!(err.is_empty());
    assert!(list.contains("* lab") && list.contains("second"));
    lab.ok(&["--server", "second", "status"]);
    lab.ok(&["--headless", "server", "login", "second"]);
    lab.ok(&["--headless", "server", "remove", "second"]);
    assert!(!lab.ok(&["server", "list"]).0.contains("second"));
    assert!(lab.writes().is_empty());
}

#[test]
fn preview_and_submission_use_same_settings() {
    let lab = Lab::new();
    lab.checkout();
    let settings = lab.config.with_extension("experiment");
    fs::write(
        &settings,
        "preset='LTC'\npriority=2\ndev_net='prelude09'\nsprt=[-1.0,2.0]\n",
    )
    .unwrap();
    let args = [
        "--headless",
        "new",
        "--config",
        settings.to_str().unwrap(),
        "--priority",
        "4",
        "--preset",
        "STC",
    ];
    let before = fs::read(&lab.config).unwrap();
    let (text, warnings) = lab.ok(&[&args[..], &["--dry-run"]].concat());
    assert_eq!(fs::read(&lab.config).unwrap(), before);
    for check in [
        "prelude08",
        "prelude09",
        "History 16384",
        "3216531",
        "1234567",
        "8.0+0.08",
        "book.epd",
        "github.com/example/Prelude",
    ] {
        assert!(text.contains(check), "{text}");
    }
    assert!(!text.contains("11111111") && !text.contains("22222222"));
    assert!(warnings.contains("preset 'STC' (CLI) overrides 'LTC' (experiment)"));
    assert!(warnings.contains("priority '4' (CLI) overrides '2' (experiment)"));
    assert!(lab.writes().is_empty());
    lab.ok(&args);
    assert_eq!(lab.writes(), ["POST /test/new/"]);
    let state = lab.state.lock().unwrap();
    let fields = &state.forms[0];
    for (key, value) in [
        ("test_mode", "SPRT"),
        ("test_bounds", "[-1, 2]"),
        ("dev_branch", "patch"),
        ("base_branch", "main"),
        ("dev_repo", "https://github.com/example/Prelude"),
        ("base_repo", "https://github.com/example/Prelude"),
        ("dev_network", "22222222"),
        ("base_network", "11111111"),
        ("dev_time_control", "8.0+0.08"),
        ("dev_bench", "3216531"),
        ("base_bench", "1234567"),
        ("info", "History 16384"),
        ("priority", "4"),
        ("isa_regex", "."),
        ("uarch_regex", "."),
        ("scale_nps", "1500000"),
        ("book_name", "book.epd"),
    ] {
        assert_eq!(fields[key], value, "{key}");
    }
}

#[test]
fn incomplete_and_unsupported_inputs_never_submit() {
    let lab = Lab::new();
    lab.checkout();
    assert!(lab.error(&["new"]).contains("terminal"));
    for (flag, value, message) in [
        ("--preset", "Fixed", "Only SPRT"),
        ("--dev-net", "prelude0", "Unknown network"),
        ("--base-net", "duplicate", "Ambiguous network"),
        ("--engine", "Unknown", "Unknown engine"),
        ("--preset", "fast", "Unknown preset"),
        ("--tc", "abc", "time control"),
        ("--workload-size", "0", "positive"),
        ("--base-bench", "0", "base bench"),
    ] {
        assert!(
            lab.error(&["new", "--headless", flag, value])
                .contains(message),
            "{value}"
        );
    }
    lab.configure("");
    assert!(lab.error(&["--headless", "new"]).contains("Missing preset"));
    assert!(lab.writes().is_empty());
}

#[test]
fn stacked_branch_and_unpublished_revision() {
    let lab = Lab::new();
    lab.checkout();
    lab.git(&["branch", "rewrite", "patch"]);
    lab.git(&[
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "Second change [bench 9876543]",
    ]);
    let (preview, err) = lab.ok(&["new", "--dry-run"]);
    assert!(preview.contains("Second change") && !preview.contains("[bench"));
    assert!(err.contains("rewrite") && err.contains("at last fetch"));
    assert!(lab.error(&["--headless", "new"]).contains("Push or fetch"));
    lab.git(&["update-ref", "refs/remotes/origin/patch", "patch"]);
    lab.git(&["commit", "-q", "--allow-empty", "-m", "No count"]);
    assert!(lab.error(&["new", "--dry-run"]).contains("--dev-bench"));
    assert!(lab.writes().is_empty());
}

#[test]
fn explicit_description_and_overrides_are_preserved() {
    let lab = Lab::new();
    lab.checkout();
    lab.configure("headless=true\ndefault_preset='LTC'\n[engines.Prelude]\ndefault_preset='STC'");
    let (_, warnings) = lab.ok(&[
        "new",
        "--description",
        "Keep Bench: 12345",
        "--sprt",
        "-1",
        "3",
        "--base-net",
        "",
        "--tc",
        "N=10000",
    ]);
    assert!(warnings.contains("engine config"));
    let state = lab.state.lock().unwrap();
    let form = &state.forms[0];
    assert_eq!(form["info"], "Keep Bench: 12345");
    assert_eq!(form["test_bounds"], "[-1, 3]");
    assert_eq!(form["base_network"], "");
    assert_eq!(form["base_time_control"], "N=10000");
}

#[test]
fn creation_is_not_replayed_after_unknown_outcome() {
    let lab = Lab::new();
    lab.checkout();
    lab.state.lock().unwrap().fail_create = true;
    assert!(
        lab.error(&["new", "--headless"])
            .contains("before retrying")
    );
    assert_eq!(lab.writes(), ["POST /test/new/"]);
}

#[test]
fn status_filters_types_and_uses_full_profile_name() {
    let lab = Lab::new();
    let (plain, err) = lab.ok(&["status"]);
    assert!(err.is_empty() && !plain.contains('\x1b'));
    assert!(plain.contains("Pending") && plain.contains("Running") && plain.contains("-0.12"));
    assert!(!plain.contains("Tune") && !plain.contains("DataGen") && !plain.contains("Finished"));
    lab.state.lock().unwrap().private = true;
    let (output, err) = lab.ok(&["status", "--mine", "--json"]);
    assert!(err.is_empty() && !output.contains('\x1b'));
    let results: Vec<Value> = serde_json::from_str(&output).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["author"], "chessplayer");
    assert_eq!(results[0]["state"], "Pending");
    assert!(results[0]["elo"].is_null() && results[0]["games"].is_null());
    for (id, kind) in [("3", "Tune"), ("4", "DataGen"), ("404", "does not exist")] {
        let result = lab.cmd(&["status", id, "--json"]).output().unwrap();
        assert!(result.stdout.is_empty() && !result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains(kind));
        assert!(lab.error(&["stop", id, "--headless"]).contains(kind));
    }
    assert!(lab.writes().is_empty());
}

#[test]
fn fixed_games_watch_exits_after_final_json_line() {
    let lab = Lab::new();
    assert!(
        lab.error(&["--headless", "status", "5", "--watch"])
            .contains("--json")
    );
    let (out, err) = lab.ok(&[
        "--headless",
        "status",
        "5",
        "--watch",
        "--interval",
        "1",
        "--json",
    ]);
    assert!(err.is_empty());
    let updates = out
        .lines()
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(updates.len(), 2);
    assert_eq!(updates[0]["test_mode"], "GAMES");
    assert_eq!(updates[0]["state"], "Running");
    assert_eq!(updates[1]["state"], "Finished");
}

#[test]
fn stop_confirms_success_and_never_deletes() {
    let lab = Lab::new();
    assert!(lab.error(&["stop", "1"]).contains("terminal"));
    lab.state.lock().unwrap().reject_stop = true;
    assert!(
        lab.error(&["stop", "1", "--headless"])
            .contains("Stop rejected")
    );
    lab.state.lock().unwrap().reject_stop = false;
    assert!(lab.ok(&["--headless", "stop", "1"]).0.contains("Stopped"));
    assert!(
        lab.error(&["stop", "1", "--headless"])
            .contains("already finished")
    );
    assert_eq!(lab.writes(), ["POST /test/1/STOP/", "POST /test/1/STOP/"]);
}

#[test]
fn malformed_workload_is_an_error_without_a_write() {
    let lab = Lab::new();
    lab.state.lock().unwrap().bad_reply = true;
    assert!(lab.error(&["--headless", "stop", "1"]).contains("workload"));
    assert!(lab.writes().is_empty());
}

#[cfg(target_os = "linux")]
#[path = "support/terminal.rs"]
mod terminal;

#[test]
fn previews_read_public_and_private_configuration_without_login_sessions() {
    let lab = Lab::new();
    lab.checkout();
    lab.ok(&["new", "--dry-run"]);
    {
        let mut state = lab.state.lock().unwrap();
        assert!(state.requests.iter().all(|s| s.starts_with("GET /api/")));
        state.requests.clear();
        state.private = true;
    }
    lab.ok(&["new", "--dry-run"]);
    let state = lab.state.lock().unwrap();
    assert_eq!(
        state.requests,
        [
            "GET /api/config/",
            "POST /api/config/",
            "POST /api/config/Prelude/",
            "POST /api/networks/Prelude/"
        ]
    );
}

#[test]
fn explicit_git_revision_is_resolved_before_posting() {
    let lab = Lab::new();
    lab.checkout();
    lab.ok(&["new", "--headless", "--dev", "HEAD", "--base", "HEAD~1"]);
    let state = lab.state.lock().unwrap();
    let posted = &state.forms[0];
    for key in ["dev_branch", "base_branch"] {
        assert_eq!(posted[key].len(), 40);
        assert!(posted[key].chars().all(|c| c.is_ascii_hexdigit()));
    }
    assert_eq!(posted["base_bench"], "1234567");
}

#[test]
fn no_remote_tracking_refs_requires_confirmation() {
    let lab = Lab::new();
    lab.checkout();
    for branch in ["HEAD", "patch", "main"] {
        lab.git(&[
            "update-ref",
            "--no-deref",
            "-d",
            &format!("refs/remotes/origin/{branch}"),
        ]);
    }
    assert!(lab.error(&["new", "--headless"]).contains("Cannot confirm"));
    assert!(lab.writes().is_empty());
}

#[test]
fn stale_local_base_uses_the_tracked_commit_and_its_bench() {
    let lab = Lab::new();
    lab.checkout();
    lab.git(&["branch", "-f", "main", "patch"]);
    let (_, err) = lab.ok(&["--headless", "new"]);
    assert!(err.contains("main") && err.contains("last fetch"));
    let state = lab.state.lock().unwrap();
    assert_eq!(state.forms[0]["base_bench"], "1234567");
}

#[test]
fn setup_validates_transport_and_config_without_echoing_bad_input() {
    let lab = Lab::new();
    let original = fs::read(&lab.config).unwrap();
    let try_url = |url: &str| {
        lab.error(&[
            "server",
            "add",
            "test",
            url,
            "--username",
            "chessplayer",
            "--headless",
        ])
    };
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    assert!(try_url(&format!("http://{address}")).contains("Cannot reach OpenBench"));
    assert!(try_url("http://example.invalid").contains("HTTPS"));
    let err = try_url("https://example.invalid/?invalid_field=discard");
    assert!(!err.contains("discard"));
    assert_eq!(original, fs::read(&lab.config).unwrap());
    fs::write(&lab.config, "headless = 'discard'\n").unwrap();
    let error = lab.error(&["server", "list"]);
    assert!(error.contains("TOML") && !error.contains("discard"));
    let (path, err) = lab.ok(&["config", "--path"]);
    assert!(err.is_empty());
    assert_eq!(path.trim(), lab.config.to_str().unwrap());
}

#[test]
fn missing_git_and_explicit_engine_have_distinct_outcomes() {
    let lab = Lab::new();
    let dir = lab.repo.parent().unwrap();
    let failure = lab.cmd(&["presets"]).current_dir(dir).output().unwrap();
    assert!(!failure.status.success());
    assert!(String::from_utf8_lossy(&failure.stderr).contains("--engine"));
    let result = lab
        .cmd(&["presets", "STC", "--engine", "Prelude"])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(result.status.success());
    let out = String::from_utf8(result.stdout).unwrap();
    assert!(out.contains("book.epd") && out.contains("8.0+0.08"));
    assert!(lab.writes().is_empty());
}

#[test]
fn private_profile_avoids_anonymous_workload_reads_after_setup() {
    let lab = Lab::new();
    lab.state.lock().unwrap().private = true;
    lab.ok(&["--headless", "server", "login", "lab"]);
    lab.ok(&["status", "1", "--json"]);
    let requests = lab.state.lock().unwrap().requests.clone();
    assert!(!requests.iter().any(|s| s.starts_with("GET /api/workload/")));
    assert!(requests.contains(&"POST /api/workload/1/info/".to_owned()));
}

// MattBench has separate sections and tables. Only alternating rows have
// test-row-shaded, and the same class also occurs on note rows.
const MATT_INDEX: &str = r#"<div class="tests-page" id="live-tests" data-live>
<section class="tests-section" aria-labelledby="pending-heading">
<h2 id="pending-heading">Awaiting approval</h2>
<table class="index-tests hoverable"><tbody>
<tr class=""><td class="test-author"><a href="/user/chessplayer/">chessplayer</a></td>
<td class="test-engine">Prelude</td><td class="test-revision"><a class="revision-link" href="/test/2/">patch</a></td>
<td class="statblock">LLR: 0.00<br>Games: 0 W: 0 L: 0 D: 0</td></tr>
</tbody></table></section>
<section class="tests-section" aria-labelledby="active-heading"><h2 id="active-heading">Active <span>2 workers</span></h2>
<table class="index-tests hoverable"><thead><tr class="table-header"><th>Author</th></tr></thead>
<tbody><tr class="table-small-header"><th>Priority 1</th></tr>
<tr class=""><td class="test-author"><a href="/user/other/">other</a></td><td class="test-engine">Chaos</td>
<td class="test-revision"><a href="/test/1/">lmr</a></td>
<td class="statblock">LLR: 1.12 (-2.94, 2.94)<br>Games: 12 W: 4 L: 2 D: 6<br>Progress: 23.5%</td></tr>
<tr class="test-notes-row test-row-shaded" hidden><td>Notes</td></tr>
<tr class="test-row-shaded"><td class="test-author"><a href="/user/chessplayer/">chessplayer</a></td>
<td class="test-engine">Prelude</td><td class="test-revision"><a href="/test/5/">fixed</a></td>
<td class="statblock">Elo: 1.20 +- 5.60 (95%)<br>Games: 32 W: 9 L: 8 D: 15</td></tr>
<tr><td class="test-revision"><a href="/tune/3/">tune</a></td></tr>
<tr><td class="test-author"><a href="/user/chessplayer/">chessplayer</a></td>
<td class="test-engine">Prelude</td><td class="test-revision"><a href="/datagen/4/">data</a></td>
<td class="statblock">Generated 4289424/10000000 Games<br>Elo: -0.20 +- 0.60 (95%) [N=10000000]<br>
Games: 4289424 W: 1600000 L: 1600000 D: 1089424<br>Progress: 42.9%</td></tr>
</tbody></table></section>
<section class="tests-section" aria-labelledby="finished-heading"><h2 id="finished-heading">Finished</h2>
<table class="index-tests"><tr><td class="test-revision"><a href="/test/6/">done</a></td></tr></table>
</section></div>"#;

#[test]
fn mattbench_profile_accepts_the_sectioned_index_and_checks_login() {
    let lab = Lab::new();
    lab.state.lock().unwrap().index = Some(MATT_INDEX);
    let add = [
        "--headless",
        "server",
        "add",
        "mattbench",
        &lab.url,
        "--username",
        "chessplayer",
    ];
    let original = fs::read(&lab.config).unwrap();
    lab.state.lock().unwrap().login_fails = true;
    let err = lab.error(&add);
    assert!(err.contains("Account check failed") && err.contains("login failed"));
    assert_eq!(original, fs::read(&lab.config).unwrap());
    lab.state.lock().unwrap().login_fails = false;
    lab.ok(&add);
    assert!(lab.ok(&["server", "list"]).0.contains("mattbench"));
    assert!(lab.writes().is_empty());
}

#[test]
fn mattbench_status_handles_separate_tables_and_notes() {
    let lab = Lab::new();
    lab.state.lock().unwrap().index = Some(MATT_INDEX);
    let (out, err) = lab.ok(&["status", "--json"]);
    assert!(err.is_empty());
    let tests: Vec<Value> = serde_json::from_str(&out).unwrap();
    assert_eq!(tests.len(), 3);
    assert_eq!(tests[0]["state"], "Pending");
    assert!(tests[0]["games"].is_null());
    assert_eq!(tests[1]["engine"], "Chaos");
    assert_eq!(tests[1]["llr"], 1.12);
    assert_eq!(tests[2]["test_mode"], "GAMES");
    let mine = lab.ok(&["status", "--mine"]).0;
    assert!(mine.contains("fixed") && !mine.contains("lmr"));
    let (out, err) = lab.ok(&["datagen", "status", "--mine", "--json"]);
    assert!(err.is_empty());
    let datagens: Vec<Value> = serde_json::from_str(&out).unwrap();
    assert_eq!(datagens.len(), 1);
    assert_eq!(datagens[0]["games"], 4289424);
    assert_eq!(datagens[0]["max_games"], 10000000);
    lab.state.lock().unwrap().index = Some(
        r#"<div id="live-tests"><section aria-labelledby="finished-heading"><h2>Finished</h2></section></div>"#,
    );
    assert_eq!(lab.ok(&["status", "--json"]).0.trim(), "[]");
}

#[test]
fn malformed_public_catalog_does_not_receive_credentials() {
    let lab = Lab::new();
    lab.state.lock().unwrap().invalid_catalog = true;
    let original = fs::read(&lab.config).unwrap();
    let err = lab.error(&["--headless", "server", "login", "lab"]);
    assert!(err.contains("Server check failed") && err.contains("configuration"));
    assert_eq!(original, fs::read(&lab.config).unwrap());
    assert!(
        !lab.state
            .lock()
            .unwrap()
            .requests
            .iter()
            .any(|r| r.starts_with("POST"))
    );
}

#[test]
fn server_setup_does_not_fetch_the_test_index() {
    let lab = Lab::new();
    lab.state.lock().unwrap().index = Some("<html>Layout under construction</html>");
    lab.ok(&[
        "--headless",
        "server",
        "add",
        "custom",
        &lab.url,
        "--username",
        "chessplayer",
    ]);
    let state = lab.state.lock().unwrap();
    assert_eq!(
        state.requests,
        [
            "GET /api/config/",
            "GET /login/",
            "POST /login/",
            "GET /profile/"
        ]
    );
}

#[test]
fn manager_requires_a_terminal_before_contacting_any_server() {
    let lab = Lab::new();
    for args in [&[][..], &["--headless"], &["--server", "lab"]] {
        let result = lab.cmd(args).output().unwrap();
        assert_eq!(result.status.code(), Some(2));
        assert!(result.stdout.is_empty());
        let message = String::from_utf8_lossy(&result.stderr);
        assert!(message.contains("interactive terminal") && message.contains("Usage:"));
    }
    assert!(lab.ok(&["--help"]).0.contains("manage all servers"));
    assert!(lab.state.lock().unwrap().requests.is_empty());
}
