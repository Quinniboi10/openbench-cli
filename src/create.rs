mod fields;

use crate::{
    Mode,
    api::{Api, Catalog, Engine, Fields, Networks},
    cli::{New, Settings},
    config::{self, Config, Profile},
    git::{Repo, Revision},
    plain,
    ui::{self, Screen},
};
use anyhow::{Context, Result, bail, ensure};

fn warn(s: &str) {
    eprintln!("warning: {}", plain(s));
}

fn select_name(label: &str, choices: &[String], input: &str) -> Result<String> {
    if choices.iter().any(|n| n == input) {
        return Ok(input.to_string());
    }
    let mut names = choices.iter().filter(|s| s.eq_ignore_ascii_case(input));
    let found = names.next().with_context(|| {
        format!(
            "Unknown {label} '{input}'. Available: {}",
            choices.join(", ")
        )
    })?;
    ensure!(
        names.next().is_none(),
        "Ambiguous {label} '{input}'. Provide its exact name"
    );
    Ok(found.to_owned())
}

fn engine_name(
    mode: Mode,
    catalog: &Catalog,
    repo: &Repo,
    explicit: Option<&str>,
) -> Result<String> {
    if let Some(input) = explicit {
        return select_name("engine", &catalog.engines, input);
    }
    if let Some(name) = repo.engine(&catalog.engines) {
        return Ok(name);
    }
    warn("Could not identify a unique registered engine from Git");
    ensure!(mode.interactive, "Specify an engine with --engine NAME");
    ui::pick(mode, "Select engine", &catalog.engines)
}

fn preset_names(engine: &Engine) -> Vec<String> {
    let mut names: Vec<_> = engine.test_presets.keys().cloned().collect();
    names.sort_by_key(|key| {
        let p = &engine.test_presets[key];
        (
            p.contains_key("owner"),
            p.get("index").and_then(|v| v.as_u64()).unwrap_or(u64::MAX),
        )
    });
    names
}

fn sprt_names(engine: &Engine) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for name in preset_names(engine) {
        let settings = fields::preset(&engine.test_presets[&name])?;
        if fields::validate_mode(&settings).is_ok() {
            names.push(name);
        }
    }
    ensure!(
        !names.is_empty(),
        "No SPRT presets available for this engine"
    );
    Ok(names)
}

pub fn presets(
    api: &mut Api,
    cfg: &Config,
    mode: Mode,
    engine: Option<String>,
    preset: Option<String>,
) -> Result<()> {
    api.use_personal_presets()?;
    let catalog = api.catalog()?;
    let name = engine_name(mode, &catalog, &Repo::discover(&cfg.git), engine.as_deref())?;
    let engine = api.engine(&name)?;
    let names = preset_names(&engine);
    if let Some(preset) = preset {
        let selected = select_name("preset", &names, &preset)?;
        let mut settings = Fields::new();
        if let Some(default) = engine.test_presets.get("default") {
            settings = fields::preset(default)?;
        }
        settings.extend(fields::preset(&engine.test_presets[&selected])?);
        println!("{} / {}", plain(&name), plain(&selected));
        for (k, v) in settings {
            println!("  {k:<20} {}", plain(&v));
        }
    } else {
        println!("{} / Test presets", plain(&name));
        for p in names {
            let fixed = fields::validate_mode(&fields::preset(&engine.test_presets[&p])?).is_err();
            println!(
                "  {}{}",
                plain(&p),
                if fixed {
                    " (fixed games, view only)"
                } else {
                    ""
                }
            );
        }
    }
    Ok(())
}

fn preference(key: &str, layers: &[(&str, Option<&str>)]) -> Option<String> {
    let mut choice = None;
    for &(source, item) in layers {
        let Some(value) = item else { continue };
        if let Some((prev, lower)) = choice
            && lower != value
        {
            warn(&format!(
                "{key} '{value}' ({source}) overrides '{lower}' ({prev})"
            ));
        }
        choice = Some((source, value));
    }
    choice.map(|(_, v)| v.to_owned())
}

struct Inputs<'a> {
    repo: &'a Repo,
    engine_name: &'a str,
    engine: &'a Engine,
    nets: &'a Networks,
    catalog: &'a Catalog,
    base: Option<&'a str>,
    file: Fields,
    cli: Fields,
}

