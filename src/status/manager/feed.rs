//! One reader per profile. Network calls never hold the UI lock. The reader
//! continues to sample both kinds of workload even while a modal form is open.
use super::{JobId, Notice};
use crate::{
    api::{self, Api},
    cli::Kind,
    config::{Config, Profile},
    status::{
        Summary, Test,
        history::History,
        read_test, summaries,
        watch::Preview,
        workers::{Capacity, Workers},
    },
};
use anyhow::Result;
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex, MutexGuard, mpsc},
    thread,
    time::{Duration, Instant},
};

pub(super) struct Job {
    pub row: Summary,
    pub history: History,
    pub preview: Option<Preview>,
    pub load: Option<Capacity>,
    pub listed: bool,
    pub previewed: bool,
}

impl Job {
    pub fn id(&self) -> JobId {
        JobId(self.row.kind(), self.row.id)
    }
}

pub(super) struct Inspection {
    pub id: JobId,
    pub test: Option<Test>,
    pub history: History,
    pub error: Option<String>,
}

#[derive(Default)]
pub(super) struct State {
    pub username: String,
    pub jobs: Vec<Job>,
    pub inspection: Option<Inspection>,
    pub notices: VecDeque<Notice>,
    pub updated: Option<Instant>,
    pub changed: bool,
    pub error: Option<String>,
    pub login_required: bool,
    // An index entry disappearing is a reason to check, not a result.
    pending: HashSet<JobId>,
    // A just-finished inspection may precede the next successful index read.
    finished: HashSet<JobId>,
}

impl State {
    pub fn status(&self) -> &'static str {
        if self.login_required {
            "Login required"
        } else if self.error.is_some() {
            "Offline"
        } else if self.updated.is_some() {
            "Connected"
        } else {
            "Connecting"
        }
    }

    pub fn job(&self, id: JobId) -> Option<&Job> {
        self.jobs.iter().find(|j| j.id() == id)
    }

    pub fn close(&mut self) {
        self.inspection = None;
        self.jobs.retain(|j| j.listed);
    }

    fn inspecting(&self) -> Option<JobId> {
        self.inspection.as_ref().map(|i| i.id)
    }

    pub(super) fn observe(&mut self, rows: Vec<Summary>, now: Instant) {
        self.changed = true;
        self.updated = Some(now);
        self.error = None;
        self.login_required = false;
        let inspected = self.inspecting();
        let mut old: HashMap<_, _> = self.jobs.drain(..).map(|j| (j.id(), j)).collect();
        let mut still_finished = HashSet::new();
        for row in rows {
            let id = JobId(row.kind(), row.id);
            if self.finished.contains(&id) {
                still_finished.insert(id);
                continue;
            }
            self.pending.remove(&id);
            let mut job = if let Some(mut job) = old.remove(&id) {
                job.row = row;
                job.listed = true;
                job
            } else {
                Job {
                    row,
                    history: History::session(),
                    preview: None,
                    previewed: false,
                    load: None,
                    listed: true,
                }
            };
            job.history.observe_row(&job.row, now);
            self.jobs.push(job);
        }
        for (id, mut job) in old {
            if job.listed && job.row.author == self.username && !self.finished.contains(&id) {
                self.pending.insert(id);
            }
            if Some(id) == inspected {
                job.listed = false;
                self.jobs.push(job);
            }
        }
        self.finished = still_finished;
    }

    fn needs_detail(&self) -> Option<JobId> {
        self.inspection.as_ref().and_then(|i| {
            (!i.test.as_ref().is_some_and(|t| t.finished || t.deleted)).then_some(i.id)
        })
    }

    pub(super) fn detail(&mut self, id: JobId, result: Result<Test>, now: Instant) {
        self.changed = true;
        let inspecting = self.needs_detail() == Some(id);
        if !inspecting && !self.pending.contains(&id) {
            return;
        }
        let t = match result {
            Ok(t) => t,
            Err(e) => {
                if !api::temporary_read_failure(&e) {
                    self.pending.remove(&id);
                }
                if let Some(i) = self.inspection.as_mut().filter(|i| i.id == id) {
                    i.error = Some(format!("{e:#}"));
                }
                return;
            }
        };
        if t.finished || t.deleted {
            self.pending.remove(&id);
            let previously_live = self.job(id).is_some()
                || self
                    .inspection
                    .as_ref()
                    .is_some_and(|i| i.id == id && i.test.is_some());
            if self.finished.insert(id)
                && (previously_live && inspecting || !inspecting && t.author == self.username)
            {
                self.notices.push_back(Notice::result(&t));
            }
            if let Some(job) = self.jobs.iter_mut().find(|j| j.id() == id) {
                job.listed = false;
                job.load = None;
                if job.history.points.back().is_none_or(|p| p.games != t.games) {
                    job.history.observe_test(&t, now);
                }
            }
        }
        if let Some(i) = self.inspection.as_mut().filter(|i| i.id == id) {
            if !self.jobs.iter().any(|j| j.id() == id) {
                i.history.observe_test(&t, now);
            }
            i.error = None;
            i.test = Some(t);
        }
    }

    pub(super) fn failed(&mut self, error: &anyhow::Error) {
        self.changed = true;
        self.error = Some(format!("{error:#}"));
        self.login_required = api::login_required(error);
    }
}

enum Request {
    Refresh(Duration),
    Inspect(JobId),
    Preview(JobId),
}

pub(super) struct Feed {
    data: Arc<Mutex<State>>,
    signal: mpsc::Sender<Request>,
}

