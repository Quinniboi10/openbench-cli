use anyhow::{Context, Result, bail, ensure};
use directories::BaseDirs;
use reqwest::Url;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, Write},
    num::NonZeroU32,
    path::{Path, PathBuf},
};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub default_server: Option<String>,
    pub default_preset: Option<String>,
    pub default_datagen_preset: Option<String>,
    pub headless: bool,
    pub git: Git,
    pub display: Display,
    pub servers: BTreeMap<String, Profile>,
    pub engines: BTreeMap<String, Engine>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub url: String,
    pub username: String,
    #[serde(default)]
    pub requires_login: bool,
    pub default_preset: Option<String>,
    pub default_datagen_preset: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Engine {
    pub default_preset: Option<String>,
    pub default_datagen_preset: Option<String>,
    pub base: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Git {
    pub remote: String,
    pub detect_base: bool,
}

impl Default for Git {
    fn default() -> Self {
        Self {
            remote: "origin".into(),
            detect_base: true,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Color {
    Auto,
    Never,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Display {
    pub color: Color,
    pub refresh_interval: NonZeroU32,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            color: Color::Auto,
            refresh_interval: NonZeroU32::new(10).unwrap(),
        }
    }
}

pub fn path() -> Result<PathBuf> {
    if let Some(path) = env::var_os("OPENBENCH_CONFIG") {
        ensure!(!path.is_empty(), "OPENBENCH_CONFIG is empty");
        return Ok(path.into());
    }
    let dirs = BaseDirs::new()
        .context("Cannot find user configuration directory. Set OPENBENCH_CONFIG")?;
    Ok(dirs.config_dir().join("openbench").join("config.toml"))
}

pub fn read<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let data =
        fs::read_to_string(path).with_context(|| format!("Cannot read {}", path.display()))?;
    // TOML's default error formatter includes the original line, which might contain a secret.
    toml::from_str(&data).map_err(|e| {
        let line = e.span().map_or(1, |r| {
            data.as_bytes()
                .iter()
                .take(r.start)
                .filter(|&&b| b == b'\n')
                .count()
                + 1
        });
        anyhow::anyhow!(
            "Invalid TOML or unsupported setting in {} near line {line}",
            path.display()
        )
    })
}

impl Config {
    pub fn load() -> Result<Self> {
        let file = path()?;
        if !file.try_exists()? {
            return Ok(Self::default());
        }
        let mut cfg: Self = read(&file)?;
        for server in cfg.servers.values_mut() {
            server.url = server_url(&server.url)?;
        }
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<()> {
        if let Some(name) = &self.default_server {
            ensure!(
                self.servers.contains_key(name),
                "Default server is missing from [servers]"
            );
        }
        for (name, profile) in &self.servers {
            valid_name(name)?;
            valid_name(&profile.username)?;
            server_url(&profile.url)?;
        }
        valid_name(&self.git.remote)?;
        Ok(())
    }

    pub fn save(&self) -> Result<()> {
        self.validate()?;
        let file = path()?;
        let dir = file
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.write_all(toml::to_string_pretty(self)?.as_bytes())?;
        temp.as_file().sync_all()?;
        temp.persist(&file)
            .with_context(|| format!("Cannot save {}", file.display()))?;
        Ok(())
    }

    pub fn select<'a>(&'a self, name: Option<&'a str>) -> Result<(&'a str, &'a Profile)> {
        let name = name.or(self.default_server.as_deref()).context(
            "No default server. Use --server NAME or run 'openbench server add NAME URL'",
        )?;
        Ok((
            name,
            self.servers
                .get(name)
                .with_context(|| format!("Unknown server '{name}'. Run 'openbench server list'"))?,
        ))
    }
}

pub fn valid_name(s: &str) -> Result<()> {
    ensure!(
        !s.is_empty()
            && !s.starts_with('-')
            && s.chars()
                .all(|c| c.is_alphanumeric() || "._+@-".contains(c)),
        "Invalid name. Use letters, numbers, or . _ + @ -"
    );
    Ok(())
}

pub fn server_url(raw: &str) -> Result<String> {
    let mut url = Url::parse(raw).map_err(|_| anyhow::anyhow!("Invalid server URL"))?;
    ensure!(
        url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "Use a server URL without credentials, query or fragment"
    );
    let local = matches!(url.host_str(), Some("localhost" | "[::1]"))
        || url
            .host_str()
            .and_then(|h| h.parse::<std::net::IpAddr>().ok())
            .is_some_and(|ip| ip.is_loopback());
    ensure!(
        url.scheme() == "https" || (url.scheme() == "http" && local),
        "Use HTTPS for OpenBench credentials (HTTP is allowed on loopback)"
    );
    if !url.path().ends_with('/') {
        url.path_segments_mut().unwrap().push("");
    }
    Ok(url.into())
}

pub fn prompt(label: &str) -> Result<String> {
    eprint!("{label}: ");
    io::stderr().flush()?;
    let mut line = String::new();
    ensure!(io::stdin().read_line(&mut line)? > 0, "Input closed");
    Ok(line.trim().to_owned())
}

impl Profile {
    fn entry(&self) -> Result<keyring::Entry> {
        keyring::Entry::new(&format!("openbench:{}", self.url), &self.username)
            .map_err(|_| anyhow::anyhow!("Cannot access the system keyring"))
    }

    pub fn saved_password(&self) -> Result<Option<String>> {
        if let Some(password) = env::var_os("OPENBENCH_PASSWORD") {
            ensure!(!password.is_empty(), "OPENBENCH_PASSWORD is empty");
            return Ok(Some(
                password
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("Invalid OPENBENCH_PASSWORD"))?,
            ));
        }
        self.keyring_password()
    }

    pub fn keyring_password(&self) -> Result<Option<String>> {
        Ok(self.entry()?.get_password().ok())
    }

    pub fn enter_password(&self, interactive: bool) -> Result<String> {
        if env::var_os("OPENBENCH_PASSWORD").is_some() {
            return self.saved_password()?.context("Missing OPENBENCH_PASSWORD");
        }
        if !interactive {
            bail!(
                "Missing credentials. Set OPENBENCH_PASSWORD or run 'openbench server login NAME' in a terminal"
            );
        }
        let secret = rpassword::prompt_password("OpenBench password: ")?;
        ensure!(!secret.is_empty(), "Empty password");
        Ok(secret)
    }

    pub fn remember(&self, password: &str) -> Result<()> {
        if env::var_os("OPENBENCH_PASSWORD").is_some() {
            return Ok(());
        }
        self.store_password(password)
    }

    pub fn store_password(&self, password: &str) -> Result<()> {
        self.entry()?.set_password(password).map_err(|_| {
            anyhow::anyhow!(
                "Cannot save password to the system keyring. Unlock it or use OPENBENCH_PASSWORD"
            )
        })
    }

    pub fn forget(&self) {
        match self.entry().map(|entry| entry.delete_credential()) {
            Ok(Ok(()) | Err(keyring::Error::NoEntry)) => (),
            _ => eprintln!("warning: Could not check or remove the old system keyring entry"),
        }
    }
}