struct Draft {
    values: Fields,
    dev: Revision,
    base: Revision,
    warnings: Vec<String>,
}

impl Inputs<'_> {
    fn resolve(&self, preset: &str, edits: &Fields) -> Result<Draft> {
        let mut values = fields::defaults(self.engine, self.nets)?;
        values.insert(
            "dev_branch".into(),
            self.repo.current.clone().unwrap_or_default(),
        );
        values.insert(
            "base_branch".into(),
            self.repo.default_branch.clone().unwrap_or_default(),
        );
        for side in ["dev", "base"] {
            values.insert(format!("{side}_engine"), self.engine_name.to_owned());
            values.insert(format!("{side}_repo"), self.engine.source.clone());
        }
        if let Some(default) = self.engine.test_presets.get("default") {
            values.extend(fields::preset(default)?);
        }
        let mut preferences = Fields::new();
        if let Some(base) = self.base {
            preferences.insert("base_branch".into(), base.into());
        }
        let settings = fields::preset(&self.engine.test_presets[preset])?;
        let mut warnings = vec![];
        let mut sources = std::collections::BTreeMap::new();
        for (source, layer) in [
            ("preset", &settings),
            ("engine config", &preferences),
            ("experiment", &self.file),
            ("CLI", &self.cli),
            ("review", edits),
        ] {
            for (key, v) in layer {
                let prev = &values[key];
                if let Some(previous) = sources.insert(key.clone(), source)
                    && !fields::same(key, prev, v)
                {
                    warnings.push(format!(
                        "{key} '{v}' ({source}) overrides '{prev}' ({previous})"
                    ));
                }
                values.insert(key.clone(), v.clone());
            }
        }
        fields::validate_mode(&values)?;
        let mut revision = |side: &str| -> Result<Revision> {
            let branch = &values[&format!("{side}_branch")];
            if branch.is_empty() {
                return Ok(Revision::default());
            }
            let rev = self.repo.revision(branch, side == "dev")?;
            if let Some(w) = &rev.warning {
                warnings.push(w.clone());
            }
            let key = format!("{side}_bench");
            if let Some(count) = rev.bench {
                if !sources.contains_key(&key) {
                    values.insert(key, count.to_string());
                } else if values[&key] != count.to_string() {
                    warnings.push(format!(
                        "{key} '{}' overrides commit bench '{count}'",
                        values[&key]
                    ));
                }
            }
            Ok(rev)
        };
        let dev = revision("dev")?;
        let base = revision("base")?;
        if !sources.contains_key("info") {
            values.insert("info".into(), dev.subject.clone().unwrap_or_default());
        }
        if self.repo.dirty {
            warnings.push("Uncommitted changes will not be tested".into());
        }
        if !self.repo.warnings.is_empty() && !sources.contains_key("base_branch") {
            warnings.extend(self.repo.warnings.iter().cloned());
        }
        Ok(Draft {
            values,
            dev,
            base,
            warnings,
        })
    }
}

impl Draft {
    fn rows(&self, preset: &str) -> Vec<(&'static str, String, String)> {
        let f = &self.values;
        let mut rows = vec![
            ("", "Engine".into(), f["dev_engine"].clone()),
            ("", "Repository".into(), f["dev_repo"].clone()),
            ("preset", "Preset".into(), preset.to_owned()),
        ];
        for (key, label, revision) in [
            ("dev_branch", "Development", &self.dev),
            ("base_branch", "Base", &self.base),
        ] {
            let hash = revision.commit.as_deref().unwrap_or("unverified");
            let marker = if revision.send_hash { " (by SHA)" } else { "" };
            rows.push((key, label.into(), format!("{}{marker}  {hash}", f[key])));
        }
        for (key, label) in [
            ("info", "Description"),
            ("dev_network", "Dev network"),
            ("base_network", "Base network"),
            ("dev_bench", "Dev bench"),
            ("base_bench", "Base bench"),
            ("dev_time_control", "Dev time"),
            ("base_time_control", "Base time"),
            ("dev_options", "Dev options"),
            ("base_options", "Base options"),
            ("test_bounds", "SPRT bounds"),
            ("test_confidence", "Confidence"),
            ("book_name", "Book"),
            ("priority", "Priority"),
            ("throughput", "Throughput"),
            ("workload_size", "Workload size"),
            ("scale_method", "Scale method"),
            ("scale_nps", "Scale NPS"),
            ("upload_pgns", "Upload PGNs"),
            ("isa_regex", "ISA"),
            ("uarch_regex", "Microarchitecture"),
            ("syzygy_wdl", "Syzygy WDL"),
            ("syzygy_adj", "Syzygy adj."),
            ("win_adj", "Win adjudication"),
            ("draw_adj", "Draw adjudication"),
        ] {
            let value = if f[key].is_empty() && key.ends_with("_network") {
                "(none)".into()
            } else {
                f[key].clone()
            };
            rows.push((key, label.into(), value));
        }
        rows
    }

