mod support;

use serde_json::{Value, json};
use std::fs;
use support::Lab;

// A Python tarfile archive containing one bz2-compressed PGN, as written by PGNWatcher.
const ARCHIVE: &[u8] = include_bytes!("fixtures/7.pgn.tar");

#[test]
fn datagen_self_play_defaults_and_dry_run() {
    let lab = Lab::new();
    lab.checkout();
    lab.configure("default_preset='STC'\n[engines.Prelude]\nbase='main'");
    lab.state.lock().unwrap().datagen_presets = Some(json!({}));
    let args = [
        "datagen",
        "new",
        "--headless",
        "--games",
        "1000000",
        "--dev-net",
        "prelude09",
    ];
    let before = fs::read(&lab.config).unwrap();
    let (out, err) = lab.ok(&[&args[..], &["--dry-run"]].concat());
    assert!(err.is_empty(), "{err}");
    for value in [
        "DataGen dry run",
        "Game target",
        "1000000",
        "History 16384",
        "COMPACT",
        "No DataGen submitted",
    ] {
        assert!(out.contains(value), "{out}");
    }
    for value in ["prelude09", "3216531", "N=5000"] {
        assert_eq!(out.matches(value).count(), 2, "{out}");
    }
    for value in ["STC", "SPRT", "1234567", "22222222", "book.epd"] {
        assert!(!out.contains(value), "{out}");
    }
    assert_eq!(before, fs::read(&lab.config).unwrap());
    assert!(
        lab.state
            .lock()
            .unwrap()
            .requests
            .iter()
            .all(|r| r.starts_with("GET /api/"))
    );
    let (out, err) = lab.ok(&args);
    assert!(err.is_empty() && out.contains("Submitted DataGen"));
    assert_eq!(lab.writes(), ["POST /datagen/new/"]);
    let state = lab.state.lock().unwrap();
    let form = &state.forms[0];
    for (key, value) in [
        ("datagen_max_games", "1000000"),
        ("datagen_play_reverses", "NO"),
        ("datagen_custom_genfens", ""),
        ("upload_pgns", "COMPACT"),
        ("book_name", "NONE"),
        ("info", "History 16384"),
        ("dev_branch", "patch"),
        ("base_branch", "patch"),
        ("dev_bench", "3216531"),
        ("base_bench", "3216531"),
        ("dev_network", "22222222"),
        ("base_network", "22222222"),
        ("dev_time_control", "N=5000"),
        ("base_time_control", "N=5000"),
        ("isa_regex", "."),
        ("uarch_regex", "."),
    ] {
        assert_eq!(form[key], value, "{key}");
    }
    assert!(!form.keys().any(|k| k.starts_with("test_")));
}

#[test]
fn datagen_presets_experiment_and_overrides_stay_separate_from_tests() {
    let lab = Lab::new();
    lab.checkout();
    lab.configure("default_preset='STC'\ndefault_datagen_preset='default'\n[engines.Prelude]\ndefault_datagen_preset='Fast'");
    lab.state.lock().unwrap().datagen_presets = Some(json!({
        "default":{"both_time_control":"N=1000","base_branch":"main","both_options":"Threads=1 Hash=32"},
        "Fast":{"datagen_max_games":100,"datagen_play_reverses":"YES","both_network":"22222222",
                "datagen_custom_genfens":"depth 5","unrelated":"ignore"}
    }));
    let listing = lab.ok(&["datagen", "presets"]).0;
    assert!(listing.contains("Fast") && !listing.contains("STC"));
    let details = lab.ok(&["datagen", "presets", "fast"]).0;
    assert!(
        details.contains("N=1000")
            && details.contains("prelude09")
            && !details.contains("22222222")
    );
    assert!(!lab.ok(&["presets"]).0.contains("Fast"));
    let file = lab.config.with_extension("experiment");
    fs::write(
        &file,
        "games=200\nplay_reverses=false\ngenfens='depth 10'\nbase_net=''",
    )
    .unwrap();
    let (_, err) = lab.ok(&[
        "--headless",
        "datagen",
        "new",
        "--config",
        file.to_str().unwrap(),
        "--games",
        "500",
        "--tc",
        "N=2500",
        "--book",
        "book.epd",
        "--upload-pgns",
        "VERBOSE",
    ]);
    assert!(
        err.contains("engine config")
            && err.contains("overrides '100' (preset)")
            && err.contains("overrides '200' (experiment)"),
        "{err}"
    );
    lab.ok(&[
        "--headless",
        "datagen",
        "new",
        "--play-reverses",
        "--genfens",
        "depth 8",
    ]);
    lab.ok(&["--headless", "new"]);
    let state = lab.state.lock().unwrap();
    let form = &state.forms[0];
    for (key, value) in [
        ("datagen_max_games", "500"),
        ("datagen_custom_genfens", "depth 10"),
        ("datagen_play_reverses", "NO"),
        ("book_name", "book.epd"),
        ("upload_pgns", "VERBOSE"),
        ("base_branch", "main"),
        ("base_bench", "1234567"),
        ("dev_bench", "3216531"),
        ("dev_network", "22222222"),
        ("base_network", ""),
        ("base_time_control", "N=2500"),
        ("dev_options", "Threads=1 Hash=32"),
    ] {
        assert_eq!(form[key], value, "{key}");
    }
    assert!(!form.contains_key("unrelated"));
    assert_eq!(state.forms[1]["datagen_max_games"], "100");
    assert_eq!(state.forms[1]["datagen_play_reverses"], "YES");
    assert_eq!(state.forms[1]["datagen_custom_genfens"], "depth 8");
    let test = &state.forms[2];
    assert_eq!(test["test_mode"], "SPRT");
    assert_eq!(test["upload_pgns"], "FALSE");
    assert!(!test.keys().any(|k| k.starts_with("datagen_")));
}

