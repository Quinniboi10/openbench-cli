# openbench reference and design

[Quick start](README.md) · [Dashboard](#interactive-manager) · [Servers](#profiles-and-credentials) · [Settings](#preferences) · [Test options](#create-and-preview) · [DataGen](#datagen) · [Scripting](#scripting) · [Development](#development)

The Rust CLI targets upstream OpenBench and supports MattBench. It uses the
server's registered engine repositories. No local engine build is needed.

## Interactive manager

Run `openbench` in a terminal. First launch opens server setup. Each session
starts on **Tests** with all users and servers visible. Use
`openbench --server lab` to start with a filter. All configured servers keep
updating, including while you inspect one workload or edit a form.

| Key | Action |
| --- | --- |
| ← / → | Focus the sidebar or return to the selected page |
| ↑ / ↓ or `k` / `j` | Choose a page in the sidebar or a row on the page. Moving above the first row focuses the sidebar |
| Tab / Shift+Tab | Cycle through Tests, DataGen, Presets, Servers and Settings |
| Enter / Esc | Open or go back |
| `s` / `m` | Choose a server or All servers / toggle your workloads |
| `n` / `p` | Create or preview on the current workload page |
| `i` | Inspect a workload by server and ID |
| `g` / `d` | Cycle graphs / show details |
| `[` / `]` | Zoom out / in through 5m, 30m, 1h, 6h and All |
| `x` | Stop the inspected workload. Type `yes` and press Enter to keep its results and stop play |
| `a` | Save a finished DataGen archive from inspection or by ID |
| `r` / `,` | Refresh / edit preferences |
| `?` / `q` | Show shortcuts / quit and leave workloads running |

**Creation.** Choose a server and engine every time. The current checkout
comes first, followed by engines whose GitHub owner matches your Git remote
owner or profile username. The review screen uses the same presets and
validation as the direct commands. If you choose another engine, enter the
development branch or commit. For tests without a configured base, the
manager looks up the public repository's default branch on GitHub. Enter it
manually if unavailable. DataGen still defaults to self-play. Fields marked
**Auto (server)** let OpenBench read the selected commit when you submit.

**Monitoring.** Each profile has its own reader. One index read covers
both queues. A worker directory read supplies capacity for active jobs.
Inspections and result checks use individual workload reads. The manager
keeps the last reading on a failed refresh. Use **Servers** to check the
error, reconnect, sign in, add a server or remove a profile.

**Lifetime.** History stays in memory. Each active job keeps up to 32,768
readings before older points are thinned. Completion notices for your jobs
and the job under inspection wait until you're back from editing. Press
Enter to dismiss. A final inspection stays available until you leave it.
Quitting ends all polling and releases all history.

The manager requires an interactive terminal. For multiple profiles,
`OPENBENCH_PASSWORD` applies only to the startup `--server` or the default
profile. Other profiles use their own keyring entries. Filtering the list
doesn't change where that password can be used.

## Commands

Run `openbench --help` for all commands or `openbench new --help` for test options.

| Task | Command |
| --- | --- |
| List presets for the current engine | `openbench presets` |
| Inspect one preset | `openbench presets STC --engine Prelude` |
| Preview a test | `openbench new --preset STC --dry-run` |
| Review and submit a test | `openbench new --preset STC` |
| List active and pending tests | `openbench status` |
| List only your tests | `openbench status --mine` |
| Inspect a test by ID | `openbench status 1234` |
| Watch one server's test queue | `openbench status --watch` |
| Watch one test every five seconds | `openbench status 1234 --watch --interval 5` |
| Stop a test | `openbench stop 1234` |

`new` creates SPRT tests. You can list, inspect, watch, and stop both SPRT
and fixed-game tests. Lists omit Tunes and DataGens. Looking up an unsupported
workload by ID fails before any modification. Use `openbench datagen` for
generation jobs. Interactive `stop` asks for
confirmation, then sends the server's STOP action and preserves the results.

## Profiles and credentials

Give each server a local name such as `lab`. The first becomes the default.

| Task | Command |
| --- | --- |
| Add a server | `openbench server add lab https://openbench.example.org` |
| Add another server | `openbench server add second https://other.example.org --username player` |
| List saved servers | `openbench server list` |
| Select a server for one command | `openbench --server lab status` |
| Refresh credentials or recheck login requirements | `openbench server login lab` |
| Change accounts | `openbench server login lab --username player` |
| Forget a server | `openbench server remove lab` |

Setup probes `/api/config/` without credentials, then verifies the login
separately, even for public servers. For private servers it also checks
authenticated access to the configuration before saving the profile.
Use HTTPS. HTTP is allowed only on loopback.

Passwords are keyed by server URL and username in Secret Service on Linux,
Keychain on macOS, or Credential Manager on Windows. Linux needs an unlocked
Secret Service provider. Removing a profile clears its password unless another
profile shares it. Removing the default leaves it unset. For machines without
a keyring, see [Scripting](#scripting).

### Preferences

Run `openbench config` and select **Save preferences**. One per-user TOML file
applies across working directories. `openbench config --path` prints its
location. On Linux it defaults to `~/.config/openbench/config.toml` under the
usual XDG settings. Set `OPENBENCH_CONFIG` to override the full path.

```toml
default_server = "lab"
default_preset = "STC"
headless = false

[git]
remote = "origin"
detect_base = true

[display]
color = "auto"
refresh_interval = 10

[servers.lab]
url = "https://openbench.example.org/"
username = "player"
default_preset = "LTC"

[engines.Prelude]
default_preset = "STC"
base = "main"
```

## Create and preview

```sh
openbench new --preset LTC --dev patch --base rewrite --priority 5
openbench new --preset STC --dev-net prelude09 --base-net prelude08
openbench new --preset STC --sprt -1 3 --tc 8.0+0.08 --description "Tune LMR"
```

Interactive mode always opens the review screen before submission. A missing
engine or preset opens a picker. In headless mode missing choices are errors.

In review, use arrows or Tab to move, Enter to select, and Home
to return to the first row. Type to filter a picker. Ctrl+U clears an editor.
Edits apply only to this run. Choose **Submit SPRT test** to submit or
**Finish preview** for a dry run. Esc backs out or cancels.

### Experiment file

`openbench new --config test.toml --dry-run` reads a file for this run only.
Use flag names with underscores in place of hyphens.

```toml
engine = "Prelude"
preset = "STC"
base = "rewrite"
dev_net = "prelude09"
base_net = "prelude08"
sprt = [-1.0, 3.0]
confidence = [0.05, 0.05]
priority = 2
```

### How settings are resolved

The CLI fetches presets for the selected engine from the server. The first
match in each row wins before review. Conflicting explicit settings produce
a warning with both sources and values. Secrets stay out of diagnostics.

| Setting | Highest to lowest priority |
| --- | --- |
| Preset | `--preset` → experiment file → engine → server → global preference |
| Base branch | `--base` → experiment file → engine preference → preset → defaults |
| Other test fields | CLI flags → experiment file → preset → defaults |

- **Engine detection** matches the checkout directory and Git remote names
  against registered engines. Use `--engine` for a mirror or ambiguous match.
  OpenBench fetches both revisions from the registered GitHub repository.
- **Development and base** default to the checkout and the remote's default
  branch. Use `--dev` and `--base` to override. The CLI warns if it has to
  infer `main` or `master`. For stacked branches, it offers intermediate
  bases. Headless mode warns and keeps the default.
- **Git checks** use local refs from the last fetch. The CLI never fetches or
  pushes. It warns about changes to tracked files and mismatched revisions.
  Uncommitted edits are excluded. Expressions like `HEAD~1` resolve to full
  commit IDs. A possibly unpushed commit requires confirmation and goes to the
  server by exact ID. Headless submission rejects it.
- **Bench counts** come from each revision's own full commit message. Supply
  `--dev-bench` or `--base-bench` for any missing count.
- **Descriptions** default to the development commit's first line with a
  trailing bench declaration removed. Other numbers stay intact. Use
  `--description` for a verbatim override.
- **Networks** require exact names such as `prelude09`. An omitted network
  uses the default if available. Use `--base-net ''` to disable one. Unknown
  or ambiguous names fail validation. Only the submission form uses network IDs.

### Dry runs

`--dry-run` uses the same form validation as submission and shows the resolved
settings and warnings. It reads networks and presets. Private reads may require
an authenticated POST. It never calls a write endpoint, allocates workers,
or saves preferences. Validation errors exit nonzero.

A preview cannot verify GitHub access or server acceptance. If a submission's
outcome is uncertain, check `openbench status --mine` before retrying.
The CLI never retries a write automatically.

## DataGen

Run from a pushed branch of an engine that supports `genfens`. OpenBench
workers generate the starting positions and play the games.

| Task | Command |
| --- | --- |
| List server presets | `openbench datagen presets` |
| Preview a run | `openbench datagen new --games 1000000 --tc N=5000 --dry-run` |
| Review and submit | `openbench datagen new --games 1000000 --tc N=5000` |
| Find your jobs | `openbench datagen status --mine` |
| Watch one job | `openbench datagen status 9501 --watch` |
| Stop early | `openbench datagen stop 9501` |
| Save the archive | `openbench datagen download 9501 --output games.tar` |

- **Game target** comes from `--games`, the experiment file, a DataGen preset,
  or the review screen. A positive target is required. The count includes
  both games when you enable `--play-reverses` to swap colors for each opening.
- **Self-play** uses the development revision on both sides by default.
  The base follows the development bench, network, options and time control
  unless overridden. A different base revision uses its own bench.
- **Defaults** are `N=5000`, no book (`NONE`), no reverses and `COMPACT` PGN
  uploads. Use `--book NAME`, `--genfens 'depth 6'`, `--play-reverses no` or
  `--upload-pgns VERBOSE` to override them. Genfens arguments are engine-specific.
- **Presets** use the server's DataGen settings. Inspect one with
  `openbench datagen presets NAME`. Choose it via `--preset`, the review screen
  or `default_datagen_preset` in global, server or engine preferences.
  The server's `default` applies when present. Empty presets work.
  Test preset and base preferences stay separate.
- **Experiment files** use the same precedence and common options as tests.
  DataGen-specific keys are `games = 1000000`, `play_reverses = true` and
  `genfens = "depth 6"`. Use `--headless` for unattended runs.

The dashboard shows generated games, target, workers, threads and estimated
MNPS. Press `g` to switch between games per hour and total games.

The speed graph, games per hour and ETA share an exponential moving average
of the rolling game rate with a 30-second half-life. It starts after two
readings and uses elapsed time between updates. After two minutes without
new games, speed drops to zero and the ETA clears. Total games and games
since refresh always use exact counts.

For scripts, use
`openbench datagen status 9501 --watch --json`. Each reading includes
`progress_percent`, `games_per_hour` and `eta_seconds`. Unavailable estimates
are `null`.

Jobs that reach their target show **Completed**. Stopping early keeps the
games and shows **Stopped**. Once workers disconnect and archiving finishes,
`download` saves `<ID>.pgn.tar` in the current directory unless you specify
`--output`. Existing files are preserved. The tar contains compressed PGNs.

## Headless and status behavior

`openbench status` shows running tests followed by tests awaiting approval.
`--mine` matches your selected profile's OpenBench username. Supply an ID to
inspect a test even after it finishes. Unavailable statistics appear as dashes.

### Live dashboard

`openbench status --watch` keeps the selected test highlighted as rows move.
It loads a preview once the selection settles and polls the selected workload
during inspection. Refreshes are read-only and keep the keyboard responsive.
If a refresh fails, the last reading and its age stay visible until the next
successful update. The list stays usable if only the index is available.

| Key | Action |
| --- | --- |
| ↑ / ↓ or `j` / `k` | Select a test |
| Home / End | Jump to the first or last test |
| `m` | Toggle between your tests and everyone's |
| Enter | Inspect the selected test |
| `g` | Cycle through LLR (SPRT only), Elo, games per second and result percentages |
| `d` | Toggle details. Use arrows to scroll |
| Esc | Return to the list or exit a direct watch |
| `r` | Refresh now |
| `q` or Ctrl+C | Quit and leave the test running |

`openbench status 1234 --watch` prints the final result and exits when the
test finishes. A test opened from the dashboard stays open until you go back.

### Reading the numbers

- **Workers and threads** come from one worker directory read per refresh.
  Thread counts can differ from physical core counts. Zero workers means
  none assigned. A dash means the reading is unavailable.
- **MNPS** estimates millions of nodes per second. For each worker, the CLI
  averages the displayed development and base benchmark speeds, multiplies by
  assigned threads, then sums the contributions across the test.
- **Direct watches** keep up to 120 readings per test in memory.
  Games per second uses the last 30 seconds or one longer interval. Fixed
  games show an ETA once the rate is positive. The SPRT marker shows the
  current LLR between the two decision bounds.

### Scripting

```sh
openbench --headless new --preset STC --dry-run
openbench --headless status --mine --json
openbench --headless status 1234 --watch --json
```

**Headless mode authorizes writes without confirmation.** `--headless` or
`headless = true` disables prompts and the terminal UI. Keep `--dry-run`
until ready to submit. Missing required inputs produce errors. Redirecting
input or output alone never authorizes writes.

For unattended setup use `--headless`, `--username`, and `OPENBENCH_PASSWORD`.
Supply the password through a process-scoped secret. It overrides the keyring
and is never saved. Keep passwords out of URLs and TOML.

`--json` emits an array for lists and an object for an ID. Outside an
interactive terminal, watching requires `--json` and emits one value per
line. Diagnostics go to stderr and errors exit nonzero. Redirected output is
plain. Set `NO_COLOR` or `color = "never"` to disable the muted terminal colors.

## Development

From a local checkout, install with `cargo install --locked --path .`.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

Tests use temporary Git repositories, generated credentials, and a loopback
HTTP server. Linux also exercises the UI through pseudo-terminals. No live
account or workers are needed.

## Acceptance checks

- Use Git fixtures with a blank line before the bench, no blank line, an
  inline suffix, a long body, and no bench. Verify both the description and
  the count. Never borrow a count from an unrelated revision.
- Run the executable against a fake server that records requests. Compare
  dry-run settings with a captured submission. Assert zero mutation requests
  on preview, cancellation, invalid input, and unsupported workload types.
- Distinguish failed login on a public server from transport errors. Verify
  failed setup preserves existing profiles and leaks no credentials.
- Check exit status and both output streams for plain text, JSON, and watch
  mode. Verify fixed-game completion and that stopping never calls delete.
