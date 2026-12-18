//! Modal interactions run on the terminal thread. None of these functions
//! holds a reader's lock while waiting for input, writing a file or doing I/O.
use super::*;
use crate::{api::Api, config, create, download, server};
use anyhow::{Context, ensure};

impl App {
    fn client(&self, name: &str) -> Result<Api> {
        Api::dashboard(
            &self.cfg.servers[name],
            self.env_profile.as_deref() == Some(name),
        )
    }

    fn pick(&self, screen: &mut Screen, filter: bool) -> Result<Option<String>> {
        ensure!(
            !self.cfg.servers.is_empty(),
            "Add a profile in Servers first"
        );
        let mut rows = Vec::new();
        if filter {
            rows.push(("All servers".into(), "Merged queue".into()));
        }
        for (name, profile) in &self.cfg.servers {
            let state = self.feeds[name].state();
            rows.push((
                name.clone(),
                format!("{}   · {}", profile.username, state.status()),
            ));
        }
        let current = self.board.filter.as_ref().or({
            if filter {
                None
            } else {
                self.cfg.default_server.as_ref()
            }
        });
        let start = current
            .and_then(|s| rows.iter().position(|(name, _)| name == s))
            .unwrap_or(0);
        let title = if filter {
            "Show server"
        } else {
            "Select server"
        };
        Ok(screen.menu(title, &rows, start, false)?.map(|i| {
            if filter && i == 0 {
                String::new()
            } else {
                rows[i].0.clone()
            }
        }))
    }

    fn server(&mut self, screen: &mut Screen, name: Option<String>) -> Result<()> {
        if let Some(name) = &name {
            let items = [
                ("Log in".into(), "Verify or update account".into()),
                ("Reconnect".into(), "Retry now".into()),
                ("Remove server".into(), "Forget this profile".into()),
            ];
            match screen.menu(name, &items, 0, false)? {
                Some(0) => (),
                Some(1) => {
                    self.feeds[name].refresh(interval(&self.cfg));
                    return Ok(());
                }
                Some(2) => {
                    let lines = [
                        format!("Forget {name} and its saved credentials?"),
                        "Workloads on the server will continue.".into(),
                    ];
                    if screen.confirm_yes("Remove profile", &lines)? {
                        server::remove(&mut self.cfg, name)?;
                        self.feeds.remove(name);
                        if self.board.filter.as_ref() == Some(name) {
                            self.board.filter = None;
                        }
                        if self.env_profile.as_ref() == Some(name) {
                            self.env_profile = None;
                        }
                        self.board.cursor = self.board.cursor.min(self.feeds.len());
                        self.board.message(format!("Removed {name}"));
                    }
                    return Ok(());
                }
                _ => return Ok(()),
            }
        }
        // Removing the original profile must never transfer its environment
        // password to a new server, even if the new profile reuses the name.
        let use_env = name.is_some() && name == self.env_profile;
        self.setup(screen, name.as_deref(), use_env)
    }

    pub(super) fn setup(
        &mut self,
        screen: &mut Screen,
        existing: Option<&str>,
        use_env: bool,
    ) -> Result<()> {
        if let Some(name) = server::setup(screen, &mut self.cfg, existing, use_env)? {
            if use_env {
                self.env_profile = Some(name.clone());
            }
            self.connect(&name);
            self.board.message(format!("Verified login on {name}"));
        }
        Ok(())
    }

    fn inspect(&mut self, target: Target) {
        self.feeds[&target.server].inspect(target.job);
        self.board.inspecting = Some(target);
        self.board.graph = None;
        self.board.details = false;
        self.board.offset = (0, 0);
        self.board.preview_due = None;
    }

    fn target(&self, screen: &mut Screen, kind: Kind) -> Result<Option<Target>> {
        let Some(server) = self.pick(screen, false)? else {
            return Ok(None);
        };
        let Some(text) = screen.edit(&format!("{} ID on {server}", kind.noun()), "")? else {
            return Ok(None);
        };
        let id = text
            .trim()
            .parse::<std::num::NonZeroU64>()
            .context("Enter a positive workload ID")?;
        Ok(Some(Target {
            server,
            job: JobId(kind, id.get()),
        }))
    }

    fn stop(&mut self, screen: &mut Screen) -> Result<()> {
        let target = self
            .board
            .inspecting
            .as_ref()
            .context("Select a workload")?;
        let name = &target.server;
        let JobId(kind, id) = target.job;
        let lines = {
            let state = self.feeds[name].state();
            let test = state
                .inspection
                .as_ref()
                .and_then(|i| i.test.as_ref())
                .context("Waiting for server")?;
            ensure!(!test.deleted && !test.finished, "Workload already finished");
            vec![
                format!("Server       {name}"),
                format!("Workload     #{}   {}", id, test.dev_engine),
                format!("Branches     {} vs {}", test.dev.name, test.base.name),
                String::new(),
                "Running games will stop. Results will be preserved.".into(),
            ]
        };
        if screen.confirm_yes(&format!("Stop {}?", kind.noun()), &lines)? {
            screen.progress(&format!("Stopping {name} #{id}…"))?;
            let mut api = self.client(name)?;
            // The workload may have finished while the prompt was open.
            crate::status::stoppable(&mut api, kind, id)?;
            api.require_login()?;
            api.stop(kind, id)?;
            self.feeds[name].refresh(interval(&self.cfg));
            self.board
                .message(format!("Stopped {name} #{id} · results preserved"));
        }
        Ok(())
    }