#[test]
fn incomplete_invalid_and_cross_mode_inputs_never_write() {
    let lab = Lab::new();
    lab.checkout();
    assert!(
        lab.error(&["datagen", "new", "--games", "5"])
            .contains("terminal")
    );
    for (args, message) in [
        (&[][..], "--games"),
        (&["--games", "0"], "positive"),
        (&["--games", "18446744073709551615"], "positive"),
        (&["--games", "5", "--preset", "STC"], "Unknown preset"),
        (&["--games", "5", "--upload-pgns", "FALSE"], "COMPACT"),
        (&["--games", "5", "--book", "unknown"], "opening book"),
        (&["--games", "5", "--genfens", "bad\"args"], "double quotes"),
        (
            &["--games", "5", "--genfens", "bad\nargs"],
            "control characters",
        ),
        (&["--games", "5", "--genfens", &"a".repeat(257)], "256"),
        (
            &["--games", "5", "--dev-net", "22222222"],
            "Unknown network",
        ),
        (
            &["--games", "5", "--play-reverses", "sometimes"],
            "invalid value",
        ),
        (&["--games", "5", "--sprt", "1", "2"], "unexpected argument"),
    ] {
        let err = lab.error(&[&["datagen", "new", "--headless"][..], args].concat());
        assert!(err.contains(message), "{args:?}: {err}");
    }
    assert!(
        lab.error(&["new", "--headless", "--games", "100"])
            .contains("unexpected argument")
    );
    let file = lab.config.with_extension("experiment");
    fs::write(&file, "sprt=[0.0,2.0]\ngames=5").unwrap();
    for cmd in [&["datagen", "new"][..], &["new"]] {
        assert!(
            lab.error(&[cmd, &["--headless", "--config", file.to_str().unwrap()]].concat())
                .contains("unsupported setting")
        );
    }
    lab.git(&[
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "New revision [bench 7654321]",
    ]);
    let args = ["datagen", "new", "--headless", "--games", "20"];
    assert!(lab.error(&args).contains("Push or fetch"));
    let (preview, err) = lab.ok(&[&args[..], &["--dry-run"]].concat());
    assert_eq!(preview.matches("7654321").count(), 2);
    assert_eq!(err.matches("at last fetch").count(), 1);
    assert!(lab.writes().is_empty());
}

#[test]
fn private_profile_keeps_datagen_default_after_login() {
    let lab = Lab::new();
    lab.checkout();
    let config = fs::read_to_string(&lab.config).unwrap();
    fs::write(&lab.config, config + "default_datagen_preset='Quick'\n").unwrap();
    {
        let mut state = lab.state.lock().unwrap();
        state.private = true;
        state.datagen_presets =
            Some(json!({"Quick":{"datagen_max_games":500,"datagen_play_reverses":"YES"}}));
    }
    lab.ok(&["--headless", "server", "login", "lab"]);
    lab.state.lock().unwrap().requests.clear();
    let (out, err) = lab.ok(&[
        "datagen",
        "new",
        "--headless",
        "--dry-run",
        "--play-reverses",
        "no",
    ]);
    assert!(out.contains("Quick") && out.contains("500") && out.contains("NO"));
    assert!(err.contains("overrides 'YES' (preset)"));
    assert_eq!(
        lab.state.lock().unwrap().requests,
        [
            "POST /api/config/",
            "POST /api/config/Prelude/",
            "POST /api/networks/Prelude/"
        ]
    );
    assert!(lab.writes().is_empty());
}

