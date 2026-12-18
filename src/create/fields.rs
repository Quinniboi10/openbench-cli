use crate::{
    api::{Catalog, Engine, Fields, Networks},
    cli::Kind,
};
use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use serde_json::Value;
use std::{collections::BTreeMap, sync::LazyLock};

// These are the initial controls on upstream's create_workload form. Presets
// may supply just a few fields and inherit the remaining defaults.
const DEFAULTS: &[(&str, &str)] = &[
    ("dev_branch", ""),
    ("base_branch", ""),
    ("dev_bench", ""),
    ("base_bench", ""),
    ("dev_options", "Threads=1 Hash=16"),
    ("base_options", "Threads=1 Hash=16"),
    ("dev_network", ""),
    ("base_network", ""),
    ("info", ""),
    ("priority", "0"),
    ("workload_size", "16"),
    ("throughput", "1000"),
    ("scale_method", "DEV"),
    ("scale_nps", ""),
    ("syzygy_wdl", "DISABLED"),
    ("syzygy_adj", "OPTIONAL"),
    ("win_adj", "movecount=5 score=300"),
    ("draw_adj", "movenumber=32 movecount=6 score=8"),
    ("isa_regex", "."),
    ("uarch_regex", "."),
];

fn specific(kind: Kind) -> &'static [(&'static str, &'static str)] {
    match kind {
        Kind::Test => &[
            ("dev_time_control", "10.0+0.1"),
            ("base_time_control", "10.0+0.1"),
            ("book_name", ""),
            ("test_bounds", "[0.00, 2.00]"),
            ("test_confidence", "[0.05, 0.05]"),
            ("test_mode", "SPRT"),
            ("test_max_games", "N/A"),
            ("upload_pgns", "FALSE"),
        ],
        Kind::DataGen => &[
            ("dev_time_control", "N=5000"),
            ("base_time_control", "N=5000"),
            ("book_name", "NONE"),
            ("datagen_max_games", ""),
            ("datagen_custom_genfens", ""),
            ("datagen_play_reverses", "NO"),
            ("upload_pgns", "COMPACT"),
        ],
    }
}

pub fn defaults(kind: Kind, engine: &Engine, nets: &Networks) -> Result<Fields> {
    let mut fields: Fields = DEFAULTS
        .iter()
        .chain(specific(kind))
        .map(|&(k, v)| (k.into(), v.into()))
        .collect();
    fields.insert("scale_nps".into(), engine.nps.to_string());
    let mut marked = nets.networks.iter().filter(|n| n.default);
    let first = marked.next();
    ensure!(
        marked.next().is_none(),
        "Server has multiple default networks"
    );
    if let (Some(explicit), Some(marked)) = (&nets.default, first) {
        ensure!(
            explicit.name == marked.name && explicit.sha256 == marked.sha256,
            "Conflicting default networks on the server"
        );
    }
    if let Some(net) = nets.default.as_ref().or(first) {
        ensure!(
            !net.name.is_empty() && network_id(nets, &net.name)? == net.sha256,
            "Inconsistent default network on the server"
        );
        for side in ["dev", "base"] {
            fields.insert(format!("{side}_network"), net.name.clone());
        }
    }
    Ok(fields)
}

pub fn network_id(nets: &Networks, name: &str) -> Result<String> {
    if name.is_empty() {
        return Ok(String::new());
    }
    let mut matches = nets.networks.iter().filter(|n| n.name == name);
    let net = matches
        .next()
        .with_context(|| format!("Unknown network '{name}'. Specify an exact network name"))?;
    ensure!(matches.next().is_none(), "Ambiguous network name '{name}'");
    ensure!(
        !net.sha256.is_empty(),
        "Missing network identifier for '{name}'"
    );
    Ok(net.sha256.clone())
}

// MattBench presets may store the server's option value (a network ID).
// Only server presets get this translation. User inputs remain exact names.
pub fn network_names(settings: &mut Fields, nets: &Networks) {
    for key in ["dev_network", "base_network"] {
        if let Some(value) = settings.get_mut(key)
            && !value.is_empty()
            && let Some(net) = nets.networks.iter().find(|n| n.sha256 == *value)
        {
            *value = net.name.clone();
        }
    }
}

fn value(key: &str, v: &Value) -> Result<String> {
    match v {
        Value::Bool(b) if key == "datagen_play_reverses" => {
            Ok(if *b { "YES" } else { "NO" }.into())
        }
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Array(a)
            if matches!(key, "test_bounds" | "test_confidence")
                && a.len() == 2
                && a.iter().all(Value::is_number) =>
        {
            Ok(format!("[{}, {}]", a[0], a[1]))
        }
        _ => bail!("Invalid value for {key}"),
    }
}

