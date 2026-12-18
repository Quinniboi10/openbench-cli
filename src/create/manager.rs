//! Dashboard-specific selection. The same resolution, review, validation and
//! submission pipeline handles direct commands and interactive sessions.
use super::*;
use crate::{
    cli::{DataGen, Sprt},
    git::github_owner,
};
use std::collections::BTreeMap;

fn ranked(
    names: &[String],
    sources: &BTreeMap<String, String>,
    repo: &Repo,
    user: &str,
) -> Vec<(String, String)> {
    let mut rows: Vec<_> = names
        .iter()
        .map(|name| {
            let source = sources.get(name).map_or("", String::as_str);
            let owner = github_owner(source).unwrap_or_default();
            let local = repo.matches(name, source);
            let own = owner.eq_ignore_ascii_case(user)
                || repo
                    .owner
                    .as_ref()
                    .is_some_and(|o| owner.eq_ignore_ascii_case(o));
            let rank = if local {
                0
            } else if own {
                1
            } else {
                2
            };
            let hint = if local {
                format!("{owner}   · Current checkout")
            } else {
                owner
            };
            (rank, name.clone(), hint)
        })
        .collect();
    rows.sort_by_cached_key(|(rank, name, _)| (*rank, name.to_lowercase()));
    rows.into_iter()
        .map(|(_, name, hint)| (name, hint))
        .collect()
}

pub(super) fn pick_engine(
    screen: &mut Screen,
    api: &mut Api,
    catalog: &Catalog,
    repo: &Repo,
    profile: &Profile,
) -> Result<Option<String>> {
    ensure!(
        !catalog.engines.is_empty(),
        "No engines registered on this server"
    );
    // Some forks don't expose buildinfo. Ownership is only a ranking hint.
    let sources = api.engine_sources().unwrap_or_default();
    let rows = ranked(&catalog.engines, &sources, repo, &profile.username);
    let selected = screen.menu("Select engine", &rows, 0, true)?;
    Ok(selected.map(|i| rows[i].0.clone()))
}

pub fn browse(
    screen: &mut Screen,
    api: &mut Api,
    cfg: &Config,
    profile: &Profile,
    kind: Kind,
) -> Result<()> {
    screen.progress("Loading engine directory…")?;
    api.use_personal_presets()?;
    let catalog = api.catalog()?;
    let Some(name) = pick_engine(screen, api, &catalog, &Repo::discover(&cfg.git), profile)? else {
        return Ok(());
    };
    let engine = api.engine(&name, kind)?;
    let names = preset_names(&engine);
    ensure!(!names.is_empty(), "No {} presets for {name}", kind.noun());
    let mut current = String::new();
    while let Some(preset) = screen.choose(
        &format!("{name} · {} presets", kind.noun()),
        &names,
        &current,
    )? {
        let settings = preset_details(api, &engine, &name, kind, &preset)?;
        let mut rows = settings.into_iter().collect::<Vec<_>>();
        if rows.is_empty() {
            rows.push(("Server defaults".into(), String::new()));
        }
        screen.menu(&format!("{name} / {preset}"), &rows, 0, false)?;
        current = preset;
    }
    Ok(())
}

pub fn start(
    screen: &mut Screen,
    api: &mut Api,
    cfg: &Config,
    server: &str,
    mode: Mode,
    kind: Kind,
    dry_run: bool,
) -> Result<Option<Submission>> {
    screen.progress(&format!("Loading engines on {server}…"))?;
    let workflow = Workflow {
        api,
        cfg,
        server,
        mode,
        kind,
        screen: Some(screen),
    };
    match kind {
        Kind::Test => execute(
            workflow,
            New::<Sprt> {
                dry_run,
                config: None,
                settings: Settings::default(),
            },
        ),
        Kind::DataGen => execute(
            workflow,
            New::<DataGen> {
                dry_run,
                config: None,
                settings: Settings::default(),
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owners_can_rank_a_checkout_but_never_choose_an_engine_for_the_user() {
        let names = ["Zeta", "Prelude", "Albatross", "Chaos"].map(String::from);
        let sources = [("Prelude", "fork"), ("Chaos", "Dev"), ("Zeta", "player")]
            .map(|(engine, owner)| {
                (
                    engine.into(),
                    format!("https://github.com/{owner}/{engine}"),
                )
            })
            .into_iter()
            .collect();
        let order = |repo: &Repo| {
            ranked(&names, &sources, repo, "Player")
                .into_iter()
                .map(|p| p.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            order(&Repo::default()),
            ["Zeta", "Albatross", "Chaos", "Prelude"]
        );
        let repo = Repo::test_checkout("Prelude", "dev");
        assert_eq!(order(&repo), ["Prelude", "Chaos", "Zeta", "Albatross"]);
        assert!(!repo.matches("Chaos", &sources["Chaos"]));
    }
}
