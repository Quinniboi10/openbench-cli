use serde_json::json;
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::{Arc, Mutex},
    thread,
};
use tiny_http::{Header, Request, Response, Server};

pub type Form = BTreeMap<String, String>;

#[derive(Default)]
pub struct State {
    pub requests: Vec<String>,
    pub forms: Vec<Form>,
    pub login_fails: bool,
    pub login_unavailable: bool,
    pub index: Option<&'static str>,
    pub invalid_catalog: bool,
    pub index_failures: usize,
    pub private: bool,
    pub bad_reply: bool,
    pub reject_stop: bool,
    pub fail_create: bool,
    pub stopped: bool,
    pub polls: usize,
    pub fail_poll: Option<usize>,
    pub workers_redirect: bool,
    pub datagen_presets: Option<serde_json::Value>,
    pub finish_datagen: Option<usize>,
    pub archive: Option<Vec<u8>>,
    pub archive_error: Option<&'static str>,
}

// Include the short on-page username, the canonical profile URL, an unsupported
// workload and a completed test, as in Templates/OpenBench/index.html.
const INDEX: &str = r#"<table class="test-list stripes hoverable">
<tr class="table-header"><th colspan="6">Pending</th></tr>
<tr class="test-row"><td><a href="/user/chessplayer">Chessp</a><div class="owner-engine">Prelude</div></td>
<td><a href="/test/2/">pending</a></td><td class="statblock">LLR: 0.00 (0, 0)<br>Games: 0 W: 0 L: 0 D: 0</td></tr>
<tr class="test-row"><td><a href="/user/other">Other</a><div class="owner-engine">Chaos</div></td>
<td><a href="/datagen/6/">waiting</a></td><td class="statblock">Generated 0/100000 Games<br>Elo: 0.00<br>Games: 0 W: 0 L: 0 D: 0</td></tr>
<tr class="table-header"><th>Active 2 workers</th></tr>
<tr class="table-small-header"><th>Priority 0</th></tr>
<tr class="test-row"><td><a href="/tune/3/">Tune</a></td></tr>
<tr class="test-row"><td><a href="/user/chessplayer">Chessp</a><div class="owner-engine">Prelude</div></td>
<td><a href="/datagen/4/">patch</a></td><td class="statblock">Generated 12/20 Games<br>Elo: -1.20 +- 5.60 (95%) [N=20]<br>Ptnml(0-2): 1, 1, 3, 1, 0</td></tr>
<tr class="test-row"><td><a href="/user/other">Other</a><div class="owner-engine">Chaos</div></td>
<td><a href="/test/1/">lmr</a></td><td class="statblock">LLR: -0.12 (-2.94, 2.94)<br>Games: 12 W: 2 L: 4 D: 6</td></tr>
<tr class="table-header"><th>Finished</th></tr>
<tr class="test-row"><td><a href="/datagen/7/">done</a></td></tr>
<tr class="test-row"><td><a href="/test/5/">Finished</a></td></tr></table>"#;