pub fn preset(kind: Kind, data: &BTreeMap<String, Value>) -> Result<Fields> {
    let mut fields = Fields::new();
    for (key, v) in data {
        match key.as_str() {
            // Older servers use the both_* shorthand.
            "both_options" | "both_time_control" | "both_branch" | "both_network" => {
                if kind == Kind::Test && matches!(key.as_str(), "both_branch" | "both_network") {
                    continue;
                }
                for side in ["dev", "base"] {
                    fields
                        .entry(key.replacen("both", side, 1))
                        .or_insert(value(key, v)?);
                }
            }
            "dev_bench" | "base_bench" | "info" => (),
            "dev_branch" if kind == Kind::Test => (),
            _ if DEFAULTS.iter().chain(specific(kind)).any(|(k, _)| k == key) => {
                fields.insert(key.clone(), value(key, v)?);
            }
            _ => (), // Never forward arbitrary server keys into a POST.
        }
    }
    Ok(fields)
}

pub fn settings(options: &impl serde::Serialize) -> Result<Fields> {
    let mut fields = Fields::new();
    for (key, v) in serde_json::to_value(options)?.as_object().unwrap() {
        if v.is_null() {
            continue;
        }
        let key = match key.as_str() {
            "preset" | "engine" => continue,
            "dev" => "dev_branch",
            "base" => "base_branch",
            "dev_net" => "dev_network",
            "base_net" => "base_network",
            "dev_tc" => "dev_time_control",
            "base_tc" => "base_time_control",
            "description" => "info",
            "book" => "book_name",
            "sprt" => "test_bounds",
            "confidence" => "test_confidence",
            "games" => "datagen_max_games",
            "genfens" => "datagen_custom_genfens",
            "play_reverses" => "datagen_play_reverses",
            "tc" | "options" => {
                let suffix = if key == "tc" {
                    "time_control"
                } else {
                    "options"
                };
                for side in ["dev", "base"] {
                    fields
                        .entry(format!("{side}_{suffix}"))
                        .or_insert(value(key, v)?);
                }
                continue;
            }
            other => other,
        };
        fields.insert(key.to_owned(), value(key, v)?);
    }
    Ok(fields)
}

fn pair(raw: &str) -> Result<[f64; 2]> {
    let numbers: [f64; 2] =
        serde_json::from_str(raw).context("Expected a numeric pair such as [0.0, 2.0]")?;
    ensure!(
        numbers.iter().all(|n| n.is_finite()),
        "Expected finite values"
    );
    Ok(numbers)
}

pub fn same(key: &str, a: &str, b: &str) -> bool {
    if matches!(key, "test_bounds" | "test_confidence")
        && let (Ok(left), Ok(right)) = (pair(a), pair(b))
    {
        return left == right;
    }
    a == b
}

fn time_control(s: &str) -> bool {
    static CLOCK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([1-9][0-9]*/)?([0-9]*\.)?[0-9]+(\+([0-9]+\.)?[0-9]+)?$").unwrap()
    });
    static FIXED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(N|D|MT)=[1-9][0-9]*$").unwrap());
    FIXED.is_match(s)
        || (CLOCK.is_match(s)
            && s.rsplit('/')
                .next()
                .unwrap()
                .split('+')
                .any(|v| v.parse::<f64>().is_ok_and(|n| n > 0.0 && n.is_finite())))
}

fn options(s: &str) -> bool {
    // OpenBench extracts these two option names case-sensitively.
    ["Threads=", "Hash="].into_iter().all(|key| {
        s.split(' ')
            .find_map(|part| part.strip_prefix(key))
            .is_some_and(|value| {
                let value = ['\'', '"']
                    .into_iter()
                    .find_map(|q| value.strip_prefix(q)?.strip_suffix(q))
                    .unwrap_or(value);
                value.parse::<u32>().is_ok_and(|n| n > 0)
            })
    })
}

pub fn validate_mode(f: &Fields) -> Result<()> {
    ensure!(
        f.get("test_mode").is_none_or(|s| s == "SPRT")
            && f.get("test_max_games")
                .is_none_or(|s| matches!(s.as_str(), "" | "N/A" | "0")),
        "Only SPRT tests can be created. Select an SPRT preset"
    );
    Ok(())
}

pub fn validate_source(source: &str) -> Result<()> {
    static REPO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^https://github\.com/[a-zA-Z0-9-]+/[a-zA-Z0-9_.-]+/?$").unwrap()
    });
    ensure!(
        REPO.is_match(source),
        "Expected a GitHub repository URL in the server engine configuration"
    );
    Ok(())
}

