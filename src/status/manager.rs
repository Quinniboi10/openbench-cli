//! Interactive entry point. Each profile's reader owns its HTTP session and
//! lifetime. Filtering and navigation only affect what the terminal displays.
mod actions;
mod feed;
mod layout;
mod render;

use super::{Kind, Test, signed, state_tone, view, watch::Graph};
use crate::{
    Mode,
    config::Config,
    ui::{self, Screen},
};
use anyhow::{Result, ensure};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use feed::{Feed, Feeds, Snapshot, interval, snapshot};
use ratatui::style::Color;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct JobId(Kind, u64);

#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    server: String,
    job: JobId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Tests,
    DataGen,
    Presets,
    Servers,
    Settings,
}

impl Page {
    const ALL: [Self; 5] = [
        Self::Tests,
        Self::DataGen,
        Self::Presets,
        Self::Servers,
        Self::Settings,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Tests => "Tests",
            Self::DataGen => "DataGen",
            Self::Presets => "Presets",
            Self::Servers => "Servers",
            Self::Settings => "Settings",
        }
    }

    fn kind(self) -> Option<Kind> {
        match self {
            Self::Tests => Some(Kind::Test),
            Self::DataGen => Some(Kind::DataGen),
            _ => None,
        }
    }
}

struct Notice {
    title: String,
    lines: Vec<String>,
    tone: Color,
}

impl Notice {
    fn result(test: &Test) -> Self {
        let state = test.state();
        let mut score = format!("{} games", view::count(test.games));
        if test.is_datagen() {
            score = format!(
                "{} / {} games",
                view::count(test.games),
                view::count(test.max_games)
            );
        } else {
            score += &format!("   {} Elo", signed(test.elo()));
            if test.test_mode == "SPRT" {
                score += &format!("   {:+.2} LLR", test.currentllr);
            }
        }
        Self {
            title: format!(
                "{} #{} · {state}",
                if test.is_datagen() { "DataGen" } else { "Test" },
                test.id
            ),
            lines: vec![
                format!(
                    "{}   {} vs {}",
                    test.dev_engine, test.dev.name, test.base.name
                ),
                score,
            ],
            tone: state_tone(state),
        }
    }
}

enum Action {
    Quit,
    Filter,
    Inspect(Target),
    InspectId(Kind),
    Back,
    Refresh,
    Create(Kind, bool),
    Stop,
    Download(Option<Target>),
    Presets(Kind),
    Server(Option<String>),
    Preferences,
    Help,
}

enum Navigation {
    Focus,
    List,
    Previous,
    Next,
}

// A successful form POST redirects to the index without returning an ID.
// Only move the cursor when the next poll identifies one unambiguous new job.
struct Submitted {
    server: String,
    previous: std::collections::HashSet<u64>,
    job: crate::create::Submission,
    after: Instant,
}

struct Board {
    submitted: Option<Submitted>,
    page: Page,
    nav: bool,
    filter: Option<String>,
    mine: bool,
    cursor: usize,
    selected: Option<Target>,
    preview_due: Option<Instant>,
    inspecting: Option<Target>,
    graph: Option<Graph>,
    window: view::Window,
    details: bool,
    offset: (u16, u16),
    notice: Option<Notice>,
    status: Option<(String, Instant)>,
}

impl Board {
    fn new(filter: Option<String>) -> Self {
        Self {
            submitted: None,
            page: Page::Tests,
            nav: false,
            filter,
            mine: false,
            cursor: 0,
            selected: None,
            preview_due: None,
            inspecting: None,
            graph: None,
            window: view::Window::default(),
            details: false,
            offset: (0, 0),
            notice: None,
            status: None,
        }
    }

    fn message(&mut self, text: String) {
        self.status = Some((text, Instant::now() + Duration::from_secs(5)));
    }

    fn error(&mut self, error: anyhow::Error) {
        if error.to_string() != "Cancelled" {
            self.notice = Some(Notice {
                title: "OpenBench".into(),
                lines: vec![format!("{error:#}")],
                tone: ui::YELLOW,
            });
        }
    }

    fn visible(&self, server: &str, row: &super::Summary, username: &str) -> bool {
        self.filter.as_ref().is_none_or(|s| s == server) && (!self.mine || row.author == username)
    }

