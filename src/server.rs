use crate::{
    Mode,
    api::{self, Api},
    cli::ServerCommand,
    config::{self, Config, Profile},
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
    let profile = Profile {
        url,
        username,
        requires_login,
        default_preset: cfg
            .servers
            .get(&name)
            .and_then(|p| p.default_preset.clone()),
        default_datagen_preset: cfg
            .servers
            .get(&name)
            .and_then(|p| p.default_datagen_preset.clone()),
    };
    let password = profile.enter_password(mode.interactive)?;
    let mut api = Api::new(&profile, mode.interactive)?;
    api.login(&password).context("Account check failed")?;
    if profile.requires_login {
        api.catalog()
            .context("Cannot read the authenticated server configuration")?;
    }

    profile.remember(&password)?;
    if cfg.servers.is_empty() {
        cfg.default_server = Some(name.clone());
    }
    let previous = cfg.servers.insert(name.clone(), profile);
    cfg.save()?;
    if let Some(old) = previous {
        forget_if_unused(cfg, &old);
    }
    println!("Verified login and saved server '{name}'.");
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
            let profile = cfg.servers.remove(&name).context("Unknown server")?;
            if cfg.default_server.as_ref() == Some(&name) {
                cfg.default_server = None;
            }
            cfg.save()?;
            forget_if_unused(cfg, &profile);
            println!("Removed server '{name}'.");
        }
    }
    Ok(())
}
