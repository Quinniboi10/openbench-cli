use crate::{
    Mode,
    api::{self, Api},
    cli::ServerCommand,
    config::{self, Config, Profile},
    ui::Screen,
};
use anyhow::{Context, Result, ensure};

fn forget_if_unused(cfg: &Config, profile: &Profile) {
    if !cfg
        .servers
        .values()
        .any(|p| p.username == profile.username && p.url == profile.url)
    {
        profile.forget();
    }
}

fn save(
    cfg: &mut Config,
    name: String,
    url: String,
    username: Option<String>,
    mode: Mode,
) -> Result<()> {
    config::valid_name(&name)?;
    if let Some(value) = &username {
        config::valid_name(value)?;
    }
    ensure!(
        username.is_some() || mode.interactive,
        "Provide --username in headless mode"
    );

    let requires_login = api::probe(&url).context("Server check failed")?;
    if mode.interactive {
        let access = if requires_login {
            "login required"
        } else {
            "public configuration"
        };
        eprintln!("Reached '{url}' ({access}).");
    }
    let username = match username {
        Some(username) => username,
        None => {
            let input = config::prompt("OpenBench username")?;
            config::valid_name(&input)?;
            input
        }
    };
    let profile = profile(cfg, &name, url, username, requires_login);
    let password = profile.enter_password(mode.interactive)?;
    verify_and_store(cfg, &name, profile, password, true)?;
    println!("Verified login and saved server '{name}'.");
    Ok(())
}

fn profile(
    cfg: &Config,
    name: &str,
    url: String,
    username: String,
    requires_login: bool,
) -> Profile {
    Profile {
        url,
        username,
        requires_login,
        default_preset: cfg.servers.get(name).and_then(|p| p.default_preset.clone()),
        default_datagen_preset: cfg
            .servers
            .get(name)
            .and_then(|p| p.default_datagen_preset.clone()),
    }
}

fn verify_and_store(
    cfg: &mut Config,
    name: &str,
    profile: Profile,
    password: String,
    use_env: bool,
) -> Result<()> {
    let mut api = Api::new(&profile, false)?;
    api.login(&password).context("Account check failed")?;
    if profile.requires_login {
        api.catalog()
            .context("Cannot read the authenticated server configuration")?;
    }

    if use_env {
        profile.remember(&password)?;
    } else {
        profile.store_password(&password)?;
    }
    if cfg.servers.is_empty() {
        cfg.default_server = Some(name.to_owned());
    }
    let previous = cfg.servers.insert(name.to_owned(), profile);
    cfg.save()?;
    if let Some(old) = previous {
        forget_if_unused(cfg, &old);
    }
    Ok(())
}

/// First run, adding a profile, and signing back in share the same checks as
/// the direct commands. Only commit edited preferences after successful setup.
pub fn setup(
    screen: &mut Screen,
    cfg: &mut Config,
    existing: Option<&str>,
    env_profile: Option<&str>,
) -> Result<Option<String>> {
    let (name, url, current) = if let Some(name) = existing {
        let p = cfg.servers.get(name).context("Unknown server")?;
        (name.to_owned(), p.url.clone(), p.username.clone())
    } else {
        let Some(name) = screen.edit("Add server · Name", "")? else {
            return Ok(None);
        };
        config::valid_name(&name)?;
        ensure!(
            !cfg.servers.contains_key(&name),
            "Server '{name}' already exists"
        );
        let Some(url) = screen.edit("Server URL", "")? else {
            return Ok(None);
        };
        (name, config::server_url(url.trim())?, String::new())
    };
    screen.progress(&format!("Checking {name}…"))?;
    let requires_login = api::probe(&url).context("Server check failed")?;
    let Some(username) = screen.edit("OpenBench username", &current)? else {
        return Ok(None);
    };
    config::valid_name(&username)?;
    let use_env = cfg.servers.is_empty() || existing.is_some_and(|n| Some(n) == env_profile);
    let p = profile(cfg, &name, url, username, requires_login);
    let password = if use_env && std::env::var_os("OPENBENCH_PASSWORD").is_some() {
        p.enter_password(false)?
    } else {
        let Some(password) = screen.password()? else {
            return Ok(None);
        };
        ensure!(!password.is_empty(), "Empty password");
        password
    };
    screen.progress(&format!("Verifying login on {name}…"))?;
    let mut edited = cfg.clone();
    verify_and_store(&mut edited, &name, p, password, use_env)?;
    *cfg = edited;
    Ok(Some(name))
}

pub fn remove(cfg: &mut Config, name: &str) -> Result<()> {
    let mut edited = cfg.clone();
    let profile = edited.servers.remove(name).context("Unknown server")?;
    if edited.default_server.as_deref() == Some(name) {
        edited.default_server = None;
    }
    edited.save()?;
    forget_if_unused(&edited, &profile);
    *cfg = edited;
    Ok(())
}

pub fn run(cmd: ServerCommand, cfg: &mut Config, mode: Mode) -> Result<()> {
    if !matches!(cmd, ServerCommand::List) {
        mode.authorize_write()?;
    }
    match cmd {
        ServerCommand::List => {
            if cfg.servers.is_empty() {
                println!("No servers configured. Run 'openbench server add NAME URL'.");
            }
            for (name, server) in &cfg.servers {
                let marker = if cfg.default_server.as_ref() == Some(name) {
                    "*"
                } else {
                    " "
                };
                println!("{marker} {name}  {}  {}", server.url, server.username);
            }
        }
        ServerCommand::Add {
            name,
            url,
            username,
        } => {
            ensure!(
                !cfg.servers.contains_key(&name),
                "Server '{name}' already exists. Use 'openbench server login {name}'"
            );
            save(cfg, name, config::server_url(&url)?, username, mode)?;
        }
        ServerCommand::Login { name, username } => {
            let current = cfg.servers.get(&name).context("Unknown server")?;
            save(
                cfg,
                name,
                current.url.clone(),
                username.or_else(|| Some(current.username.clone())),
                mode,
            )?;
        }
        ServerCommand::Remove { name } => {
            remove(cfg, &name)?;
            println!("Removed server '{name}'.");
        }
    }
    Ok(())
}
