mod api;
mod cli;
mod config;
mod create;
mod download;
mod git;
mod server;
mod shashin;
mod status;
mod ui;

use anyhow::{Result, ensure};
use clap::{CommandFactory, Parser};
use cli::{Cli, Command, DataGenCommand, Kind};
use config::{Color, Config};
use std::{
    env,
    io::{self, IsTerminal},
    process::ExitCode,
};

#[derive(Clone, Copy)]
struct Mode {
    interactive: bool,
    headless: bool,
    color: bool,
}

impl Mode {
    fn authorize_write(self) -> Result<()> {
        ensure!(
            self.interactive || self.headless,
            "A terminal is required for confirmation. Use --headless to explicitly allow unattended changes"
        );
        Ok(())
    }
}

// Terminal output can contain untrusted branch names, server data or commit messages.
fn plain(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn run() -> Result<()> {
    let args = Cli::parse();
    if matches!(args.command, Some(Command::Config { path: true })) {
        println!("{}", config::path()?.display());
        return Ok(());
    }
    let mut cfg = Config::load()?;
    let headless = args.headless || cfg.headless;
    let terminal = io::stdout().is_terminal() && env::var("TERM").as_deref() != Ok("dumb");
    let mode = Mode {
        interactive: !headless && terminal && io::stdin().is_terminal(),
        headless,
        color: !headless
            && terminal
            && cfg.display.color == Color::Auto
            && env::var_os("NO_COLOR").is_none(),
    };
    let Some(command) = args.command else {
        if !mode.interactive {
            Cli::command().error(clap::error::ErrorKind::MissingSubcommand,
                "An interactive terminal is required to open the manager. Specify a command or use --help").exit();
        }
        return status::manager::run(cfg, mode, args.server);
    };
    match command {
        Command::Shashin => shashin::print(mode.color),
        Command::Server(cmd) => server::run(cmd, &mut cfg, mode),
        Command::Config { .. } => ui::configure(&mut cfg, mode),
        cmd => {
            let (name, profile) = cfg.select(args.server.as_deref())?;
            if let Some(default) = &cfg.default_server
                && name != default
            {
                eprintln!("warning: server '{name}' (CLI) overrides '{default}' (global config)");
            }
            let kind = if matches!(cmd, Command::Datagen(_)) {
                Kind::DataGen
            } else {
                Kind::Test
            };
            let interactive = mode.interactive
                && !matches!(&cmd, Command::Status(s) | Command::Datagen(DataGenCommand::Status(s)) if s.json);
            let mut api = api::Api::new(profile, interactive)?;
            match cmd {
                Command::Presets { engine, name }
                | Command::Datagen(DataGenCommand::Presets { engine, name }) => {
                    create::presets(&mut api, &cfg, mode, kind, engine, name)
                }
                Command::New(new) => create::run(&mut api, &cfg, name, mode, kind, *new),
                Command::Datagen(DataGenCommand::New(new)) => {
                    create::run(&mut api, &cfg, name, mode, kind, *new)
                }
                Command::Status(options) | Command::Datagen(DataGenCommand::Status(options)) => {
                    status::run(
                        api,
                        name,
                        profile,
                        mode,
                        kind,
                        options,
                        cfg.display.refresh_interval,
                    )
                }
                Command::Stop { id } | Command::Datagen(DataGenCommand::Stop { id }) => {
                    status::stop(&mut api, name, mode, kind, id.get())
                }
                Command::Datagen(DataGenCommand::Download { id, output }) => {
                    download::run(&mut api, id.get(), output)
                }
                _ => unreachable!(),
            }
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {}", plain(&format!("{error:#}")));
            ExitCode::FAILURE
        }
    }
}
