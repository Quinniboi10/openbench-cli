mod fields;
pub mod manager;

use crate::{
    Mode,
    api::{Api, Catalog, Engine, Fields, Networks},
    cli::{Kind, New, Settings},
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
    let mut names: Vec<_> = engine.presets.keys().cloned().collect();
    names.sort_by_key(|key| {
        let p = &engine.presets[key];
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
        let settings = fields::preset(Kind::Test, &engine.presets[&name])?;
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

fn preset_details(
    api: &mut Api,
    engine: &Engine,
    name: &str,
    kind: Kind,
    selected: &str,
) -> Result<Fields> {
    let mut settings = Fields::new();
    if let Some(default) = engine.presets.get("default") {
        settings = fields::preset(kind, default)?;
    }
    settings.extend(fields::preset(kind, &engine.presets[selected])?);
    if kind == Kind::DataGen && settings.keys().any(|key| key.ends_with("_network")) {
        fields::network_names(&mut settings, &api.networks(name)?);
    }
    Ok(settings)
}

pub fn presets(
    api: &mut Api,
    cfg: &Config,
    mode: Mode,
    kind: Kind,
    engine: Option<String>,
    preset: Option<String>,
) -> Result<()> {
    api.use_personal_presets()?;
    let catalog = api.catalog()?;
    let name = engine_name(mode, &catalog, &Repo::discover(&cfg.git), engine.as_deref())?;
    let engine = api.engine(&name, kind)?;
    let names = preset_names(&engine);
    if let Some(preset) = preset {
        let selected = select_name("preset", &names, &preset)?;
        let settings = preset_details(api, &engine, &name, kind, &selected)?;
        println!("{} / {}", plain(&name), plain(&selected));
        for (k, v) in settings {
            println!("  {k:<20} {}", plain(&v));
        }
    } else {
        let label = if kind == Kind::Test {
            "Test"
        } else {
            "DataGen"
        };
        println!("{} / {label} presets", plain(&name));
        if kind == Kind::DataGen && names.is_empty() {
            println!("  No server presets. Use openbench datagen new --games COUNT");
        }
        for p in names {
            let fixed = kind == Kind::Test
                && fields::validate_mode(&fields::preset(kind, &engine.presets[&p])?).is_err();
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

fn preference(
    key: &str,
    layers: &[(&str, Option<&str>)],
    warnings: &mut Vec<String>,
) -> Option<String> {
    let mut choice = None;
    for &(source, item) in layers {
        let Some(value) = item else { continue };
        if let Some((prev, lower)) = choice
            && lower != value
        {
            warnings.push(format!(
                "{key} '{value}' ({source}) overrides '{lower}' ({prev})"
            ));
        }
        choice = Some((source, value));
    }
    choice.map(|(_, v)| v.to_owned())
}

struct Inputs<'a> {
    kind: Kind,
    repo: &'a Repo,
    warnings: Vec<String>,
    engine_name: &'a str,
    engine: &'a Engine,
    nets: &'a Networks,
    catalog: &'a Catalog,
    base: Option<&'a str>,
    file: Fields,
    cli: Fields,
}

struct Draft {
    kind: Kind,
    values: Fields,
    dev: Revision,
    base: Revision,
    warnings: Vec<String>,
    server_bench: bool,
}

impl Inputs<'_> {
    fn resolve(&self, preset: &str, edits: &Fields) -> Result<Draft> {
        let mut values = fields::defaults(self.kind, self.engine, self.nets)?;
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
        let mut settings = Fields::new();
        if let Some(default) = self.engine.presets.get("default") {
            let defaults = fields::preset(self.kind, default)?;
            if self.kind == Kind::Test {
                values.extend(defaults);
            } else {
                settings.extend(defaults);
            }
        }
        settings.extend(fields::preset(self.kind, &self.engine.presets[preset])?);
        if self.kind == Kind::DataGen {
            fields::network_names(&mut settings, self.nets);
        }
        let mut preferences = Fields::new();
        if let Some(base) = self.base {
            preferences.insert("base_branch".into(), base.into());
        }
        let mut warnings = self.warnings.clone();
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
        if self.kind == Kind::DataGen {
            // Self-play follows the final dev settings, including edits made in review.
            for suffix in ["branch", "network", "options", "time_control"] {
                let key = format!("base_{suffix}");
                if !sources.contains_key(&key) {
                    values.insert(key, values[&format!("dev_{suffix}")].clone());
                }
            }
        } else {
            fields::validate_mode(&values)?;
        }
        let self_play = self.kind == Kind::DataGen && values["dev_branch"] == values["base_branch"];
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
        let base = if self_play {
            if !sources.contains_key("base_bench") {
                values.insert("base_bench".into(), values["dev_bench"].clone());
            }
            dev.clone()
        } else {
            revision("base")?
        };
        if !sources.contains_key("info") {
            values.insert("info".into(), dev.subject.clone().unwrap_or_default());
        }
        if self.repo.dirty {
            warnings.push("Uncommitted changes will not be tested".into());
        }
        if self.kind == Kind::Test && !sources.contains_key("base_branch") {
            warnings.extend(self.repo.warnings.iter().cloned());
        }
        Ok(Draft {
            kind: self.kind,
            values,
            dev,
            base,
            warnings,
            server_bench: self.repo.remote_only,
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
        if self.kind == Kind::DataGen {
            for (key, label) in [
                ("datagen_max_games", "Game target"),
                ("datagen_play_reverses", "Play reverses"),
                ("datagen_custom_genfens", "Genfens arguments"),
            ] {
                rows.push((key, label.into(), f[key].clone()));
            }
        }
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
            let Some(value) = f.get(key) else { continue };
            let value = if self.server_bench
                && value.is_empty()
                && (key.ends_with("_bench") || key == "info")
            {
                "Auto (server)".into()
            } else if value.is_empty() && key.ends_with("_network") {
                "(none)".into()
            } else {
                value.clone()
            };
            rows.push((key, label.into(), value));
        }
        rows
    }

    fn print(&self, server: &str, preset: &str) {
        let label = if self.kind == Kind::Test {
            "SPRT"
        } else {
            "DataGen"
        };
        println!("OpenBench  /  {server}  /  {label} dry run");
        for (_, label, value) in self.rows(preset) {
            println!("  {label:<20} {}", plain(&value));
        }
        println!(
            "No {} submitted. Server acceptance and worker availability are unverified.",
            self.kind.noun()
        );
    }

    fn payload(&self, inputs: &Inputs, mode: Mode, dry_run: bool) -> Result<Fields> {
        let mut form = fields::payload(
            self.kind,
            &self.values,
            inputs.catalog,
            inputs.nets,
            self.server_bench,
        )?;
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

fn edit_branch(screen: &mut Screen, label: &str, current: &str) -> Result<Option<String>> {
    let mut value = current.to_owned();
    let mut title = label.to_owned();
    while let Some(input) = screen.edit(&title, &value)? {
        if input.is_empty() || crate::git::valid_revision(&input) {
            return Ok(Some(input));
        }
        title = format!("{label} · Invalid Git branch or revision");
        value = input;
    }
    Ok(None)
}

fn review(
    screen: &mut Screen,
    inputs: &Inputs,
    server: &str,
    mode: Mode,
    preset: &mut String,
    edits: &mut Fields,
    dry_run: bool,
) -> Result<Option<Draft>> {
    let mut pos = 0;
    loop {
        let draft = inputs.resolve(preset, edits)?;
        let validation = draft.payload(inputs, mode, dry_run);
        let needs_games = draft
            .values
            .get("datagen_max_games")
            .is_some_and(String::is_empty);
        let missing_rev = if inputs.repo.remote_only && draft.values["dev_branch"].is_empty() {
            Some(("dev_branch", "Development"))
        } else if inputs.repo.remote_only && draft.values["base_branch"].is_empty() {
            Some(("base_branch", "Base"))
        } else {
            None
        };
        let mut rows = vec![(
            "action",
            if let Some((_, label)) = missing_rev {
                if label == "Development" {
                    "Set development"
                } else {
                    "Set base"
                }
            } else if needs_games {
                "Set game target"
            } else if validation.is_err() {
                "Fix errors to continue"
            } else if dry_run {
                "Finish preview"
            } else if inputs.kind == Kind::DataGen {
                "Submit DataGen"
            } else {
                "Submit SPRT test"
            }
            .into(),
            server.to_owned(),
        )];
        if let Err(e) = &validation
            && !needs_games
            && missing_rev.is_none()
        {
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
        } else if inputs.kind == Kind::DataGen {
            "New DataGen · select a field to edit"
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
            "action" if missing_rev.is_some() => {
                let (key, label) = missing_rev.unwrap();
                if let Some(value) = edit_branch(screen, label, "")? {
                    edits.insert(key.into(), value);
                }
                continue;
            }
            "action" if needs_games => {
                if let Some(games) = screen.edit("Game target", "")? {
                    edits.insert("datagen_max_games".into(), games);
                }
                continue;
            }
            "action" => {
                pos = 1;
                continue;
            }
            "" => continue,
            "preset" => {
                let choices = match inputs.kind {
                    Kind::Test => sprt_names(inputs.engine)?,
                    Kind::DataGen => preset_names(inputs.engine),
                };
                if let Some(p) = screen.choose("Preset", &choices, preset)? {
                    *preset = p;
                }
                continue;
            }
            "dev_branch" | "base_branch" => edit_branch(screen, label, &draft.values[*key])?,
            "dev_network" | "base_network" => {
                let mut names = vec!["(none)".to_owned()];
                names.extend(inputs.nets.networks.iter().map(|n| n.name.clone()));
                screen
                    .choose(label, &names, &draft.values[*key])?
                    .map(|s| if s == "(none)" { String::new() } else { s })
            }
            "book_name" => {
                let mut choices = inputs.catalog.books.keys().cloned().collect::<Vec<_>>();
                if inputs.kind == Kind::DataGen && !inputs.catalog.books.contains_key("NONE") {
                    choices.insert(0, "NONE".into());
                }
                screen.choose(label, &choices, &draft.values[*key])?
            }
            "datagen_play_reverses" => {
                screen.choose(label, &["NO".into(), "YES".into()], &draft.values[*key])?
            }
            "upload_pgns" if inputs.kind == Kind::DataGen => screen.choose(
                label,
                &["COMPACT".into(), "VERBOSE".into()],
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

pub fn run<T: clap::Args + Default + serde::Serialize + serde::de::DeserializeOwned>(
    api: &mut Api,
    cfg: &Config,
    server: &str,
    mode: Mode,
    kind: Kind,
    new: New<T>,
) -> Result<()> {
    let workflow = Workflow {
        api,
        cfg,
        server,
        mode,
        kind,
        screen: None,
    };
    execute(workflow, new).map(|_| ())
}

struct Workflow<'a> {
    api: &'a mut Api,
    cfg: &'a Config,
    server: &'a str,
    mode: Mode,
    kind: Kind,
    screen: Option<&'a mut Screen>,
}

pub struct Submission {
    pub engine: String,
    pub dev: String,
}

fn execute<T: clap::Args + Default + serde::Serialize + serde::de::DeserializeOwned>(
    workflow: Workflow<'_>,
    new: New<T>,
) -> Result<Option<Submission>> {
    let Workflow {
        api,
        cfg,
        server,
        mode,
        kind,
        mut screen,
    } = workflow;
    let profile = &cfg.servers[server];
    let mut warnings = vec![];
    if !new.dry_run {
        mode.authorize_write()?;
    }
    let file: Settings<T> = if let Some(path) = new.config {
        config::read(&path)?
    } else {
        Settings::default()
    };
    let cli = new.settings;
    let mut repo = Repo::discover(&cfg.git);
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
        &mut warnings,
    );
    if screen.is_none() {
        for w in warnings.drain(..) {
            warn(&w);
        }
    }
    let name = if let Some(s) = screen.as_deref_mut() {
        let Some(chosen) = manager::pick_engine(s, api, &catalog, &repo, profile)? else {
            return Ok(None);
        };
        s.progress(&format!("Loading {chosen}…"))?;
        chosen
    } else {
        engine_name(mode, &catalog, &repo, explicit.as_deref())?
    };
    let mut engine = api.engine(&name, kind)?;
    let rule = cfg.engines.get(&name);
    let (global, server_preset, engine_preset) = match kind {
        Kind::Test => (
            &cfg.default_preset,
            &profile.default_preset,
            rule.and_then(|r| r.default_preset.as_deref()),
        ),
        Kind::DataGen => (
            &cfg.default_datagen_preset,
            &profile.default_datagen_preset,
            rule.and_then(|r| r.default_datagen_preset.as_deref()),
        ),
    };
    let selection = preference(
        "preset",
        &[
            ("global config", global.as_deref()),
            ("server config", server_preset.as_deref()),
            ("engine config", engine_preset),
            ("experiment", file.preset.as_deref()),
            ("CLI", cli.preset.as_deref()),
        ],
        &mut warnings,
    );
    if screen.is_none() {
        for w in warnings.drain(..) {
            warn(&w);
        }
    }
    // Public presets don't need a login. User-owned ones require a Django
    // session, so only authenticate a preview if the public list is insufficient.
    if new.dry_run
        && selection.as_ref().map_or(mode.interactive, |p| {
            !engine.presets.keys().any(|n| n.eq_ignore_ascii_case(p))
        })
    {
        api.use_personal_presets()?;
        engine = api.engine(&name, kind)?;
    }
    fields::validate_source(&engine.source)?;
    if kind == Kind::DataGen {
        engine.presets.entry("default".into()).or_default();
    }
    let names = preset_names(&engine);
    let mut preset = match selection {
        Some(p) => select_name("preset", &names, &p)?,
        None if kind == Kind::DataGen => "default".into(),
        None if let Some(s) = screen.as_deref_mut() => {
            let Some(p) = s.choose("Select SPRT preset", &sprt_names(&engine)?, "")? else {
                return Ok(None);
            };
            p
        }
        None if mode.interactive => ui::pick(mode, "Select SPRT preset", &sprt_names(&engine)?)?,
        None => bail!("Missing preset. Use --preset NAME or set default_preset"),
    };
    if kind == Kind::Test {
        fields::validate_mode(&fields::preset(kind, &engine.presets[&preset])?)?;
    }
    let base = rule
        .filter(|_| kind == Kind::Test)
        .and_then(|r| r.base.as_deref());
    if screen.is_some() && !repo.matches(&name, &engine.source) {
        let preset_base = ["default", &preset].iter().any(|p| {
            engine
                .presets
                .get(*p)
                .is_some_and(|s| s.contains_key("base_branch"))
        });
        let branch = if kind == Kind::Test && !engine.private && base.is_none() && !preset_base {
            crate::api::github_default_branch(&engine.source)
        } else {
            None
        };
        repo = Repo::for_server(branch);
    }
    let inputs = Inputs {
        kind,
        warnings,
        repo: &repo,
        engine_name: &name,
        engine: &engine,
        nets: &api.networks(&name)?,
        catalog: &catalog,
        base,
        cli: fields::settings(&cli)?,
        file: fields::settings(&file)?,
    };
    let initial = inputs.resolve(&preset, &Fields::new())?;
    let mut edits = Fields::new();
    if kind == Kind::Test
        && !repo.remote_only
        && cfg.git.detect_base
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
                let title = "Possible stacked branches · choose base";
                let selected = if let Some(s) = screen.as_deref_mut() {
                    let Some(selected) = s.choose(title, &choices, base)? else {
                        return Ok(None);
                    };
                    selected
                } else {
                    ui::pick(mode, title, &choices)?
                };
                edits.insert("base_branch".into(), selected);
            } else {
                warn(&format!(
                    "Possible intermediate base(s): {}. Keeping '{base}'. Override with --base",
                    alternatives.join(", ")
                ));
            }
        }
    }
    let draft = if mode.interactive {
        let mut show = |s: &mut Screen| {
            review(
                s,
                &inputs,
                server,
                mode,
                &mut preset,
                &mut edits,
                new.dry_run,
            )
        };
        let reviewed = match screen.as_deref_mut() {
            Some(s) => show(s)?,
            None => show(&mut Screen::open(mode)?)?,
        };
        let Some(d) = reviewed else {
            if screen.is_none() {
                println!("Cancelled.");
            }
            return Ok(None);
        };
        d
    } else {
        initial
    };
    if screen.is_none() {
        for w in &draft.warnings {
            warn(w);
        }
        if new.dry_run {
            draft.print(server, &preset);
        }
    }
    let form = draft.payload(&inputs, mode, new.dry_run)?;
    if new.dry_run {
        return Ok(None);
    }
    if draft.dev.unpublished || draft.base.unpublished {
        let question = "Revision may be unpushed. Request its exact commit from OpenBench anyway?";
        if let Some(s) = screen.as_deref_mut() {
            if !s.confirm_yes("Check revision", &[question.into()])? {
                return Ok(None);
            }
        } else if !ui::confirm(question)? {
            println!("Cancelled.");
            return Ok(None);
        }
    }
    if let Some(s) = screen.as_deref_mut() {
        s.progress(&format!("Submitting to {server}…"))?;
    }
    api.require_login()?;
    api.create(kind, &form)?;
    if screen.is_none() {
        let label = if kind == Kind::Test {
            "SPRT test"
        } else {
            "DataGen"
        };
        println!(
            "Submitted {label} on {server} for {} ({} vs {}).",
            plain(&name),
            plain(&form["dev_branch"]),
            plain(&form["base_branch"])
        );
    }
    Ok(Some(Submission {
        engine: name,
        dev: draft.values["dev_branch"].clone(),
    }))
}
