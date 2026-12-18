use clap::{Args, Parser, Subcommand};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Test,
    DataGen,
}

impl Kind {
    pub fn path(self) -> &'static str {
        match self {
            Self::Test => "test",
            Self::DataGen => "datagen",
        }
    }

    pub fn noun(self) -> &'static str {
        match self {
            Self::Test => "test",
            Self::DataGen => "DataGen",
        }
    }
}

#[derive(Parser)]
#[command(
    name = "openbench",
    version,
    about,
    disable_help_subcommand = true,
    after_help = "Run openbench without a command in a terminal to manage all servers."
)]
pub struct Cli {
    /// Use a named server instead of the default
    #[arg(long, global = true, value_name = "NAME")]
    pub server: Option<String>,
    /// Disable all prompts and allow fully specified writes without review
    #[arg(long, global = true)]
    pub headless: bool,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand)]
pub enum Command {
    /// Manage OpenBench profiles and verify login credentials
    #[command(subcommand)]
    Server(ServerCommand),
    /// Edit user preferences in the terminal
    Config {
        /// Print the path to the centralized TOML file
        #[arg(long)]
        path: bool,
    },
    /// List server test presets or show one preset's settings
    Presets {
        /// Discover the engine from Git when omitted
        #[arg(long)]
        engine: Option<String>,
        name: Option<String>,
    },
    /// Review and submit an SPRT test
    New(Box<New<Sprt>>),
    /// Show pending and active tests or inspect one test by ID
    Status(Status),
    /// Stop a test without deleting its results
    Stop { id: std::num::NonZeroU64 },
    /// Generate self-play games and download PGN archives
    #[command(subcommand)]
    Datagen(DataGenCommand),
    /// Print Absolute Shashin in the terminal
    #[command(hide = true)]
    Shashin,
}

