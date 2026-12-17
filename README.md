# openbench

Submit SPRT chess engine tests to [OpenBench](https://github.com/AndyGrant/OpenBench)
and follow SPRT or fixed-game tests from a terminal. The executable is called
`openbench`. It needs no local engine build and never runs games itself.

## Install and connect

Use a recent stable Rust toolchain, a native C toolchain, and Git. From this checkout run

```sh
cargo install --locked --path .
openbench server add lab https://openbench.example.org
openbench server list
```

Use the server's base URL. Setup first probes `/api/config/` without
credentials. A public configuration or an authentication challenge lets
setup proceed to a separate login check. The CLI prompts for your username
and hidden password, verifies the session, and checks that it can read any
protected configuration before saving the profile. The first profile becomes
the default. Setup does not depend on the test index layout.

```sh
openbench server add second https://other.example.org --username player
openbench --server second status
openbench server login lab
openbench server remove second
```

Use `server login` to update a password or supply `--username` to change the
account. This also refreshes the detected `requires_login` setting if a server
changes from public to private or vice versa. Removing a profile forgets its keyring entry unless another profile
shares the same URL and username. Removing the default leaves it unset.

Passwords are stored in the system keyring, scoped by URL and username. This
uses Secret Service on Linux, Keychain on macOS and Credential Manager on
Windows. Linux needs a running, unlocked Secret Service provider. Use HTTPS
for remote servers. HTTP is accepted only on loopback for local development.

For a machine without a keyring, supply `OPENBENCH_PASSWORD` through the
process environment, for example from a CI secret store. It takes precedence
over the keyring, is never persisted, and applies to the server selected by
that invocation. Scope it to that process. During unattended setup, specify
both `--headless` and `--username`. Don't put passwords in TOML or URLs.

## Submit a test

From an engine checkout with a pushed development branch, inspect the server's
test presets and preview the settings first.

```sh
openbench presets
openbench presets STC --engine Prelude
openbench new --preset STC --dry-run
openbench new --preset STC
```

In a terminal, `new` always opens a review screen. Use arrows or Tab to move,
Enter to select a field, and Ctrl+U to clear an editor. Type in a picker to
filter choices. Home returns to the first row. Enter on **Submit SPRT test**
sends the request. Esc backs out or cancels. A dry run has **Finish preview**
in place of submission.

- The CLI matches the checkout directory or Git remote name against registered
  engines. Use `--engine` for ambiguous names or mirrors. OpenBench's registered
  GitHub repository is the source used for both sides.
- Development defaults to the checkout. The base falls back to the remote's
  default branch, with a warning if the CLI has to infer main or master.
  A plausible intermediate branch in a stack is offered in the terminal.
  Headless mode warns and keeps the original base.
- Git checks use local objects and remote-tracking refs from the last fetch.
  The CLI never pushes or fetches. Update those refs yourself if in doubt.
  Branches can move before submission. Uncommitted changes are excluded.
  The CLI warns about staged changes and unstaged edits to tracked files.
  Untracked files alone trigger no warning.
  Git expressions like `HEAD~1` are resolved to full commit IDs.
- A local revision that appears unpushed requires an extra confirmation and
  is sent by exact commit ID. An unattended submission fails in that case.
  OpenBench ultimately determines whether a revision is available.
- Each side's node count comes from its own commit message. The description
  defaults to the first line of the development message with a trailing
  bench declaration removed. Use `--dev-bench`, `--base-bench`, and
  `--description` to override. Without local commits, supply both revisions
  and both bench counts explicitly.
- Select networks by exact name. Omitted networks use the server default if
  available. An empty name such as `--base-net ''` disables that network.
  Unknown and ambiguous names fail before submission.

```sh
openbench new --preset LTC --dev patch --base rewrite --priority 5
openbench new --preset STC --dev-net prelude09 --base-net prelude08
openbench new --preset STC --sprt -1 3 --tc 8.0+0.08 --description "Tune LMR"
openbench new --help
```

`--dry-run` resolves the same settings and validates the proposed form without
submitting a workload, allocating workers or saving preferences. It reads the
server configuration and networks. Private reads may require an authenticated
POST. Personal presets may require signing in. The preview cannot guarantee
GitHub access, available workers, or server acceptance. If a submission's
outcome is uncertain, inspect `openbench status --mine` before retrying.
The CLI never retries a write automatically.

## Preferences

`openbench config` opens the configuration editor. Select **Save preferences**
to persist changes. `openbench config --path` prints the file location even
when the UI is disabled. One file is shared across all working directories.
The default on Linux is `~/.config/openbench/config.toml` or the corresponding
XDG config directory. Set `OPENBENCH_CONFIG` to override the full path.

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

For preset selection, CLI flags win over the experiment file, then engine,
server, and global preferences. Without a selection, the terminal offers a
picker and headless mode errors. For test fields, flags override experiment
settings, which override the selected preset and underlying defaults.
An engine's configured base overrides the preset base. Conflicting explicit
preferences produce warnings on stderr. Edits in review apply only to that run.

An optional experiment file is read only with `openbench new --config test.toml`.
Use the names of test flags with underscores in place of hyphens. For example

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

## Monitor and stop

```sh
openbench status
openbench status --mine
openbench status 1234
openbench status --watch
openbench status 1234 --watch --interval 5
openbench stop 1234
```

`status` leaves a snapshot in the terminal. Running tests appear first,
followed by tests awaiting approval. `--mine` matches the profile's full
OpenBench username. Use an ID to inspect a finished test. Lists omit Tunes
and DataGens, and looking up either type by ID returns an error.

### Live dashboard

`openbench status --watch` opens a selectable list with a preview of the
highlighted test. The list keeps your selection by test ID as rows move.
The preview reads that test's settings once the selection settles. The
dashboard keeps working if only the index is available.

| Key | Action |
| --- | --- |
| ↑ / ↓ or j / k | Select a test |
| Home / End | Jump to the first or last test |
| m | Switch between your tests and everyone's |
| Enter | Inspect the selected test |
| g | Cycle through LLR (SPRT only), Elo, games per second and result percentages |
| d | Toggle detailed settings, revisions and statistics. Use arrows to scroll |
| Esc | Return to the list, or exit a watch started directly |
| r | Refresh now |
| q or Ctrl+C | Quit without stopping a test |

The live table and preview show the workers and CPU threads assigned to each
test, plus estimated throughput in millions of nodes per second (MNPS).
Thread counts can differ from physical core counts. The CLI reads one worker
directory per refresh and groups assignments by test ID. For each worker it
averages the displayed development and base benchmark speeds, multiplies by
assigned threads and sums those contributions across the test. These rounded
benchmarks estimate capacity. A dash means a reading is unavailable. A zero
worker count means the directory showed no workers assigned to that test.

Graphs use the last 120 readings per test during this watch and stay in
memory. Games per second uses the last 30 seconds of observations, or one
interval if it's longer.
Fixed games show an estimated time remaining once a positive rate is available.
The SPRT marker shows the current LLR between the two decision bounds.

If a refresh temporarily fails, the dashboard keeps the last successful
reading visible and retries at the next interval. A watch started with an ID
prints the final result and exits when the test finishes. A test opened from
the dashboard stays available for inspection until you go back.

`stop` asks for confirmation in a terminal and uses the upstream STOP action,
preserving the test and its results.

## Scripts and agents

```sh
openbench --headless new --preset STC --dry-run
openbench --headless status --mine --json
openbench --headless status 1234 --watch --json
```

**Explicit headless mode authorizes writes without confirmation.** Use
`--headless` or `headless = true` in the preferences file. Omit `--dry-run`
only when ready to submit. Missing required inputs produce errors. Redirecting
standard input or output alone never authorizes unattended changes. To re-enable
the TUI, set `headless = false` in the file.

JSON status emits an array for lists and an object for an ID. Watching with
`--json` writes one complete JSON value per line. Headless watches require
`--json`. Diagnostics go to stderr and errors exit nonzero. Use `NO_COLOR`
or `color = "never"` to disable colors. Redirected output is plain.

## Development

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

The integration tests use temporary Git repositories, generated credentials
and a loopback HTTP fake. Linux also exercises the UI via pseudo-terminals.
No live account or workers are needed. The CLI uses the configuration and workload APIs shared by AndyGrant
OpenBench and MattBench. Only listing tests requires parsing the index,
where the CLI follows section headings and workload links across tables. See [DESIGN.md](DESIGN.md) for the implementation contract.
