//! OpenBench has both JSON reads and Django forms. Redirects carry the result of a
//! form submission. Never let the HTTP library follow or replay a write.
use crate::{cli::Kind, config::Profile};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{
    Url,
    blocking::{Client, RequestBuilder, Response},
    cookie::{CookieStore, Jar},
    header::{LOCATION, REFERER},
};
use scraper::{Html, Selector};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use std::{collections::BTreeMap, io::Read, sync::Arc, time::Duration};

pub type Fields = BTreeMap<String, String>;

#[derive(Deserialize)]
pub struct Catalog {
    pub engines: Vec<String>,
    pub books: BTreeMap<String, Value>,
}

#[derive(Deserialize)]
pub struct Engine {
    #[serde(default)]
    pub private: bool,
    pub source: String,
    pub nps: u64,
    pub presets: BTreeMap<String, BTreeMap<String, Value>>,
}

#[derive(Deserialize)]
pub struct Network {
    pub name: String,
    pub sha256: String,
    #[serde(default)]
    pub default: bool,
}

#[derive(Deserialize)]
pub struct Networks {
    pub default: Option<Network>,
    pub networks: Vec<Network>,
}

pub struct Api {
    profile: Profile,
    interactive: bool,
    client: Client,
    cookies: Arc<Jar>,
    root: Url,
    workers_path: &'static str,
    logged_in: bool,
    read_password: Option<String>,
    use_env: bool,
}

pub fn selector(css: &str) -> Selector {
    Selector::parse(css).expect("valid static selector")
}

#[derive(Debug)]
struct HttpStatus(reqwest::StatusCode);

impl std::fmt::Display for HttpStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "OpenBench returned HTTP {}", self.0)
    }
}

impl std::error::Error for HttpStatus {}

#[derive(Debug)]
struct LoginRequired;

impl std::fmt::Display for LoginRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OpenBench login required")
    }
}

pub fn login_required(err: &anyhow::Error) -> bool {
    err.is::<LoginRequired>()
        || err
            .downcast_ref::<HttpStatus>()
            .is_some_and(|s| matches!(s.0.as_u16(), 401 | 403))
}

pub fn temporary_read_failure(err: &anyhow::Error) -> bool {
    err.is::<reqwest::Error>()
        || err.is::<std::io::Error>()
        || err
            .downcast_ref::<HttpStatus>()
            .is_some_and(|s| s.0.is_server_error() || matches!(s.0.as_u16(), 408 | 429))
}

fn body(mut response: Response) -> Result<String> {
    ensure!(
        response.status().is_success(),
        HttpStatus(response.status())
    );
    let mut text = String::new();
    const LIMIT: u64 = 16 * 1024 * 1024;
    (&mut response)
        .take(LIMIT + 1)
        .read_to_string(&mut text)
        .context("Cannot read server response")?;
    ensure!(text.len() <= LIMIT as usize, "Response exceeds 16 MiB");
    Ok(text)
}

fn json(response: Response) -> Result<Value> {
    serde_json::from_str(&body(response)?)
        .map_err(|_| anyhow::anyhow!("Expected OpenBench JSON. Check the server URL and version"))
}

fn decode<T: DeserializeOwned>(value: Value, kind: &str) -> Result<T> {
    serde_json::from_value(value).map_err(|_| anyhow::anyhow!("Invalid OpenBench {kind} response"))
}

fn auth_error(v: &Value) -> bool {
    v["error"]
        .as_str()
        .is_some_and(|s| s.to_lowercase().contains("authenticat"))
}

const REQUEST_TIMEOUT: Duration = Duration::from_secs(45);