#[test]
fn malformed_datagen_data_fails_without_affecting_tests() {
    let lab = Lab::new();
    lab.checkout();
    let new = ["--headless", "datagen", "new", "--games", "100"];
    lab.state.lock().unwrap().datagen_presets = Some(json!([]));
    assert!(lab.error(&new).contains("engine configuration"));
    assert!(lab.ok(&["new", "--dry-run"]).0.contains("SPRT dry run"));
    lab.state.lock().unwrap().datagen_presets =
        Some(json!({"default":{"datagen_play_reverses":"sometimes"}}));
    assert!(lab.error(&new).contains("Play reverses"));
    lab.state.lock().unwrap().index = Some(
        r#"<table><tr><th>Active</th></tr>
        <tr><td><a href="/user/test">test</a><div class="owner-engine">Example</div></td>
        <td><a href="/datagen/123/">main</a></td><td class="statblock">Elo: 2.50<br>Games: 7 W: 2 L: 2 D: 3</td></tr>
        <tr><th>Finished</th></tr></table>"#,
    );
    let result = lab.cmd(&["datagen", "status", "--json"]).output().unwrap();
    assert!(!result.status.success() && result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("Invalid DataGen statistics"));
    assert_eq!(lab.ok(&["status", "--json"]).0.trim(), "[]");
    assert!(
        lab.error(&["datagen", "status", "6", "--mine"])
            .contains("--mine")
    );
    assert!(lab.writes().is_empty());
}

#[test]
fn datagen_never_replays_a_write() {
    let lab = Lab::new();
    lab.checkout();
    lab.state.lock().unwrap().fail_create = true;
    assert!(
        lab.error(&["--headless", "datagen", "new", "--games", "200"])
            .contains("before retrying")
    );
    assert_eq!(lab.writes(), ["POST /datagen/new/"]);
}

#[test]
fn datagen_status_uses_generated_counts_even_without_wdl() {
    let lab = Lab::new();
    let (out, err) = lab.ok(&["datagen", "status"]);
    assert!(err.is_empty());
    assert!(
        out.contains("Pending")
            && out.contains("Running")
            && out.contains("60.0%")
            && out.contains("100000"),
        "{out}"
    );
    for text in ["LLR", "Elo", "lmr", "Tune", "done", "\x1b"] {
        assert!(!out.contains(text), "{out}");
    }
    let list = |flags: &[&str]| {
        let (out, err) = lab.ok(&[&["datagen", "status", "--json"][..], flags].concat());
        assert!(err.is_empty());
        serde_json::from_str::<Vec<Value>>(&out).unwrap()
    };
    let all = list(&[]);
    assert_eq!(all.len(), 2);
    let pending = all.iter().find(|v| v["state"] == "Pending").unwrap();
    assert!(pending["games"].is_null());
    assert!(pending["progress_percent"].is_null());
    assert_eq!(pending["max_games"], 100000);
    lab.state.lock().unwrap().private = true;
    let mine = list(&["--mine"]);
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0]["test_mode"], "DATAGEN");
    assert_eq!(mine[0]["id"], 4);
    assert_eq!(mine[0]["games"], 12);
    assert_eq!(mine[0]["max_games"], 20);
    assert_eq!(mine[0]["progress_percent"], 60.);
    assert!(mine[0].get("elo").is_none() && mine[0].get("llr").is_none());
    let (out, err) = lab.ok(&["datagen", "status", "4", "--json", "--mine"]);
    assert!(err.is_empty());
    let value: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(value["play_reverses"], true);
    assert_eq!(value["genfens_args"], "depth 6");
    assert_eq!(value["state"], "Running");
    assert!(value.get("elo").is_none() && value.get("currentllr").is_none());
    let plain = lab.ok(&["datagen", "status", "4"]).0;
    assert!(
        plain.contains("12 / 20")
            && plain.contains("COMPACT")
            && plain.contains("depth 6")
            && !plain.contains("Elo")
    );
    assert!(lab.writes().is_empty());
}

#[test]
fn datagen_json_watch_ends_when_the_target_is_reached() {
    let lab = Lab::new();
    assert!(
        lab.error(&["datagen", "status", "4", "--watch", "--headless"])
            .contains("--json")
    );
    lab.state.lock().unwrap().finish_datagen = Some(3);
    let (out, err) = lab.ok(&[
        "--headless",
        "datagen",
        "status",
        "4",
        "--watch",
        "--interval",
        "1",
        "--json",
    ]);
    assert!(err.is_empty());
    let updates: Vec<Value> = out
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(updates.len(), 3);
    assert_eq!(updates[0]["state"], "Running");
    assert_eq!(updates[0]["progress_percent"], 60.);
    assert!(updates[0]["games_per_hour"].is_null());
    assert_eq!(updates[1]["games_per_hour"], 0.);
    assert!(updates[1]["eta_seconds"].is_null());
    assert_eq!(updates[2]["state"], "Completed");
    assert_eq!(updates[2]["progress_percent"], 100.);
    // After an idle poll, a single 10-game batch should not produce a spike.
    let hourly = updates[2]["games_per_hour"].as_f64().unwrap();
    assert!(hourly > 0. && hourly < 1_000., "{hourly}");
    assert!(updates[2]["eta_seconds"].is_null());
    assert_eq!(updates[2]["games"], 22);
    assert_eq!(updates[2]["max_games"], 20);
    assert!(lab.writes().is_empty());
}

