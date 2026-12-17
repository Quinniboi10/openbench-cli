# openbench

Test chess engines on [OpenBench](https://github.com/AndyGrant/OpenBench) or MattBench from your terminal.

## Set up once

Requires stable Rust, Git, and a C compiler.

```sh
cargo install --locked --git https://github.com/Quinniboi10/openbench-cli.git
```

Use your server’s URL and sign in when prompted. `lab` is a nickname.

```sh
openbench server add lab https://openbench.example.org
```

## Test a branch

Push your branch, then run **`openbench new`** in your engine repo.
Pick a preset → review settings → **Submit SPRT test**. `Esc` cancels.

| Task | Command |
| --- | --- |
| Preview only | `openbench new --dry-run` |
| Your tests | `openbench status --mine` |
| Watch live (`Enter` to inspect, `q` to quit) | `openbench status --watch` |
| Stop a test, keep results | `openbench stop <ID>` |
| [Generate self-play games](DESIGN.md#datagen) | `openbench datagen new --games 1000000 --tc N=5000` |
| Watch your DataGens | `openbench datagen status --mine --watch` |
| Save finished games | `openbench datagen download <ID>` |

[Command reference](DESIGN.md) · [Settings](DESIGN.md#preferences) · [Dashboard keys](DESIGN.md#live-dashboard) · [Scripting](DESIGN.md#scripting)