    fn entries<'a>(
        &self,
        servers: &'a Snapshot<'_>,
        kind: Kind,
        now: Instant,
    ) -> Vec<view::Entry<'a>> {
        let mut entries = Vec::new();
        for (&name, state) in servers {
            for job in &state.jobs {
                if job.listed
                    && job.row.kind() == kind
                    && self.visible(name, &job.row, &state.username)
                {
                    entries.push(view::Entry {
                        server: name,
                        row: &job.row,
                        history: &job.history,
                        preview: job.preview.as_ref(),
                        capacity: job.load,
                        flash: state
                            .updated
                            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(950)),
                        stale: state.error.is_some(),
                    });
                }
            }
        }
        entries.sort_by_key(|e| e.row.state == "Pending");
        entries
    }

    fn synchronize(&mut self, servers: &mut Snapshot<'_>, now: Instant) {
        if self.notice.is_none() {
            for (name, state) in servers.iter_mut() {
                if let Some(mut notice) = state.notices.pop_front() {
                    notice.title = format!("{name} · {}", notice.title);
                    self.notice = Some(notice);
                    break;
                }
            }
        }
        if let Some(key) = &self.inspecting {
            if let Some(test) = servers[key.server.as_str()]
                .inspection
                .as_ref()
                .and_then(|i| i.test.as_ref())
            {
                self.graph
                    .get_or_insert_with(|| Graph::first(&test.test_mode));
            }
            return;
        }
        let Some(kind) = self.page.kind() else { return };
        let rows = self.entries(servers, kind, now);
        if let Some(new) = &self.submitted
            && let Some(state) = servers.get(new.server.as_str())
            && state.updated.is_some_and(|at| at >= new.after)
        {
            let mut candidates = rows.iter().enumerate().filter(|(_, e)| {
                e.server == new.server
                    && e.row.author == state.username
                    && e.row.engine == new.job.engine
                    && e.row.name == new.job.dev
                    && !new.previous.contains(&e.row.id)
            });
            if let Some((i, _)) = candidates.next()
                && candidates.next().is_none()
            {
                self.cursor = i;
                self.selected = None;
            }
            self.submitted = None;
        }
        if let Some(last) = &self.selected
            && let Some(i) = rows
                .iter()
                .position(|r| last.server == r.server && last.job == JobId(kind, r.row.id))
        {
            self.cursor = i;
        }
        self.cursor = self.cursor.min(rows.len().saturating_sub(1));
        let target = rows.get(self.cursor).map(|r| Target {
            server: r.server.to_string(),
            job: JobId(kind, r.row.id),
        });
        if target != self.selected {
            self.selected = target;
            self.preview_due = Some(now + Duration::from_millis(250));
        }
    }

    fn choose_page(&mut self, page: Page) {
        self.page = page;
        self.cursor = 0;
        self.selected = None;
        self.preview_due = None;
    }

    fn key(&mut self, key: KeyEvent, servers: &Snapshot<'_>) -> Option<Action> {
        use KeyCode::*;
        if key.kind == KeyEventKind::Release {
            return None;
        }
        if key.code == Char('q')
            || (key.code == Char('c') && key.modifiers.contains(KeyModifiers::CONTROL))
        {
            return Some(Action::Quit);
        }
        if self.notice.is_some() {
            if matches!(key.code, Enter | Esc) {
                self.notice = None;
            }
            return None;
        }
        // User navigation always takes priority over post-submit selection.
        self.submitted = None;
        match key.code {
            Char('?') => return Some(Action::Help),
            Char('r') => return Some(Action::Refresh),
            _ => (),
        }
        if let Some(target) = &self.inspecting {
            let test = servers[target.server.as_str()]
                .inspection
                .as_ref()
                .and_then(|i| i.test.as_ref());
            match key.code {
                Esc => return Some(Action::Back),
                Char('d') => {
                    self.details = !self.details;
                    self.offset = (0, 0);
                }
                Char('g') if let (Some(t), Some(g)) = (test, self.graph) => {
                    self.graph = Some(g.next(&t.test_mode));
                    self.details = false;
                }
                Char('x') if test.is_some_and(|t| !t.finished && !t.deleted) => {
                    return Some(Action::Stop);
                }
                Char('a') if test.is_some_and(|t| t.is_datagen() && t.finished && !t.deleted) => {
                    return Some(Action::Download(Some(target.clone())));
                }
                Char('[' | ']') => self.window.zoom(key.code == Char(']')),
                Up if self.details => self.offset.0 = self.offset.0.saturating_sub(1),
                Down if self.details => self.offset.0 = self.offset.0.saturating_add(1),
                Left if self.details => self.offset.1 = self.offset.1.saturating_sub(4),
                Right if self.details => self.offset.1 = self.offset.1.saturating_add(4),
                _ => (),
            }
            return None;
        }
        if let Some(direction) = layout::navigate(key.code, self.nav, self.cursor == 0) {
            match direction {
                Navigation::Focus => self.nav = true,
                Navigation::List => self.nav = false,
                Navigation::Next | Navigation::Previous => {
                    let i = Page::ALL.iter().position(|p| *p == self.page).unwrap();
                    let n = Page::ALL.len();
                    let step = if matches!(direction, Navigation::Next) {
                        1
                    } else {
                        n - 1
                    };
                    self.choose_page(Page::ALL[(i + step) % n]);
                }
            }
            return None;
        }
        if key.code == Char('s') {
            return Some(Action::Filter);
        }
        if key.code == Char(',') {
            return Some(Action::Preferences);
        }
        let count = match self.page {
            Page::Tests | Page::DataGen => self
                .entries(servers, self.page.kind().unwrap(), Instant::now())
                .len(),
            Page::Servers => servers.len() + 1,
            Page::Presets => 2,
            Page::Settings => 1,
        };
        let last = count.saturating_sub(1);
        match key.code {
            Esc if !matches!(self.page, Page::Tests) => {
                self.choose_page(Page::Tests);
                self.nav = false;
            }
            Esc => return Some(Action::Quit),
            Up | Char('k') => self.cursor = self.cursor.saturating_sub(1),
            Down | Char('j') => self.cursor = (self.cursor + 1).min(last),
            Home => self.cursor = 0,
            End => self.cursor = last,
            PageDown => self.cursor = (self.cursor + 10).min(last),
            PageUp => self.cursor = self.cursor.saturating_sub(10),
            Enter => {
                return match self.page {
                    Page::Tests | Page::DataGen => self.selected.clone().map(Action::Inspect),
                    Page::Servers => Some(Action::Server(
                        servers.keys().nth(self.cursor).map(|s| s.to_string()),
                    )),
                    Page::Settings => Some(Action::Preferences),
                    Page::Presets => Some(Action::Presets(if self.cursor == 0 {
                        Kind::Test
                    } else {
                        Kind::DataGen
                    })),
                };
            }
            Char('n') if self.page == Page::Servers => return Some(Action::Server(None)),
            Char('n' | 'p') => {
                return self
                    .page
                    .kind()
                    .map(|kind| Action::Create(kind, key.code == Char('p')));
            }
            Char('i') => return self.page.kind().map(Action::InspectId),
            Char('a') if self.page == Page::DataGen => return Some(Action::Download(None)),
            Char('m') if self.page.kind().is_some() => {
                self.mine = !self.mine;
                self.cursor = 0;
                return None;
            }
            Char('[' | ']') => {
                self.window.zoom(key.code == Char(']'));
                return None;
            }
            _ => return None,
        }
        self.selected = None;
        None
    }
}