#[test]
fn datagen_type_guards_and_stop_preserve_results() {
    let lab = Lab::new();
    for id in ["1", "3", "5", "404"] {
        for command in ["status", "stop", "download"] {
            let args = ["datagen", command, id, "--headless"];
            let output = lab.cmd(&args).output().unwrap();
            assert!(!output.status.success() && output.stdout.is_empty());
            assert!(!output.stderr.is_empty());
        }
    }
    assert!(lab.error(&["datagen", "stop", "4"]).contains("terminal"));
    assert!(
        lab.error(&["--headless", "datagen", "stop", "7"])
            .contains("already finished")
    );
    assert!(lab.writes().is_empty());
    assert!(
        !lab.state
            .lock()
            .unwrap()
            .requests
            .iter()
            .any(|s| s.contains("pgns/"))
    );
    let stop = ["--headless", "datagen", "stop", "4"];
    lab.state.lock().unwrap().reject_stop = true;
    assert!(lab.error(&stop).contains("Stop rejected"));
    lab.state.lock().unwrap().reject_stop = false;
    assert!(lab.ok(&stop).0.contains("Stopped DataGen #4"));
    let out = lab.ok(&["datagen", "status", "4"]).0;
    assert!(out.contains("Stopped") && out.contains("12 / 20"));
    assert!(lab.error(&stop).contains("already finished"));
    assert_eq!(
        lab.writes(),
        ["POST /datagen/4/STOP/", "POST /datagen/4/STOP/"]
    );
}

#[test]
fn downloads_stream_binary_data_with_auth_and_never_clobber() {
    let lab = Lab::new();
    let download = ["datagen", "download", "7"];
    lab.state.lock().unwrap().archive = Some(ARCHIVE.to_vec());
    let target = lab.repo.join("7.pgn.tar");
    let (out, err) = lab.ok(&download);
    assert!(out.contains("7.pgn.tar") && err.is_empty());
    assert_eq!(fs::read(&target).unwrap(), ARCHIVE);
    assert!(!lab.repo.join("ignored.tar").exists());
    fs::write(&target, "keep").unwrap();
    assert!(lab.error(&download).contains("already exists"));
    assert_eq!(fs::read(&target).unwrap(), b"keep");
    {
        let mut state = lab.state.lock().unwrap();
        assert_eq!(
            state.requests,
            ["GET /api/workload/7/info/", "GET /api/pgns/7/"]
        );
        state.private = true;
        // Bigger than the response limit used for JSON and HTML.
        state.archive.as_mut().unwrap().resize(17 * 1024 * 1024, 0);
    }
    lab.ok(&[
        "datagen",
        "download",
        "7",
        "--output",
        "large.tar",
        "--headless",
    ]);
    let saved = fs::read(lab.repo.join("large.tar")).unwrap();
    assert_eq!(saved.len(), 17 * 1024 * 1024);
    assert_eq!(&saved[..ARCHIVE.len()], ARCHIVE);
    assert!(
        lab.state
            .lock()
            .unwrap()
            .requests
            .iter()
            .any(|r| r == "POST /api/pgns/7/")
    );
    assert!(lab.writes().is_empty());
}

#[test]
fn unavailable_or_truncated_archives_leave_no_files() {
    let lab = Lab::new();
    assert!(lab.error(&["datagen", "download", "4"]).contains("active"));
    assert_eq!(
        lab.state.lock().unwrap().requests,
        ["GET /api/workload/4/info/"]
    );
    let download = ["datagen", "download", "7"];
    assert!(lab.error(&download).contains("No PGN archive"));
    for error in [
        "Some machines are still on this Workload",
        "Still processing individual PGNs into the archive",
    ] {
        lab.state.lock().unwrap().archive_error = Some(error);
        assert!(lab.error(&download).contains("being prepared"));
    }
    lab.state.lock().unwrap().archive_error = Some("private diagnostic");
    let output = lab.cmd(&download).output().unwrap();
    assert!(!output.status.success() && output.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("private diagnostic"));
    let mut broken = ARCHIVE.to_vec();
    *broken.last_mut().unwrap() = 1;
    for bytes in [
        vec![],
        b"<html>login page</html>".repeat(32),
        ARCHIVE[..1024].to_vec(),
        broken,
    ] {
        lab.state.lock().unwrap().archive = Some(bytes);
        assert!(lab.error(&download).contains("archive"));
        assert_eq!(fs::read_dir(&lab.repo).unwrap().count(), 0);
    }
    assert!(lab.writes().is_empty());
}