fn serve(mut req: Request, state: &mut State, secret: &str) {
    let path = req.url().to_string();
    let method = req.method().as_str().to_string();
    state.requests.push(format!("{method} {path}"));
    let logged_in = req
        .headers()
        .iter()
        .any(|h| h.field.equiv("Cookie") && h.value.as_str().contains("sessionid=fixture"));
    let mut data = String::new();
    req.as_reader().read_to_string(&mut data).unwrap();
    let form: Form = url::form_urlencoded::parse(data.as_bytes())
        .into_owned()
        .collect();
    let valid = form.get("username").is_some_and(|u| u == "chessplayer")
        && form.get("password").is_some_and(|p| p == secret);
    let method = if method == "POST" && path.starts_with("/api/") && valid {
        "GET".to_string()
    } else {
        method
    };
    let mut headers = vec![];
    let mut status = 200;
    let body = match (method.as_str(), path.as_str()) {
        ("GET", "/login/") => {
            headers.push(("Set-Cookie", "csrftoken=initial; Path=/"));
            "<form><input name='csrfmiddlewaretoken' value='token'></form>".into()
        }
        ("POST", "/login/") if state.login_unavailable => {
            state.login_unavailable = false;
            status = 503;
            String::new()
        }
        ("POST", "/login/") => {
            let valid = form.get("username").is_some_and(|u| u == "chessplayer")
                && form.get("password").is_some_and(|p| p == secret)
                && form
                    .get("csrfmiddlewaretoken")
                    .is_some_and(|p| p == "token");
            status = 302;
            if valid && !state.login_fails {
                headers.extend([
                    ("Set-Cookie", "sessionid=fixture; Path=/; HttpOnly"),
                    ("Set-Cookie", "csrftoken=new; Path=/"),
                    ("Location", "/index/"),
                ]);
            } else {
                headers.push(("Location", "/login/"));
            }
            String::new()
        }
        ("GET", "/profile/") if logged_in => "<main>Profile</main>".into(),
        ("GET", "/machines/") if state.workers_redirect => {
            headers.push(("Location", "/workers/"));
            status = 302;
            String::new()
        }
        ("GET", "/machines/") => include_str!("../fixtures/machines.html").into(),
        ("GET", "/workers/") => include_str!("../fixtures/workers.html").into(),
        ("GET", "/index/") if state.index_failures > 0 => {
            state.index_failures -= 1;
            status = 503;
            String::new()
        }
        ("GET", "/index/") if state.private && !logged_in => {
            status = 302;
            headers.push(("Location", "/login/"));
            String::new()
        }
        ("GET", "/index/") => {
            if state.stopped {
                format!("<div class='status-message'>Workload was Stopped!</div>{INDEX}")
            } else if state.reject_stop && state.requests.iter().any(|s| s.contains("/STOP/")) {
                format!("<div class='error-message'>Not allowed</div>{INDEX}")
            } else {
                state.index.unwrap_or(INDEX).into()
            }
        }
        ("GET", p) if state.private && p.starts_with("/api/") && !logged_in && !valid => {
            json!({"error":"API requires authentication for this server"}).to_string()
        }
        ("GET", "/api/config/") if state.invalid_catalog => "{}".into(),
        ("GET", "/api/config/") => {
            json!({"engines":["Prelude","Chaos"],"books":{"book.epd":{}}}).to_string()
        }
        ("GET", "/api/buildinfo/") => json!({
            "Prelude":{"source":"https://github.com/example/Prelude"},
            "Chaos":{"source":"https://github.com/chessplayer/Chaos"},
        }).to_string(),
        ("GET", "/api/config/Chaos/") => json!({
            "source":"https://github.com/chessplayer/Chaos","nps":1000000, "private":true,
            "test_presets":{"STC":{"book_name":"book.epd","test_bounds":"[0.00, 5.00]","base_branch":"trunk"}},
            "datagen_presets":{"default":{}}
        }).to_string(),
        ("GET", "/api/config/Prelude/") => json!({
            "source":"https://github.com/example/Prelude","nps":1500000,
            "datagen_presets":state.datagen_presets.as_ref().unwrap_or(&json!({"default":{}})),
            "test_presets":{
                "default":{"book_name":"book.epd","test_bounds":"[0.00, 5.00]"},
                "STC":{"both_time_control":"8.0+0.08","priority":1},
                "LTC":{"dev_time_control":"40+0.4","base_time_control":"40+0.4"},
                "Fixed":{"test_max_games":200}
            }
        })
        .to_string(),
        ("GET", "/api/networks/Prelude/" | "/api/networks/Chaos/") => json!({
            "default":{"name":"prelude08","sha256":"11111111"},
            "networks":[{"name":"prelude08","sha256":"11111111","default":true},
                {"name":"prelude09","sha256":"22222222"},
                {"name":"duplicate","sha256":"33333333"},{"name":"duplicate","sha256":"44444444"}]
        })
        .to_string(),
        ("GET", p) if p.starts_with("/api/workload/") && p.ends_with("/info/") => {
            let id: u64 = p.split('/').nth(3).unwrap().parse().unwrap();
            state.polls += 1;
            let mode = match id {
                3 => "SPSA",
                4 | 6 | 7 => "DATAGEN",
                5 => "GAMES",
                _ => "SPRT",
            };
            let completed =
                id == 7 || (id == 4 && state.finish_datagen.is_some_and(|n| state.polls >= n));
            let done = state.stopped || completed || (id == 5 && state.polls >= 2);
            if state.fail_poll == Some(state.polls) {
                status = 503;
                String::new()
            } else if id == 404 {
                json!({"error":"Requested Workload Id does not exist"}).to_string()
            } else if state.bad_reply {
                "[]".into()
            } else {
                json!({"info":{
                "id":id,"author":if id==6 {"other"} else {"chessplayer"},"test_mode":mode,"dev_engine":"Prelude","base_engine":"Prelude",
                "dev":{"name":"patch","sha":"abcdef1234567890","bench":1234567},
                "base":{"name":"main","sha":"ffeeddccbbaa","bench":7654321},
                "dev_options":"Threads=1 Hash=16","base_options":"Threads=1 Hash=16",
                "dev_time_control":"8+0.08","base_time_control":"8+0.08","info":"Search change",
                "approved":id!=2 && id!=6,"finished":done,"deleted":false,"passed":completed,"failed":false,
                "games":if completed {22} else if id == 6 {0} else {12},
                "tri":[4,6,2],"use_tri":false,"penta":[1,1,3,1,0],
                "max_games":if id==6 {100000} else {20},"elolower":0.0,"eloupper":2.0,
                "book_name":"NONE","play_reverses":true,"upload_pgns":"COMPACT","genfens_args":"depth 6",
                "lowerllr":-2.94,"upperllr":2.94,"currentllr":-0.12
            }}).to_string()
            }
        }
        ("GET", "/api/pgns/7/" | "/api/pgns/4/") => {
            if let Some(bytes) = state.archive.as_ref() {
                let response = Response::from_data(bytes.clone())
                    .with_header(
                        Header::from_bytes("Content-Type", "application/octet-stream").unwrap(),
                    )
                    .with_header(
                        Header::from_bytes(
                            "Content-Disposition",
                            "attachment; filename=ignored.tar",
                        )
                        .unwrap(),
                    );
                req.respond(response).unwrap();
                return;
            }
            headers.push(("Content-Type", "application/json; charset=utf-8"));
            json!({"error": state.archive_error.unwrap_or("Unable to find PGN for Workload")})
                .to_string()
        }
        ("POST", "/test/new/" | "/test/1/STOP/" | "/datagen/new/" | "/datagen/4/STOP/") => {
            let csrf = req
                .headers()
                .iter()
                .any(|h| h.field.equiv("X-CSRFToken") && h.value.as_str() == "new");
            if !logged_in || !csrf {
                status = 403;
            } else {
                assert!(!form.contains_key("password"));
                assert!(!form.values().any(|v| v.contains(secret)));
                if path.ends_with("/new/") {
                    state.forms.push(form);
                } else if !state.reject_stop {
                    state.stopped = true;
                }
                if state.fail_create {
                    status = 500;
                } else {
                    status = 302;
                    headers.push(("Location", "/index/"));
                }
            }
            String::new()
        }
        _ => {
            status = 404;
            String::new()
        }
    };
    let mut response = Response::from_string(body).with_status_code(status);
    for (k, v) in headers {
        response.add_header(Header::from_bytes(k, v).unwrap());
    }
    req.respond(response).unwrap();
}