struct App {
    cfg: Config,
    mode: Mode,
    feeds: Feeds,
    env_profile: Option<String>,
    board: Board,
}

impl App {
    fn connect(&mut self, name: &str) {
        let profile = &self.cfg.servers[name];
        let feed = Feed::start(
            profile,
            interval(&self.cfg),
            self.env_profile.as_deref() == Some(name),
            self.feeds.remove(name),
        );
        self.feeds.insert(name.to_owned(), feed);
    }

    fn run(&mut self, screen: &mut Screen) -> Result<()> {
        let mut redraw = Instant::now();
        loop {
            let now = Instant::now();
            {
                let mut state = snapshot(&self.feeds);
                if now >= redraw || state.values().any(|s| s.changed) {
                    self.board.synchronize(&mut state, now);
                    for s in state.values_mut() {
                        s.changed = false;
                    }
                    screen.terminal.draw(|f| {
                        render::draw(f, &mut self.board, &state, &self.cfg, now, self.mode.color)
                    })?;
                    redraw = now + Duration::from_secs(1);
                }
            }
            if self.board.preview_due.is_some_and(|due| now >= due) {
                self.board.preview_due = None;
                if let Some(t) = &self.board.selected
                    && self.board.inspecting.is_none()
                {
                    self.feeds[&t.server].preview(t.job);
                }
            }
            if event::poll(Duration::from_millis(120))? {
                redraw = Instant::now();
                let Event::Key(key) = event::read()? else {
                    continue;
                };
                let action = self.board.key(key, &snapshot(&self.feeds));
                match action {
                    Some(Action::Quit) => break,
                    Some(action) => {
                        if let Err(e) = self.handle(screen, action) {
                            self.board.error(e);
                        }
                    }
                    None => (),
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn run(cfg: Config, mode: Mode, filter: Option<String>) -> Result<()> {
    if let Some(name) = &filter {
        ensure!(cfg.servers.contains_key(name), "Unknown server '{name}'");
    }
    let mut screen = Screen::open(mode)?;
    let env_profile = filter.clone().or_else(|| cfg.default_server.clone());
    let mut app = App {
        cfg,
        mode,
        env_profile,
        feeds: Feeds::new(),
        board: Board::new(filter),
    };
    for name in app.cfg.servers.keys().cloned().collect::<Vec<_>>() {
        app.connect(&name);
    }
    if app.feeds.is_empty() {
        app.board.choose_page(Page::Servers);
        match app.handle(&mut screen, Action::Server(None)) {
            Ok(()) if app.feeds.is_empty() => return Ok(()),
            Ok(()) => app.board.choose_page(Page::Tests),
            Err(e) => app.board.error(e),
        }
    }
    app.run(&mut screen)
}

#[cfg(test)]
mod tests;