fn client_builder() -> reqwest::blocking::ClientBuilder {
    Client::builder()
        .user_agent(concat!("openbench-cli/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(10))
        .timeout(REQUEST_TIMEOUT)
}

fn send(request: RequestBuilder) -> Result<Response> {
    request
        .send()
        .map_err(|e| e.without_url())
        .context("Cannot reach OpenBench")
}

/// Check the public API before asking for or accessing credentials.
/// A protected catalog must be validated after the separate login step.
pub fn probe(url: &str) -> Result<bool> {
    let root = Url::parse(url)?;
    let response = send(client_builder().build()?.get(root.join("api/config/")?))?;
    if matches!(response.status().as_u16(), 401 | 403) {
        return Ok(true);
    }
    let data = json(response)?;
    if auth_error(&data) {
        return Ok(true);
    }
    decode::<Catalog>(data, "configuration")?;
    Ok(false)
}

impl Api {
    pub fn new(profile: &Profile, interactive: bool) -> Result<Self> {
        let cookies = Arc::new(Jar::default());
        let client = client_builder().cookie_provider(cookies.clone()).build()?;
        Ok(Self {
            profile: profile.clone(),
            client,
            interactive,
            cookies,
            root: Url::parse(&profile.url)?,
            workers_path: "machines/",
            logged_in: false,
            read_password: None,
            use_env: true,
        })
    }

    // Only the explicitly targeted profile may use a process-wide password.
    // Every other profile has its own keyring entry, even in the same window.
    pub fn dashboard(profile: &Profile, use_env: bool) -> Result<Self> {
        let mut api = Self::new(profile, false)?;
        api.use_env = use_env;
        Ok(api)
    }

    // A watch can authenticate before opening the terminal. Background reads
    // must never prompt over the dashboard or compete with its keyboard input.
    pub fn disable_prompts(&mut self) {
        self.interactive = false;
    }

    fn url(&self, path: &str) -> Url {
        self.root
            .join(path)
            .expect("static relative OpenBench path")
    }

    fn engine_url(&self, path: &str, engine: &str) -> Result<Url> {
        ensure!(
            !matches!(engine, "" | "." | "..") && !engine.contains(['/', '\\']),
            "Invalid engine name"
        );
        let mut url = self.url(path);
        url.path_segments_mut()
            .unwrap()
            .pop_if_empty()
            .push(engine)
            .push("");
        Ok(url)
    }

    fn redirects_to(&self, resp: &Response, path: &str) -> bool {
        matches!(resp.status().as_u16(), 302 | 303)
            && resp
                .headers()
                .get(LOCATION)
                .and_then(|h| h.to_str().ok())
                .and_then(|s| resp.url().join(s).ok())
                .is_some_and(|url| url == self.url(path))
    }

    fn cookie(&self, name: &str) -> Option<String> {
        let header = self.cookies.cookies(&self.root)?;
        header.to_str().ok()?.split(';').find_map(|pair| {
            let (key, value) = pair.trim().split_once('=')?;
            (key == name && !value.is_empty()).then(|| value.to_owned())
        })
    }

    pub fn login(&mut self, password: &str) -> Result<()> {
        let url = self.url("login/");
        let page = Html::parse_document(&body(send(self.client.get(url.clone()))?)?);
        let token = page
            .select(&selector("input[name=csrfmiddlewaretoken]"))
            .next()
            .and_then(|el| el.attr("value"))
            .context("Missing CSRF token on OpenBench login page")?;
        let response = send(
            self.client
                .post(url.clone())
                .header(REFERER, url.as_str())
                .form(&[
                    ("username", self.profile.username.as_str()),
                    ("password", password),
                    ("csrfmiddlewaretoken", token),
                ]),
        )?;
        if self.redirects_to(&response, "login/") || response.status().as_u16() == 401 {
            bail!("OpenBench login failed. Check the username and password");
        }
        // Preserve the status so a temporary outage during private-server
        // polling can recover without prompting for new credentials.
        if response.status().is_server_error() || response.status().is_client_error() {
            return Err(HttpStatus(response.status()))
                .context("Login was not confirmed by OpenBench");
        }
        ensure!(
            self.redirects_to(&response, "index/") && self.cookie("sessionid").is_some(),
            "Login was not confirmed by OpenBench (HTTP {})",
            response.status()
        );
        // Both servers redirect successful logins to the index. Check a
        // session-only page instead, which also reports disabled accounts.
        let response = send(self.client.get(self.url("profile/")))?;
        ensure!(
            !response.status().is_redirection(),
            "Login session or OpenBench profile missing"
        );
        let profile = Html::parse_document(&body(response)?);
        ensure!(
            profile.select(&selector(".error-message")).next().is_none(),
            "OpenBench account is not enabled or is missing a profile"
        );
        self.logged_in = true;
        self.read_password = None;
        Ok(())
    }

    fn saved_password(&self) -> Result<Option<String>> {
        if let Some(secret) = &self.read_password {
            return Ok(Some(secret.clone()));
        }
        if self.use_env {
            self.profile.saved_password()
        } else {
            self.profile.keyring_password()
        }
    }

    fn password(&self) -> Result<String> {
        match self.saved_password()? {
            Some(p) => Ok(p),
            None if !self.use_env => bail!("Missing credentials. Log in from Servers"),
            None => self.profile.enter_password(self.interactive),
        }
    }

    pub fn require_login(&mut self) -> Result<()> {
        if !self.logged_in {
            let result = self.password().and_then(|p| self.login(&p));
            if !self.interactive
                && let Err(e) = &result
                && !temporary_read_failure(e)
            {
                return result.context(LoginRequired);
            }
            result?;
        }
        Ok(())
    }

    pub fn use_personal_presets(&mut self) -> Result<()> {
        // User-owned presets are only returned for a session, even on public servers.
        if !self.logged_in
            && let Some(secret) = self.saved_password()?
        {
            self.login(&secret)?;
        }
        Ok(())
    }

    // Protected read-only API endpoints accept credentials in POST without a session.
    fn authenticated_read(&mut self, url: Url) -> Result<Response> {
        if self.read_password.is_none() {
            self.read_password = Some(self.password()?);
        }
        send(self.client.post(url).form(&[
            ("username", self.profile.username.as_str()),
            ("password", self.read_password.as_deref().unwrap()),
        ]))
    }

    fn read(&mut self, url: Url) -> Result<Value> {
        let mut value = None;
        if self.logged_in || (!self.profile.requires_login && self.read_password.is_none()) {
            let response = send(self.client.get(url.clone()))?;
            if !matches!(response.status().as_u16(), 401 | 403) {
                value = Some(json(response)?);
            }
        }
        let v = match value {
            Some(data) if !auth_error(&data) => data,
            _ if self.logged_in => bail!("OpenBench session expired or account disabled"),
            _ => json(self.authenticated_read(url)?)?,
        };
        if let Some(e) = v.get("error") {
            if auth_error(&v) {
                bail!("OpenBench authentication required or account disabled");
            }
            if e.as_str()
                .is_some_and(|s| s.contains("does not exist") || s.contains("not found"))
            {
                bail!("Requested OpenBench resource does not exist");
            }
            bail!("OpenBench rejected the request");
        }
        Ok(v)
    }

    pub fn catalog(&mut self) -> Result<Catalog> {
        decode(self.read(self.url("api/config/"))?, "configuration")
    }

    pub fn engine_sources(&mut self) -> Result<BTreeMap<String, String>> {
        let data = self.read(self.url("api/buildinfo/"))?;
        Ok(data
            .as_object()
            .context("Invalid engine directory")?
            .iter()
            .filter_map(|(name, engine)| {
                Some((name.clone(), engine["source"].as_str()?.to_owned()))
            })
            .collect())
    }

    pub fn engine(&mut self, name: &str, kind: Kind) -> Result<Engine> {
        let mut data = self.read(self.engine_url("api/config/", name)?)?;
        let config = data
            .as_object_mut()
            .context("Invalid OpenBench engine configuration")?;
        // Decode only the requested set. Some servers have no DataGen presets.
        let presets = match kind {
            Kind::Test => config
                .remove("test_presets")
                .context("Missing test presets")?,
            Kind::DataGen => config
                .remove("datagen_presets")
                .unwrap_or_else(|| Value::Object(Default::default())),
        };
        config.insert("presets".into(), presets);
        decode(data, "engine configuration")
    }

    pub fn networks(&mut self, name: &str) -> Result<Networks> {
        decode(
            self.read(self.engine_url("api/networks/", name)?)?,
            "network list",
        )
    }

    pub fn workload<T: DeserializeOwned>(&mut self, kind: Kind, id: u64) -> Result<T> {
        let mut value = self.read(self.url(&format!("api/workload/{id}/info/")))?;
        let info = value
            .get_mut("info")
            .context("Invalid OpenBench workload response")?
            .take();
        ensure!(
            info["id"].as_u64() == Some(id),
            "Missing or mismatched workload ID for #{id}"
        );
        let actual = match info["test_mode"].as_str() {
            Some("SPRT" | "GAMES") => Kind::Test,
            Some("DATAGEN") => Kind::DataGen,
            Some("SPSA" | "TUNE") => bail!("Workload #{id} is a Tune. Tunes are unsupported"),
            Some(_) => bail!("Unsupported workload type for #{id}"),
            None => bail!("Missing test_mode for workload #{id}"),
        };
        ensure!(
            kind == actual,
            "Workload #{id} is a {}. Expected a {}",
            actual.noun(),
            kind.noun()
        );
        decode(info, kind.noun())
    }

    // The preceding workload read has already established whether authentication
    // is required. A successful download can be many GiB. Only buffer JSON errors.
    pub fn pgns(&mut self, id: u64) -> Result<Response> {
        let url = self.url(&format!("api/pgns/{id}/"));
        let response = if self.read_password.is_some() {
            self.authenticated_read(url)?
        } else {
            send(self.client.get(url))?
        };
        ensure!(
            response.status() == reqwest::StatusCode::OK,
            HttpStatus(response.status())
        );
        let mime = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|s| s.to_str().ok())
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default()
            .trim();
        if mime.eq_ignore_ascii_case("application/json") {
            let data = json(response)?;
            let error = data["error"].as_str().unwrap_or_default().to_lowercase();
            if auth_error(&data) {
                bail!("OpenBench authentication required for PGN download");
            } else if error.contains("processing") || error.contains("still on") {
                bail!("PGN archive for DataGen #{id} is still being prepared. Try again shortly");
            } else if error.contains("unable to find") {
                bail!("No PGN archive available for DataGen #{id}");
            } else if error.contains("active") {
                bail!("DataGen #{id} is still active");
            }
            bail!("OpenBench rejected the PGN download for DataGen #{id}");
        }
        Ok(response)
    }

    fn page(&mut self, path: &str, timeout: Duration) -> Result<Response> {
        if self.profile.requires_login {
            self.require_login()?;
        }
        let get = |api: &Self| send(api.client.get(api.url(path)).timeout(timeout));
        let mut response = get(self)?;
        if self.redirects_to(&response, "login/") {
            self.require_login()?;
            response = get(self)?;
            if self.redirects_to(&response, "login/") {
                return Err(anyhow::anyhow!("Session expired")).context(LoginRequired);
            }
        }
        Ok(response)
    }

    pub fn index(&mut self) -> Result<Html> {
        let page = Html::parse_document(&body(self.page("index/", REQUEST_TIMEOUT)?)?);
        if page
            .select(&selector("a[href='/workers/'], a[href='/workers']"))
            .next()
            .is_some()
        {
            self.workers_path = "workers/";
        }
        Ok(page)
    }

    pub fn workers(&mut self) -> Result<Html> {
        // Optional capacity readings share the poller with the live scores.
        const TIMEOUT: Duration = Duration::from_secs(5);
        let mut response = self.page(self.workers_path, TIMEOUT)?;
        // Direct watches don't read the index. Accept only the known local
        // destination, and remember it instead of following redirects on every poll.
        if self.workers_path == "machines/" && self.redirects_to(&response, "workers/") {
            self.workers_path = "workers/";
            response = self.page(self.workers_path, TIMEOUT)?;
        }
        Ok(Html::parse_document(&body(response)?))
    }

    // The web form and scripts/ share the same upstream handler. Use the
    // authenticated form so that no password is part of the test payload.
    fn post_form(&self, path: &str, fields: &Fields) -> Result<Response> {
        ensure!(self.logged_in, "Log in before changing workloads");
        let csrf = self
            .cookie("csrftoken")
            .context("Missing login CSRF cookie")?;
        let request = self
            .client
            .post(self.url(path))
            .header(REFERER, self.root.as_str())
            .header("X-CSRFToken", csrf)
            .form(fields);
        send(request).context("Write outcome unknown. Check status before retrying")
    }

    pub fn create(&self, kind: Kind, fields: &Fields) -> Result<()> {
        let path = format!("{}/new/", kind.path());
        let response = self.post_form(&path, fields)?;
        if self.redirects_to(&response, &path) {
            bail!(
                "OpenBench rejected the {}. Check the branches, bench counts and preset settings",
                kind.noun()
            );
        }
        if self.redirects_to(&response, "login/") {
            bail!("Login expired or account disabled");
        }
        ensure!(
            self.redirects_to(&response, "index/"),
            "Unexpected creation response (HTTP {}). Check status before retrying",
            response.status()
        );
        Ok(())
    }

    pub fn stop(&mut self, kind: Kind, id: u64) -> Result<()> {
        let response = self.post_form(&format!("{}/{id}/STOP/", kind.path()), &Fields::new())?;
        ensure!(
            self.redirects_to(&response, "index/"),
            "Unexpected stop response (HTTP {}). Check status before retrying",
            response.status()
        );
        // Permission errors redirect to exactly the same URL as success.
        let page = self
            .index()
            .context("Could not confirm stop. Check status before retrying")?;
        ensure!(
            page.select(&selector(".error-message")).next().is_none(),
            "Stop rejected. Only the author or an approver can stop a {}",
            kind.noun()
        );
        ensure!(
            page.select(&selector(".status-message")).any(|el| el
                .text()
                .any(|text| text.to_lowercase().contains("stopped"))),
            "Stop was not confirmed. Check status before retrying"
        );
        Ok(())
    }
}

/// A separate, anonymous client. Never send OpenBench cookies to GitHub,
/// follow repository redirects or run a Git remote helper.
pub fn github_default_branch(source: &str) -> Option<String> {
    let path = source
        .strip_prefix("https://github.com/")?
        .trim_end_matches('/');
    let (owner, repo) = path.split_once('/')?;
    let repo = repo.trim_end_matches(".git");
    let mut url = Url::parse("https://api.github.com/repos/").ok()?;
    url.path_segments_mut()
        .ok()?
        .pop_if_empty()
        .push(owner)
        .push(repo);
    let client = client_builder()
        .timeout(Duration::from_secs(5))
        .build()
        .ok()?;
    let result = json(client.get(url).send().ok()?).ok()?;
    default_branch(&result)
}

fn default_branch(metadata: &Value) -> Option<String> {
    let branch = metadata["default_branch"].as_str()?;
    crate::git::valid_revision(branch).then(|| branch.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn repository_metadata_preserves_custom_defaults_and_allows_manual_fallback() {
        for name in ["trunk", "master", "release/stable"] {
            assert_eq!(
                default_branch(&json!({"default_branch":name})).as_deref(),
                Some(name)
            );
        }
        for value in [
            json!({}),
            json!({"default_branch":""}),
            json!({"default_branch":"invalid rev"}),
            json!({"default_branch":null}),
        ] {
            assert!(default_branch(&value).is_none());
        }
    }
}
