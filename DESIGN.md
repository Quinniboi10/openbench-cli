# openbench

The first release targets upstream OpenBench. Build a Rust executable named
`openbench` with a keyboard-driven terminal interface. Keep the configuration
and credential integrations portable across Linux, macOS, and Windows.

## Commands

```sh
openbench server add lab https://example.com
openbench server login lab
openbench server list
openbench server remove lab
openbench config
openbench --server lab presets --engine Prelude
openbench new
openbench new --preset STC --base main --dev-net prelude09 --base-net prelude08
openbench --headless new --config experiment.toml --dry-run
openbench status --mine
openbench status 1234 --watch
openbench --headless status --watch --json
openbench stop 1234
```

Create SPRT tests only. List, inspect, watch, and stop SPRT and fixed-game
tests. Omit Tunes and DataGens from lists. Reject unsupported workloads by ID
before attempting any modification. Stop preserves results and never deletes.

## Profiles and credentials

Use one per-user TOML file across all working directories, editable through
`openbench config`. An experiment file applies only when explicitly supplied.

```toml
default_server = "lab"
default_preset = "STC"
headless = false

[servers.lab]
url = "https://example.com"
username = "player"

[git]
remote = "origin"

[engines.Prelude]
base = "main"
```

Select the server with `--server` or the configured default. Validate the
OpenBench installation and verify login before saving a profile. A public
configuration response alone cannot validate credentials. Store passwords in
the OS keyring scoped to the server URL and username. Support an environment
credential for headless use. Keep secrets out of TOML, previews, and diagnostics.

## Create and preview

1. Identify the engine from Git and the server's registered engines. Allow
   `--engine` and warn on failed discovery. A local mirror need not be the
   repository OpenBench uses to fetch the engine.
2. Fetch the selected engine's test presets from the server. Apply CLI options
   over explicit experiment settings, then the selected preset, then server
   defaults. Resolve preset preferences from engine, server, then global
   configuration. Warn when a higher-priority choice replaces a different
   explicit preference. Show both sources and values for nonsecret settings.
3. Default development to the current Git revision and base to the remote's
   default branch unless overridden. Offer plausible intermediate branches
   for stacked work. In headless mode warn and retain the default. Warn about
   uncommitted changes and remote revision mismatches. Never push. Show which
   revision the server can actually test.
4. Resolve network names such as `prelude09` against the engine's network
   list. Keep names visible and translate to identifiers only as needed for
   submission. Reject unknown or ambiguous names.
5. Resolve bench counts independently for development and base using the full
   message of the corresponding revision. Preserve the count for worker
   verification. Default the description to the first physical line of the
   development message with any trailing bench declaration removed. Preserve
   unrelated numbers and honor an explicit `--description` verbatim.
6. In interactive mode always open the review screen. Offer pickers for
   missing engine or preset, show resolved settings and warnings, and allow
   editing or cancellation. Require confirmation for an unpushed revision.
   There is no `--yes` shortcut.

`--dry-run` uses the same discovery, reads, resolution, and validation as
creation. Display the resolved test and any unresolved checks. End at the
preview, with no submit action. Never call a creation or modification endpoint,
enqueue work, allocate workers, or change saved preferences. An authenticated
read may require POST. Classify requests by their effect, not just HTTP method.
Report validation failures with nonzero exit status. Server acceptance remains
unverified until actual submission. Never retry a submission with an uncertain
outcome.

## Headless and status behavior

`--headless` or `headless = true` disables prompts and terminal UI. Fail with
an actionable error when required input is missing. Explicit headless mode
permits fully resolved submissions. Losing the terminal alone must never
authorize a write. Confirm interactive stops and check workload type first.

Show running and unapproved tests by default. Group tests awaiting approval
in the terminal. Keep the Pending state and dashes for unavailable statistics
in plain output. Filter `--mine` by the selected profile's username.
Show muted colors interactively, respect `NO_COLOR`, and use plain redirected
output. Keep diagnostics on stderr. Emit one JSON value for `--json` and one
per update for `--watch --json`. Require JSON for headless watching. Exit an
individual watch after showing the final result.

Interactive watches track recent observations by test ID in memory. Use the
index for the list and read settings for the selected preview. During
inspection, poll the selected workload. Share one optional worker directory
read across running tests to show assigned threads and estimated MNPS.
Keep input responsive during refreshes.
Temporary read failures should leave the previous observation visible with
its age. Never retry a write as part of a watch.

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
