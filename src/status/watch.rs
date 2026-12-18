//! Read-only terminal watch. At most one request is in flight. The UI thread
//! owns the terminal and the worker owns the authenticated HTTP client.
use super::{
    Api, Kind, Mode, Status, Summary, Test,
    history::{History, observe_rows},
    read_test, summaries, ui, view,
    workers::{Capacity, Workers},
};
use anyhow::{Context, Result};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::{
    collections::HashMap,
    sync::mpsc::{self, TryRecvError},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Graph {
    Llr,
    Elo,
    Rate,
    Results,
    Hourly,
    Generated,
}

impl Graph {
    pub(super) fn first(mode: &str) -> Self {
        match mode {
            "SPRT" => Self::Llr,
            "DATAGEN" => Self::Hourly,
            _ => Self::Elo,
        }
    }

    pub(super) fn next(self, mode: &str) -> Self {
        match self {
            Self::Llr => Self::Elo,
            Self::Elo => Self::Rate,
            Self::Rate => Self::Results,
            Self::Results => Self::first(mode),
            Self::Hourly => Self::Generated,
            Self::Generated => Self::Hourly,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Request {
    List,
    Inspect(u64),
    Preview(u64),
    Workers,
}

enum Snapshot {
    List(Vec<Summary>),
    Test(Box<Test>),
    Workers(Workers),
}

impl Request {
    fn fetch(self, api: &mut Api, kind: Kind, owner: Option<&str>) -> Result<Snapshot> {
        match self {
            Self::List => Ok(Snapshot::List(summaries(&api.index()?, kind, None)?)),
            Self::Workers => Ok(Snapshot::Workers(Workers::parse(&api.workers()?, kind)?)),
            Self::Inspect(id) | Self::Preview(id) => {
                Ok(Snapshot::Test(Box::new(read_test(api, kind, id, owner)?)))
            }
        }
    }
}

// Only immutable settings are cached. The index supplies the current scores.
pub(super) struct Preview {
    pub base: String,
    pub info: String,
    pub tc: String,
    pub bounds: (f64, f64),
    pub max_games: u64,
}

impl From<&Test> for Preview {
    fn from(test: &Test) -> Self {
        Self {
            base: test.base.name.clone(),
            info: test.info.clone(),
            tc: test.dev_time_control.clone(),
            bounds: (test.lowerllr, test.upperllr),
            max_games: test.max_games,
        }
    }
}

pub(super) struct Watch<'a> {
    pub name: &'a str,
    pub kind: Kind,
    username: &'a str,
    pub mine: bool,
    pub direct: bool,
    rows: Vec<Summary>,
    pub cursor: usize,
    pub histories: HashMap<u64, History>,
    workers: Option<Workers>,
    workers_due: bool,
    pub previews: HashMap<u64, Option<Preview>>,
    pub test: Option<Box<Test>>,
    pub graph: Graph,
    pub details: bool,
    pub offset: (u16, u16),
    pub last_update: Instant,
    last_list: Instant,
    pub next: Instant,
    pub error: Option<String>,
    pub busy: bool,
    target: Request,
    preview_after: Instant,
}

impl<'a> Watch<'a> {
    fn new(name: &'a str, username: &'a str, kind: Kind, options: &Status, now: Instant) -> Self {
        let target = options
            .id
            .map_or(Request::List, |id| Request::Inspect(id.get()));
        Self {
            name,
            kind,
            username,
            mine: options.mine,
            direct: options.id.is_some(),
            rows: Vec::new(),
            cursor: 0,
            histories: HashMap::new(),
            workers: None,
            workers_due: false,
            previews: HashMap::new(),
            test: None,
            graph: Graph::Llr,
            details: false,
            offset: (0, 0),
            last_update: now,
            last_list: now,
            next: now,
            error: None,
            busy: false,
            target,
            preview_after: now,
        }
    }

    pub fn visible(&self) -> Vec<&Summary> {
        self.rows
            .iter()
            .filter(|row| !self.mine || row.author == self.username)
            .collect()
    }

    pub fn capacity(&self, id: u64) -> Option<Capacity> {
        self.workers.as_ref().map(|workers| workers.for_test(id))
    }

    fn selected(&self) -> Option<u64> {
        self.visible().get(self.cursor).map(|t| t.id)
    }

    fn reselect(&mut self, id: Option<u64>) {
        let rows = self.visible();
        self.cursor = rows
            .iter()
            .position(|row| Some(row.id) == id)
            .unwrap_or_else(|| self.cursor.min(rows.len().saturating_sub(1)));
    }

    pub fn finished(&self) -> bool {
        self.test
            .as_ref()
            .is_some_and(|test| test.finished || test.deleted)
    }

    fn update(&mut self, snapshot: Snapshot, now: Instant, delay: Duration) {
        match snapshot {
            Snapshot::Workers(workers) => {
                self.workers = Some(workers);
                self.workers_due = false;
                return;
            }
            Snapshot::List(mut rows) => {
                self.workers_due = rows.iter().any(|row| row.state == "Running");
                self.last_list = now;
                let selected = self.selected();
                rows.sort_by_key(|row| row.state == "Pending");
                let ids = observe_rows(&mut self.histories, &rows, now);
                self.previews.retain(|id, _| ids.contains(id));
                self.rows = rows;
                self.reselect(selected);
                if self.selected() != selected {
                    self.preview_after = now + Duration::from_millis(350);
                }
            }
            Snapshot::Test(test) => {
                self.workers_due = test.state() == "Running";
                if self.test.is_none() {
                    self.graph = Graph::first(&test.test_mode);
                    self.offset = (0, 0);
                    self.details = false;
                }
                self.histories
                    .entry(test.id)
                    .or_default()
                    .observe_test(&test, now);
                self.previews.insert(test.id, Some(Preview::from(&*test)));
                self.test = Some(test);
            }
        }
        self.last_update = now;
        self.next = now + delay;
        self.error = None;
    }

    fn request(&self, now: Instant) -> Option<Request> {
        if self.busy || self.finished() {
            return None;
        }
        if now >= self.next {
            return Some(self.target);
        }
        if self.workers_due {
            return Some(Request::Workers);
        }
        // Do not issue requests for every row or every keypress. Fetch the
        // selected test's settings just once after the cursor settles.
        if self.target == Request::List && now >= self.preview_after {
            let id = self.selected()?;
            if !self.previews.contains_key(&id) {
                return Some(Request::Preview(id));
            }
        }
        None
    }

    // Wake for a visible change or a due request. Keyboard input and terminal
    // resizes wake event::poll immediately, even between slow server polls.
    fn tick(&self, now: Instant) -> Duration {
        if self.busy {
            return Duration::from_millis(85);
        }
        let age = now.duration_since(self.last_update);
        let mut due = self.last_update + Duration::from_secs(age.as_secs() + 1);
        if !self.finished() {
            due = due.min(self.next);
        }
        if self.target == Request::List && self.preview_after > now {
            due = due.min(self.preview_after);
        }
        due.saturating_duration_since(Instant::now())
    }

    fn receive(
        &mut self,
        request: Request,
        reply: Result<Snapshot>,
        now: Instant,
        delay: Duration,
    ) -> Result<()> {
        self.busy = false;
        if request == Request::Workers {
            // Optional telemetry must not interrupt test polling, advance the
            // history clock, or leave stale figures after a failed read.
            match reply {
                Ok(snapshot) => self.update(snapshot, now, delay),
                Err(_) => {
                    self.workers_due = false;
                    self.workers = None;
                }
            }
        } else if let Request::Preview(id) = request {
            let preview = match reply {
                Ok(Snapshot::Test(test)) => Some(Preview::from(&*test)),
                _ => None, // The index remains usable on servers with a private API.
            };
            self.previews.insert(id, preview);
        } else if request == self.target {
            match reply {
                Ok(snapshot) => self.update(snapshot, now, delay),
                Err(err) if !self.direct && self.test.is_none() && request != Request::List => {
                    self.target = Request::List;
                    self.next = now + delay;
                    self.error = Some(format!("Cannot inspect {} · {err}", self.kind.noun()));
                }
                Err(err) if crate::api::temporary_read_failure(&err) => {
                    self.next = now + delay;
                    self.error = Some(format!("Refresh failed · {err}"));
                }
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    // Return false to leave the watch. There are deliberately no write actions.
    fn key(&mut self, key: KeyEvent, now: Instant) -> bool {
        if key.kind == KeyEventKind::Release {
            return true;
        }
        match key.code {
            KeyCode::Char('q') => return false,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return false,
            KeyCode::Esc if self.direct || self.target == Request::List => return false,
            KeyCode::Esc => {
                self.target = Request::List;
                self.test = None;
                self.last_update = self.last_list;
                self.error = None;
                self.next = now;
            }
            KeyCode::Char('r') => self.next = now,
            code if self.test.is_some() => {
                let test = self.test.as_ref().unwrap();
                match code {
                    KeyCode::Char('g') if test.state() != "Pending" => {
                        self.graph = self.graph.next(&test.test_mode);
                        self.details = false;
                    }
                    KeyCode::Char('d') => {
                        self.details = !self.details;
                        self.offset = (0, 0);
                    }
                    KeyCode::Down if self.details => {
                        self.offset.0 = self.offset.0.saturating_add(1)
                    }
                    KeyCode::Up if self.details => self.offset.0 = self.offset.0.saturating_sub(1),
                    KeyCode::Right if self.details => {
                        self.offset.1 = self.offset.1.saturating_add(4)
                    }
                    KeyCode::Left if self.details => {
                        self.offset.1 = self.offset.1.saturating_sub(4)
                    }
                    _ => (),
                }
            }
            code if self.target == Request::List => {
                let last = self.visible().len().saturating_sub(1);
                match code {
                    KeyCode::Down | KeyCode::Char('j') => self.cursor = (self.cursor + 1).min(last),
                    KeyCode::Up | KeyCode::Char('k') => self.cursor = self.cursor.saturating_sub(1),
                    KeyCode::Home => self.cursor = 0,
                    KeyCode::End => self.cursor = last,
                    KeyCode::PageDown => self.cursor = (self.cursor + 10).min(last),
                    KeyCode::PageUp => self.cursor = self.cursor.saturating_sub(10),
                    KeyCode::Char('m') => {
                        let selected = self.selected();
                        self.mine = !self.mine;
                        self.reselect(selected);
                    }
                    KeyCode::Enter => {
                        if let Some(id) = self.selected() {
                            self.target = Request::Inspect(id);
                            self.next = now;
                        }
                    }
                    _ => return true,
                }
                self.preview_after = now + Duration::from_millis(350);
            }
            _ => (),
        }
        true
    }
}

pub(super) fn run(
    mut api: Api,
    name: &str,
    username: &str,
    mode: Mode,
    kind: Kind,
    options: Status,
    delay: Duration,
) -> Result<()> {
    let mut watch = Watch::new(name, username, kind, &options, Instant::now());
    // Resolve credentials and fail invalid requests before entering raw mode.
    let first = watch
        .target
        .fetch(&mut api, kind, options.mine.then_some(username))?;
    watch.update(first, Instant::now(), delay);
    if let Some(test) = watch.test.as_ref().filter(|_| watch.finished()) {
        view::print_test(name, test, mode.color);
        return Ok(());
    }

    api.disable_prompts();
    let (requests, work) = mpsc::channel::<Request>();
    let (replies, results) = mpsc::channel();
    let owner = (options.mine && watch.direct).then(|| username.to_owned());
    thread::spawn(move || {
        for request in work {
            let result = request.fetch(&mut api, kind, owner.as_deref());
            if replies.send((request, result)).is_err() {
                break;
            }
        }
    });

    let mut screen = ui::Screen::open(mode)?;
    loop {
        let now = Instant::now();
        match results.try_recv() {
            Ok((request, reply)) => watch.receive(request, reply, now, delay)?,
            Err(TryRecvError::Disconnected) => anyhow::bail!("Watch worker stopped"),
            Err(TryRecvError::Empty) => (),
        }
        if watch.direct && watch.finished() {
            drop(screen);
            view::print_test(name, watch.test.as_ref().unwrap(), mode.color);
            return Ok(());
        }
        if let Some(request) = watch.request(now) {
            requests.send(request).context("Watch worker stopped")?;
            watch.busy = true;
        }
        screen
            .terminal
            .draw(|frame| view::draw(frame, &mut watch, now, mode.color))?;
        if event::poll(watch.tick(now))?
            && let Event::Key(key) = event::read()?
            && !watch.key(key, Instant::now())
        {
            return Ok(());
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