    fn print(&self, server: &str, preset: &str) {
        println!("OpenBench  /  {server}  /  SPRT dry run");
        for (_, label, value) in self.rows(preset) {
            println!("  {label:<20} {}", plain(&value));
        }
        println!("No test submitted. Server acceptance and worker availability are unverified.");
    }

    fn payload(&self, inputs: &Inputs, mode: Mode, dry_run: bool) -> Result<Fields> {
        let mut form = fields::payload(&self.values, inputs.catalog, inputs.nets)?;
        for (side, rev) in [("dev", &self.dev), ("base", &self.base)] {
            if rev.unpublished {
                ensure!(
                    mode.interactive || dry_run,
                    "Cannot confirm the {side} revision on the remote. Push or fetch the branch and retry"
                );
            }
            if rev.send_hash {
                // A branch lookup could silently test an older revision against
                // the wrong bench. Request this exact commit or let the server reject it.
                form.insert(
                    format!("{side}_branch"),
                    rev.commit.clone().context("Missing commit")?,
                );
            }
        }
        Ok(form)
    }
}

fn review(
    inputs: &Inputs,
    server: &str,
    mode: Mode,
    preset: &mut String,
    edits: &mut Fields,
    dry_run: bool,
) -> Result<Option<Draft>> {
    let mut screen = Screen::open(mode)?;
    let mut pos = 0;
    loop {
        let draft = inputs.resolve(preset, edits)?;
        let validation = draft.payload(inputs, mode, dry_run);
        let mut rows = vec![(
            "action",
            if validation.is_err() {
                "Fix errors to continue"
            } else if dry_run {
                "Finish preview"
            } else {
                "Submit SPRT test"
            }
            .into(),
            server.to_owned(),
        )];
        if let Err(e) = &validation {
            rows.push(("", format!("! {e}"), String::new()));
        }
        for w in &draft.warnings {
            rows.push(("", format!("! {w}"), String::new()));
        }
        rows.extend(draft.rows(preset));
        let labels = rows
            .iter()
            .map(|(_, k, v)| (k.clone(), v.clone()))
            .collect::<Vec<_>>();
        let title = if dry_run {
            "Dry run · no submission"
        } else {
            "New test · select a field to edit"
        };
        let Some(i) = screen.menu(title, &labels, pos, false)? else {
            return Ok(None);
        };
        pos = i;
        let (key, label, _) = &rows[i];
        let value = match *key {
            "action" if validation.is_ok() => return Ok(Some(draft)),
            "action" => {
                pos = 1;
                continue;
            }
            "" => continue,
            "preset" => {
                let choices = sprt_names(inputs.engine)?;
                if let Some(p) = screen.choose("Preset", &choices, preset)? {
                    *preset = p;
                }
                continue;
            }
            "dev_network" | "base_network" => {
                let mut names = vec!["(none)".to_owned()];
                names.extend(inputs.nets.networks.iter().map(|n| n.name.clone()));
                screen
                    .choose(label, &names, &draft.values[*key])?
                    .map(|s| if s == "(none)" { String::new() } else { s })
            }
            "book_name" => screen.choose(
                label,
                &inputs.catalog.books.keys().cloned().collect::<Vec<_>>(),
                &draft.values[*key],
            )?,
            _ => screen.edit(label, &draft.values[*key])?,
        };
        if let Some(value) = value
            && value != draft.values[*key]
        {
            edits.insert(key.to_string(), value);
        }
    }
}

