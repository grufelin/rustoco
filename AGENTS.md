# Rustoco

We're building a full-featured desktop orchestrator for ACP-compatible coding agents. See the [product record](docs/pdr/rustoco.md) for the intended experience and the [architecture](docs/architecture.md) for session ownership.

Rustoco is a standalone application. It owns agent orchestration, sessions, persistence and application UI. Runestone provides reusable desktop components on Rune. Keep project guidance and tooling independent of where contributors check out dependencies.

## Platform and storage

Support Linux for now. Design for other platforms by keeping path conventions, process launching and desktop integration out of session and conversation logic.

On Linux, keep user data and settings in `$XDG_CONFIG_HOME/rustoco/`, defaulting to `~/.config/rustoco/`. Live appearance preferences (theme, text size, reduced motion) are saved in `appearance.json` and loaded on startup; missing or malformed files fall back safely to defaults. The window rendering preference (`rendering`) takes effect on restart. Use `RUNE_CPU_FIRST=auto` to recover from a bad renderer choice.

## Projects and sessions

Sessions are grouped under registered projects (`Project -> Session`) stored in `projects.json` under the Rustoco config directory. Each entry stores an `id`, display `name`, canonical directory `path`, `expanded` state and optional `default_agent`. Existing sessions under `sessions/` belong to the project matching their `cwd`; when `projects.json` is absent on startup, existing session directories auto-register, and any unmatched sessions remain accessible under "Other sessions". Removing a project never deletes user files on disk.

Each live session owns an ACP process. Route updates and permission replies by session even when the user switches conversations. Saved transcripts are local history. Resume an agent session only on request and report failures instead of silently starting a new conversation.

Keep custom agent definitions in `agents.json` under the Rustoco config directory. Each entry in the array has a unique `name`, a `program` and optional `args` as an array of strings. Launch the executable directly. Auto-discovered `PATH` agents are merged at load time without being written into `agents.json` unless overridden; malformed `agents.json` files are never overwritten by Settings edits or removals. The session files under `sessions/` contain private transcripts.

## Simulation

A normal build excludes playback. The `simulation` feature builds a second binary, `rustoco-simulator`. Keep both executables together. Only `rustoco --simulation` starts a simulator. Each instance communicates with its own child over standard input and output.

Keep Patterns, Replay and Stress available for development. Pass a user-supplied V2 SQLite file with `--database PATH`. The default is `.data/demo-v2.sqlite` relative to the working directory. Git ignores `.data/`, so a fresh checkout needs a separate dataset. Never commit private recordings or store simulation data in the user config directory.

## Checks

Run the headless tests with and without playback.

```sh
cargo test
cargo test --features simulation
```

The live window check uses a scripted ACP agent and an isolated config directory. It requires a Linux display.

```sh
cargo test --test window live_window -- --ignored
```

The recorded checks require the standard V2 dataset in `.data/`. Build the simulator before running the catalogue test. The window test also needs a Linux display.

```sh
cargo build --features simulation
cargo test --features simulation --bin rustoco recorded_catalogue_and_background_playback -- --ignored
cargo test --features simulation --test window recorded_window -- --ignored
```