pub(super) type Feeds = BTreeMap<String, Feed>;
pub(super) type Snapshot<'a> = BTreeMap<&'a str, MutexGuard<'a, State>>;

pub(super) fn snapshot(feeds: &Feeds) -> Snapshot<'_> {
    feeds
        .iter()
        .map(|(name, feed)| (name.as_str(), feed.state()))
        .collect()
}

pub(super) fn interval(cfg: &Config) -> Duration {
    Duration::from_secs(cfg.display.refresh_interval.get().into())
}

impl Feed {
    pub fn start(profile: &Profile, delay: Duration, use_env: bool, old: Option<Feed>) -> Self {
        let (signal, requests) = mpsc::channel();
        // Refreshing credentials for the same account keeps the session history.
        // A changed username must start with its own clean queue.
        let mut previous = old
            .filter(|reader| reader.state().username == profile.username)
            .map(|reader| std::mem::take(&mut *reader.state()))
            .unwrap_or_default();
        previous.username = profile.username.clone();
        previous.login_required = false;
        let data = Arc::new(Mutex::new(previous));
        let state = data.clone();
        let profile = profile.clone();
        thread::spawn(move || poll(&state, requests, profile, delay, use_env));
        Self { data, signal }
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.data.lock().unwrap()
    }

    pub fn refresh(&self, delay: Duration) {
        let _ = self.signal.send(Request::Refresh(delay));
    }

    pub fn inspect(&self, id: JobId) {
        self.state().inspection = Some(Inspection {
            id,
            test: None,
            error: None,
            history: History::session(),
        });
        let _ = self.signal.send(Request::Inspect(id));
    }

    pub fn preview(&self, id: JobId) {
        let _ = self.signal.send(Request::Preview(id));
    }
}

fn poll(
    data: &Mutex<State>,
    requests: mpsc::Receiver<Request>,
    profile: Profile,
    mut delay: Duration,
    use_env: bool,
) {
    let mut client = None;
    let mut next = Instant::now();
    loop {
        let wait = next.saturating_duration_since(Instant::now());
        let first = match requests.recv_timeout(wait) {
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Ok(r) => Some(r),
        };
        // Combine repeated refresh keys and superseded previews during slow I/O.
        let mut manual = false;
        let mut inspect = None;
        let mut preview = None;
        for request in first.into_iter().chain(requests.try_iter()) {
            match request {
                Request::Refresh(d) => {
                    delay = d;
                    manual = true;
                }
                Request::Inspect(id) => inspect = Some(id),
                Request::Preview(id) => preview = Some(id),
            }
        }
        if !manual && data.lock().unwrap().login_required {
            next = Instant::now() + delay;
            continue;
        }
        if client.is_none() {
            match Api::dashboard(&profile, use_env) {
                Ok(api) => client = Some(api),
                Err(err) => {
                    data.lock().unwrap().failed(&err);
                    next = Instant::now() + delay;
                    continue;
                }
            }
        }
        let api = client.as_mut().unwrap();
        if manual || Instant::now() >= next {
            let start = Instant::now();
            let result = refresh(api, data);
            next = (start + delay).max(Instant::now() + Duration::from_millis(100));
            if let Err(e) = result {
                data.lock().unwrap().failed(&e);
                client = None;
                continue;
            }
        } else if let Some(id) = inspect
            && data.lock().unwrap().needs_detail() == Some(id)
        {
            let result = read_test(api, id.0, id.1, None);
            data.lock().unwrap().detail(id, result, Instant::now());
        }
        if let Some(id) = preview
            && data.lock().unwrap().job(id).is_some_and(|j| !j.previewed)
        {
            let preview = read_test(api, id.0, id.1, None)
                .ok()
                .as_ref()
                .map(Preview::from);
            let mut state = data.lock().unwrap();
            if let Some(job) = state.jobs.iter_mut().find(|j| j.id() == id) {
                job.preview = preview;
                job.previewed = true;
                state.changed = true;
            }
        }
    }
}

fn refresh(api: &mut Api, data: &Mutex<State>) -> Result<()> {
    let page = api.index()?;
    let mut rows = summaries(&page, Kind::Test, None)?;
    rows.extend(summaries(&page, Kind::DataGen, None)?);
    let running = rows.iter().any(|row| row.state == "Running");
    let (inspected, pending) = {
        let mut state = data.lock().unwrap();
        state.observe(rows, Instant::now());
        (state.needs_detail(), state.pending.clone())
    };

    if let Some(id) = inspected {
        let result = read_test(api, id.0, id.1, None);
        data.lock().unwrap().detail(id, result, Instant::now());
    }
    if running {
        let directory = api.workers().ok();
        let loads = |kind| {
            directory
                .as_ref()
                .and_then(|d| Workers::parse(d, kind).ok())
        };
        let tests = loads(Kind::Test);
        let datagens = loads(Kind::DataGen);
        let mut state = data.lock().unwrap();
        state.changed = true;
        for job in &mut state.jobs {
            let workers = match job.row.kind() {
                Kind::Test => &tests,
                Kind::DataGen => &datagens,
            };
            job.load = workers
                .as_ref()
                .filter(|_| job.listed)
                .map(|w| w.for_test(job.row.id));
        }
    }
    for id in pending.into_iter().filter(|&id| Some(id) != inspected) {
        let result = read_test(api, id.0, id.1, None);
        data.lock().unwrap().detail(id, result, Instant::now());
    }
    Ok(())
}