pub fn run(
    api: &mut Api,
    cfg: &Config,
    server: &str,
    profile: &Profile,
    mode: Mode,
    new: New,
) -> Result<()> {
    if !new.dry_run {
        mode.authorize_write()?;
    }
    let file: Settings = if let Some(path) = new.config {
        config::read(&path)?
    } else {
        Settings::default()
    };
    let cli = new.settings;
    let repo = Repo::discover(&cfg.git);
    if !new.dry_run {
        api.use_personal_presets()?;
    }
    let catalog = api.catalog()?;
    let explicit = preference(
        "engine",
        &[
            ("experiment", file.engine.as_deref()),
            ("CLI", cli.engine.as_deref()),
        ],
    );
    let name = engine_name(mode, &catalog, &repo, explicit.as_deref())?;
    let mut engine = api.engine(&name)?;
    let rule = cfg.engines.get(&name);
    let selection = preference(
        "preset",
        &[
            ("global config", cfg.default_preset.as_deref()),
            ("server config", profile.default_preset.as_deref()),
            (
                "engine config",
                rule.and_then(|r| r.default_preset.as_deref()),
            ),
            ("experiment", file.preset.as_deref()),
            ("CLI", cli.preset.as_deref()),
        ],
    );
    // Public presets don't need a login. User-owned ones require a Django
    // session, so only authenticate a preview if the public list is insufficient.
    if new.dry_run
        && selection.as_ref().map_or(mode.interactive, |p| {
            !engine
                .test_presets
                .keys()
                .any(|n| n.eq_ignore_ascii_case(p))
        })
    {
        api.use_personal_presets()?;
        engine = api.engine(&name)?;
    }
    fields::validate_source(&engine.source)?;
    let names = preset_names(&engine);
    let mut preset = match selection {
        Some(p) => select_name("preset", &names, &p)?,
        None if mode.interactive => ui::pick(mode, "Select SPRT preset", &sprt_names(&engine)?)?,
        None => bail!("Missing preset. Use --preset NAME or set default_preset"),
    };
    fields::validate_mode(&fields::preset(&engine.test_presets[&preset])?)?;
    let inputs = Inputs {
        repo: &repo,
        engine_name: &name,
        engine: &engine,
        nets: &api.networks(&name)?,
        catalog: &catalog,
        base: rule.and_then(|r| r.base.as_deref()),
        cli: fields::settings(&cli)?,
        file: fields::settings(&file)?,
    };
    let initial = inputs.resolve(&preset, &Fields::new())?;
    let mut edits = Fields::new();
    if cfg.git.detect_base
        && inputs.base.is_none()
        && !inputs.file.contains_key("base_branch")
        && !inputs.cli.contains_key("base_branch")
    {
        let base = &initial.values["base_branch"];
        let alternatives = repo.intermediates(&initial.values["dev_branch"], base);
        if !alternatives.is_empty() {
            if mode.interactive {
                let mut choices = vec![base.clone()];
                choices.extend(alternatives);
                edits.insert(
                    "base_branch".into(),
                    ui::pick(mode, "Possible stacked branches · choose base", &choices)?,
                );
            } else {
                warn(&format!(
                    "Possible intermediate base(s): {}. Keeping '{base}'. Override with --base",
                    alternatives.join(", ")
                ));
            }
        }
    }
    let draft = if mode.interactive {
        let Some(d) = review(&inputs, server, mode, &mut preset, &mut edits, new.dry_run)? else {
            println!("Cancelled.");
            return Ok(());
        };
        d
    } else {
        initial
    };
    for w in &draft.warnings {
        warn(w);
    }
    if new.dry_run {
        draft.print(server, &preset);
    }
    let form = draft.payload(&inputs, mode, new.dry_run)?;
    if new.dry_run {
        return Ok(());
    }
    if (draft.dev.unpublished || draft.base.unpublished)
        && !ui::confirm(
            "Revision may be unpushed. Request its exact commit from OpenBench anyway?",
        )?
    {
        println!("Cancelled.");
        return Ok(());
    }
    api.require_login()?;
    api.create(&form)?;
    println!(
        "Submitted SPRT test on {server} for {} ({} vs {}).",
        plain(&name),
        plain(&form["dev_branch"]),
        plain(&form["base_branch"])
    );
    Ok(())
}