#[derive(Subcommand)]
pub enum DataGenCommand {
    /// List DataGen presets or show one preset's settings
    Presets {
        /// Discover the engine from Git when omitted
        #[arg(long)]
        engine: Option<String>,
        name: Option<String>,
    },
    /// Review and submit a DataGen using an engine with genfens support
    New(Box<New<DataGen>>),
    /// Show pending and active DataGens or inspect one by ID
    Status(Status),
    /// Stop a DataGen and keep its games
    Stop { id: std::num::NonZeroU64 },
    /// Save a finished DataGen's PGN archive without overwriting existing files
    Download {
        id: std::num::NonZeroU64,
        /// Destination file (default: <ID>.pgn.tar)
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
pub enum ServerCommand {
    /// Validate and save a new profile. The first becomes the default
    Add {
        name: String,
        url: String,
        #[arg(long)]
        username: Option<String>,
    },
    /// Verify or update credentials for an existing profile
    Login {
        name: String,
        #[arg(long)]
        username: Option<String>,
    },
    /// List configured profiles
    List,
    /// Forget a profile and its unshared keyring entry
    Remove { name: String },
}

#[derive(Args)]
pub struct Status {
    /// Inspect a workload by ID, including a finished one
    pub id: Option<std::num::NonZeroU64>,
    /// Only show workloads by the selected profile's OpenBench username
    #[arg(long)]
    pub mine: bool,
    /// Open a live dashboard, watch one ID to completion, or stream updates with --json
    ///
    /// Use arrows to select, Enter to inspect and Esc to go back.
    /// Press m for your workloads, g to change graphs, d for details, r to refresh or q to quit.
    /// Outside an interactive terminal, watching requires --json.
    #[arg(long)]
    pub watch: bool,
    /// Emit JSON (one complete value per update when watching)
    #[arg(long)]
    pub json: bool,
    /// Seconds between updates
    #[arg(long, requires = "watch")]
    pub interval: Option<std::num::NonZeroU32>,
}

#[derive(Args)]
pub struct New<T: Args + Default> {
    /// Resolve and validate inputs, without submitting or changing preferences
    #[arg(long)]
    pub dry_run: bool,
    /// Read optional experiment settings from this TOML file
    #[arg(long, value_name = "FILE")]
    pub config: Option<PathBuf>,
    #[command(flatten)]
    pub settings: Settings<T>,
}

// The experiment file and command line intentionally use the same vocabulary.
#[derive(Args, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings<T: Args + Default> {
    /// Registered engine name (default: discover from Git)
    #[arg(long)]
    pub engine: Option<String>,
    /// Select a server preset
    #[arg(long)]
    pub preset: Option<String>,
    /// Development branch or revision (default: current checkout)
    #[arg(long)]
    pub dev: Option<String>,
    /// Base revision (default: remote HEAD for tests, development revision for DataGen)
    #[arg(long)]
    pub base: Option<String>,
    /// Development network name, or an empty string for none
    #[arg(long)]
    pub dev_net: Option<String>,
    /// Base network name, or an empty string for none
    #[arg(long)]
    pub base_net: Option<String>,
    /// Override the node count from the development commit
    #[arg(long)]
    pub dev_bench: Option<u64>,
    /// Override the node count from the base commit
    #[arg(long)]
    pub base_bench: Option<u64>,
    /// Description (default: development subject without bench)
    #[arg(long)]
    pub description: Option<String>,
    /// Set both time controls, e.g. 8.0+0.08 or N=5000
    #[arg(long)]
    pub tc: Option<String>,
    #[arg(long)]
    pub dev_tc: Option<String>,
    #[arg(long)]
    pub base_tc: Option<String>,
    /// Set both option strings, including Threads and Hash
    #[arg(long)]
    pub options: Option<String>,
    #[arg(long)]
    pub dev_options: Option<String>,
    #[arg(long)]
    pub base_options: Option<String>,
    /// Opening book name (DataGen defaults to NONE)
    #[arg(long)]
    pub book: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub specific: T,
    #[arg(long, allow_negative_numbers = true)]
    pub priority: Option<i32>,
    #[arg(long)]
    pub throughput: Option<u32>,
    #[arg(long)]
    pub workload_size: Option<u32>,
    #[arg(long)]
    pub scale_method: Option<String>,
    #[arg(long)]
    pub scale_nps: Option<u64>,
    /// Upload PGNs in COMPACT or VERBOSE format, or use FALSE for tests
    #[arg(long)]
    pub upload_pgns: Option<String>,
    #[arg(long)]
    pub syzygy_wdl: Option<String>,
    #[arg(long)]
    pub syzygy_adj: Option<String>,
    #[arg(long)]
    pub win_adj: Option<String>,
    #[arg(long)]
    pub draw_adj: Option<String>,
    #[arg(long)]
    pub isa_regex: Option<String>,
    #[arg(long)]
    pub uarch_regex: Option<String>,
}

#[derive(Args, Default, Deserialize, Serialize)]
pub struct Sprt {
    /// Elo hypotheses for SPRT
    #[arg(long, num_args = 2, allow_negative_numbers = true, value_names = ["LOW", "HIGH"])]
    pub sprt: Option<Vec<f64>>,
    /// SPRT error probabilities
    #[arg(long, num_args = 2, value_names = ["BETA", "ALPHA"])]
    pub confidence: Option<Vec<f64>>,
}

#[derive(Args, Default, Deserialize, Serialize)]
pub struct DataGen {
    /// Target number of games (required unless supplied by a preset or experiment)
    #[arg(long)]
    pub games: Option<u64>,
    /// Extra arguments for the engine's genfens command
    #[arg(long, alias = "genfens-args", value_name = "ARGS")]
    pub genfens: Option<String>,
    /// Play each opening with both colors (default: no)
    #[arg(long, num_args = 0..=1, default_missing_value = "yes", value_name = "YES|NO", hide_possible_values = true,
        value_parser = clap::builder::BoolishValueParser::new())]
    pub play_reverses: Option<bool>,
}
