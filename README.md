# openbench

Test chess engines on [OpenBench](https://github.com/AndyGrant/OpenBench) or MattBench from your terminal.

## Set up once

Requires stable Rust, Git, and a C compiler.

```sh
cargo install --locked --git https://github.com/Quinniboi10/openbench-cli.git
```

Run **`openbench`**. Add your server and sign in. Use `Tab` to switch
pages, `Enter` to inspect, `n` to create, `?` for help and `q` to quit.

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

[Command reference](DESIGN.md) · [Settings](DESIGN.md#preferences) · [Dashboard keys](DESIGN.md#interactive-manager) · [Scripting](DESIGN.md#scripting)