/// Return the exact form only after validation. Keep network identifiers
/// out of the editable draft, diagnostics and preview.
pub fn payload(
    kind: Kind,
    fields: &Fields,
    catalog: &Catalog,
    nets: &Networks,
    server_bench: bool,
) -> Result<Fields> {
    let mut f = fields.clone();
    match kind {
        Kind::Test => validate_sprt(&mut f)?,
        Kind::DataGen => validate_datagen(&f)?,
    }
    for side in ["dev", "base"] {
        let branch = &f[&format!("{side}_branch")];
        ensure!(!branch.trim().is_empty(), "Missing --{side} branch");
        ensure!(
            branch.chars().count() <= 128,
            "{side} branch exceeds 128 characters"
        );
        let bench = &f[&format!("{side}_bench")];
        ensure!(
            (server_bench && bench.is_empty())
                || bench
                    .parse::<u64>()
                    .is_ok_and(|n| n > 0 && n <= i64::MAX as u64),
            "Missing or invalid {side} bench. Supply --{side}-bench COUNT for this revision"
        );
        ensure!(
            f[&format!("{side}_options")].chars().count() <= 256
                && options(&f[&format!("{side}_options")]),
            "{side} options require positive Threads and Hash and at most 256 characters"
        );
        ensure!(
            f[&format!("{side}_time_control")].len() <= 32
                && time_control(&f[&format!("{side}_time_control")]),
            "Invalid {side} time control"
        );
        let key = format!("{side}_network");
        f.insert(key.clone(), network_id(nets, &f[&key])?);
    }
    ensure!(
        (kind == Kind::DataGen && f["book_name"] == "NONE")
            || catalog.books.contains_key(&f["book_name"]),
        "Missing or unknown opening book. Use --book NAME"
    );
    ensure!(
        f["info"].chars().count() <= 1024,
        "Test description exceeds 1024 characters"
    );
    for key in ["throughput", "workload_size", "scale_nps"] {
        ensure!(
            f[key].parse::<i32>().is_ok_and(|n| n > 0),
            "{key} must be a positive integer"
        );
    }
    ensure!(f["priority"].parse::<i32>().is_ok(), "Invalid priority");
    ensure!(
        matches!(&*f["scale_method"], "DEV" | "BASE" | "BOTH"),
        "Invalid scale_method"
    );
    ensure!(
        matches!(&*f["upload_pgns"], "FALSE" | "COMPACT" | "VERBOSE"),
        "Invalid upload_pgns"
    );
    for key in ["syzygy_wdl", "syzygy_adj"] {
        ensure!(
            matches!(
                &*f[key],
                "OPTIONAL" | "DISABLED" | "3-MAN" | "4-MAN" | "5-MAN" | "6-MAN" | "7-MAN"
            ),
            "Invalid {key}"
        );
    }
    for key in ["isa_regex", "uarch_regex"] {
        ensure!(
            f[key].chars().count() <= 128,
            "{key} exceeds 128 characters"
        );
    }
    static WIN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(None|movecount=[0-9]+ score=[0-9]+)$").unwrap());
    static DRAW: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(None|movenumber=[0-9]+ movecount=[0-9]+ score=[0-9]+)$").unwrap()
    });
    ensure!(WIN.is_match(&f["win_adj"]), "Invalid win adjudication");
    ensure!(DRAW.is_match(&f["draw_adj"]), "Invalid draw adjudication");
    Ok(f)
}

fn validate_sprt(f: &mut Fields) -> Result<()> {
    validate_mode(f)?;
    for key in ["test_bounds", "test_confidence"] {
        let [a, b] = pair(&f[key]).with_context(|| format!("Invalid {key}"))?;
        if key == "test_bounds" {
            ensure!(a < b, "Lower SPRT bound must be below upper bound");
        } else {
            ensure!(
                a > 0.0 && a < 1.0 && b > 0.0 && b < 1.0,
                "Confidence probabilities must be between 0 and 1"
            );
        }
        // Upstream requires exactly one space after the comma.
        f.insert(key.into(), format!("[{a}, {b}]"));
    }
    Ok(())
}

fn validate_datagen(f: &Fields) -> Result<()> {
    ensure!(
        f["datagen_max_games"].parse::<i64>().is_ok_and(|n| n > 0),
        "Set a positive game target with --games COUNT"
    );
    let args = &f["datagen_custom_genfens"];
    ensure!(
        args.chars().count() <= 256 && !args.contains('"') && !args.chars().any(char::is_control),
        "Genfens arguments must be at most 256 characters without double quotes or control characters"
    );
    ensure!(
        matches!(&*f["datagen_play_reverses"], "YES" | "NO"),
        "Play reverses must be YES or NO"
    );
    ensure!(
        matches!(&*f["upload_pgns"], "COMPACT" | "VERBOSE"),
        "DataGen requires --upload-pgns COMPACT or VERBOSE"
    );
    Ok(())
}