pub struct Lab {
    _dir: tempfile::TempDir,
    pub repo: PathBuf,
    pub config: PathBuf,
    pub url: String,
    pub state: Arc<Mutex<State>>,
    server: Arc<Server>,
    secret: String,
    worker: Option<thread::JoinHandle<()>>,
}

impl Drop for Lab {
    fn drop(&mut self) {
        self.server.unblock();
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap();
        }
    }
}

impl Lab {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let secret = tempfile::Builder::new()
            .rand_bytes(32)
            .tempdir_in(dir.path())
            .unwrap()
            .path()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let repo = dir.path().join("Prelude");
        let config = dir.path().join("config.toml");
        fs::create_dir(&repo).unwrap();
        let server = Arc::new(Server::http("127.0.0.1:0").unwrap());
        let url = format!("http://{}", server.server_addr());
        let state = Arc::new(Mutex::new(State::default()));
        let worker = {
            let state = state.clone();
            let secret = secret.clone();
            let server = server.clone();
            thread::spawn(move || {
                while let Ok(req) = server.recv() {
                    serve(req, &mut state.lock().unwrap(), &secret);
                }
            })
        };
        let lab = Self {
            _dir: dir,
            repo,
            config,
            url,
            state,
            server,
            secret,
            worker: Some(worker),
        };
        lab.configure("default_preset='STC'");
        lab
    }

    pub fn configure(&self, extra: &str) {
        fs::write(
            &self.config,
            format!(
                "default_server='lab'\n{extra}\n[servers.lab]\nusername='chessplayer'\nurl='{}'\n",
                self.url
            ),
        )
        .unwrap();
    }

    pub fn git(&self, args: &[&str]) {
        let status = Command::new("git")
            .current_dir(&self.repo)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.config.with_extension("empty"))
            .status()
            .unwrap();
        assert!(status.success());
    }

    pub fn checkout(&self) {
        self.git(&["init", "-q", "-b", "main"]);
        self.git(&[
            "remote",
            "add",
            "origin",
            "https://mirror.invalid/fork/Prelude.git",
        ]);
        self.git(&[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "Initial\nBench: 1234567",
        ]);
        self.git(&["checkout", "-qb", "patch"]);
        self.git(&[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "History 16384\nBench: 3216531",
        ]);
        for branch in ["main", "patch"] {
            self.git(&[
                "update-ref",
                &format!("refs/remotes/origin/{branch}"),
                branch,
            ]);
        }
        self.git(&[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ]);
    }

    pub fn cmd(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_openbench"));
        cmd.current_dir(&self.repo)
            .args(args)
            .stdin(Stdio::null())
            .env("OPENBENCH_CONFIG", &self.config)
            .env("OPENBENCH_PASSWORD", &self.secret)
            .env("NO_PROXY", "127.0.0.1")
            .env("no_proxy", "127.0.0.1");
        cmd
    }

    pub(super) fn assert_no_secret(&self, text: &str) {
        assert!(!text.contains(&self.secret));
    }

    fn invoke(&self, args: &[&str], success: bool) -> Output {
        let output = self.cmd(args).output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        self.assert_no_secret(&stdout);
        self.assert_no_secret(&stderr);
        assert!(!stderr.contains("panicked"), "unexpected panic: {stderr}");
        assert_eq!(
            output.status.success(),
            success,
            "args {args:?}\n{stdout}\n{stderr}"
        );
        if self.config.exists() {
            assert!(
                !fs::read_to_string(&self.config)
                    .unwrap()
                    .contains(&self.secret)
            );
        }
        output
    }

    pub fn ok(&self, args: &[&str]) -> (String, String) {
        let result = self.invoke(args, true);
        (
            String::from_utf8(result.stdout).unwrap(),
            String::from_utf8(result.stderr).unwrap(),
        )
    }

    pub fn error(&self, args: &[&str]) -> String {
        let result = self.invoke(args, false);
        String::from_utf8(result.stderr).unwrap()
    }

    pub fn writes(&self) -> Vec<String> {
        self.state
            .lock()
            .unwrap()
            .requests
            .iter()
            .filter(|s| s.contains("/test/") || s.contains("/datagen/") || s.contains("/scripts/"))
            .cloned()
            .collect()
    }
}