    fn download(&mut self, screen: &mut Screen, target: Option<Target>) -> Result<()> {
        let target = match target {
            Some(t) => t,
            None => {
                let Some(t) = self.target(screen, Kind::DataGen)? else {
                    return Ok(());
                };
                t
            }
        };
        let id = target.job.1;
        let Some(output) = screen.edit("Save PGN archive", &format!("{id}.pgn.tar"))? else {
            return Ok(());
        };
        ensure!(!output.trim().is_empty(), "Enter an output file");
        screen.progress(&format!("Downloading {} #{id}…", target.server))?;
        let result = download::save(&mut self.client(&target.server)?, id, Some(output.into()))?;
        self.board.message(result);
        Ok(())
    }

    pub(super) fn handle(&mut self, screen: &mut Screen, action: Action) -> Result<()> {
        match action {
            Action::Quit => unreachable!(),
            Action::Help => {
                self.board.notice = Some(Notice {
                    title: "Keyboard shortcuts".into(),
                    tone: ui::BLUE,
                    lines: vec![
                        "← / →             Focus sidebar / return to page".into(),
                        "↑ ↓ / k j         Select a page or row".into(),
                        "Tab / Shift+Tab   Switch pages".into(),
                        "Enter / Esc       Inspect or go back".into(),
                        "s / m             Server filter / mine".into(),
                        "n / p             New / dry run".into(),
                        "i / a             Inspect ID / save games".into(),
                        "g / d             Graph / details".into(),
                        "[ ]               Zoom out / in".into(),
                        "x                 Stop with confirmation".into(),
                        "r / ,             Refresh / preferences".into(),
                        "q                 Quit and leave jobs running".into(),
                    ],
                });
            }
            Action::Back => {
                if let Some(t) = self.board.inspecting.take() {
                    self.feeds[&t.server].state().close();
                }
                self.board.preview_due = Some(Instant::now());
            }
            Action::Refresh => {
                for feed in self.feeds.values() {
                    feed.refresh(interval(&self.cfg));
                }
            }
            Action::Filter => {
                if let Some(name) = self.pick(screen, true)? {
                    self.board.filter = (!name.is_empty()).then_some(name);
                    self.board.cursor = 0;
                    self.board.selected = None;
                }
            }
            Action::Inspect(t) => self.inspect(t),
            Action::InspectId(kind) => {
                if let Some(t) = self.target(screen, kind)? {
                    self.inspect(t);
                }
            }
            Action::Server(name) => self.server(screen, name)?,
            Action::Preferences => {
                let mut edited = self.cfg.clone();
                if ui::preferences(&mut edited, screen)? {
                    self.cfg = edited;
                    self.mode.color = self.cfg.display.color == config::Color::Auto
                        && std::env::var_os("NO_COLOR").is_none();
                    screen.set_color(self.mode.color);
                    for feed in self.feeds.values() {
                        feed.refresh(interval(&self.cfg));
                    }
                    self.board.message("Saved preferences".into());
                }
            }
            Action::Presets(kind) => {
                if let Some(name) = self.pick(screen, false)? {
                    create::manager::browse(
                        screen,
                        &mut self.client(&name)?,
                        &self.cfg,
                        &self.cfg.servers[&name],
                        kind,
                    )?;
                }
            }
            Action::Create(kind, dry_run) => {
                let Some(name) = self.pick(screen, false)? else {
                    return Ok(());
                };
                let previous = self.feeds[&name]
                    .state()
                    .jobs
                    .iter()
                    .filter(|j| j.row.kind() == kind)
                    .map(|j| j.row.id)
                    .collect();
                let mut api = self.client(&name)?;
                if let Some(submitted) = create::manager::start(
                    screen, &mut api, &self.cfg, &name, self.mode, kind, dry_run,
                )? {
                    if self.board.filter.is_some() {
                        self.board.filter = Some(name.clone());
                    }
                    self.board.message(format!(
                        "Submitted {} on {name} · {} / {}",
                        kind.noun(),
                        submitted.engine,
                        submitted.dev
                    ));
                    self.board.submitted = Some(Submitted {
                        server: name.clone(),
                        previous,
                        job: submitted,
                        after: Instant::now(),
                    });
                    self.feeds[&name].refresh(interval(&self.cfg));
                }
            }
            Action::Stop => self.stop(screen)?,
            Action::Download(target) => self.download(screen, target)?,
        }
        Ok(())
    }
}
