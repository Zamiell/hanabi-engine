# Hanabi Engine

An engine for standard five-suit Hanabi. It analyzes legal player observations
under a selected convention and can connect a bot to
[hanab.live](https://hanab.live).

The engine includes:

- deterministic game logic and player-safe observations;
- a deterministic symbolic planner with exhaustive late-game solving;
- a deliberately convention-agnostic baseline;
- cumulative H-Group profiles from Level 1 through Level 25, plus `max` as the
  effective Level 26;
- Hanabi Live replay analysis and a persistent online bot.

Only Hanabi Live `No Variant` games are currently supported.

## Build and test

Rust 1.100 or newer is required. From WSL or another Linux environment:

```sh
cargo build --release --locked
scripts/check.sh
```

`scripts/check.sh` runs the same checks as CI: formatting, build, Clippy, the
Rust tests except the slow tier, Rust documentation, Python lint/typing/tests,
and closed-workspace dead-code analysis. Prefer it to a raw
`cargo test --workspace --all-targets`, which also runs the minute-scale slow
tier and the known whole-replay failures. Run `scripts/check.sh --help` for its
modes; for quick iteration, run focused Rust tests plus
`scripts/check.sh --fast`. The additional setup is documented in the
[technical overview](docs/technical-overview.md#development-and-ci), and the
validation workflow in [AGENTS.md](AGENTS.md#validation).

## Example usage

Analyze Hanab Live turn 18 (the position after 17 actions) with H-Group max. The
default planner keeps unknown identities symbolic and automatically switches to
exact endgame search when the complete belief is small enough:

```sh
cargo run --release -p hanabi-cli --bin hanabi-engine -- \
  analyze /path/to/replay.json --live-turn 18 \
  --convention h-group --h-group-level max \
  --objective perfect-score
```

Run `cargo run -p hanabi-cli --bin hanabi-engine -- --help` for all CLI options.
Add `--explain` for candidates, decision comparisons, and the leading projected
lines; use `--lines 3 --format json` for structured output. See
[decision explanations](docs/explanations.md).

## Analyze in a browser

The [analysis page](https://zamiell.github.io/hanabi-engine/) (`web/`) runs the
engine in the browser, compiled to WebAssembly. It takes a Hanab Live game ID or
replay link and a turn, then shows the engine's move and its projected lines.
Hanab Live opens it from the robot button in the New UI's replay controls, with
the game in the link. The page has no time limit: a hard position can take
minutes.

```bash
scripts/build-web.sh
python3 -m http.server --directory target/web
```

The page renders the engine's `analyze --format json` report.
`node --test web/tests/*.test.js` runs its unit tests and, after
`scripts/build-web.sh`, a WebAssembly smoke test; CI runs both. The "Web page"
workflow publishes the page to GitHub Pages after CI passes on `main`.

## Try the bot on Hanabi Live

Use a dedicated bot account. Build the engine, create a Python environment, and
install the bridge dependency:

```sh
cargo build --release --locked

# Install python3-venv first if your distribution does not include it.
python3 -m venv .venv
. .venv/bin/activate
python -m pip install -r scripts/requirements.txt
```

Provide the bot credentials without saving them in the repository:

```sh
export HANABI_USERNAME="your-bot-account"
read -rsp "Hanabi Live password: " HANABI_PASSWORD
export HANABI_PASSWORD
echo

python scripts/hanabi_live_bot.py
```

The bot defaults to H-Group `max` and deterministic planning.

Create a public `No Variant` table on Hanabi Live, then privately invite the
bot:

```text
/msg your-bot-account /join
```

Any player at the table can select or inspect its convention level:

```text
/msg your-bot-account /level 3
/msg your-bot-account /level
```

Levels `1` through `25` and `max` are accepted. The bot reconnects to an ongoing
game after a network interruption or launcher restart. `Ctrl+C` and `SIGTERM`
shut it down cleanly. Player-safe snapshots and decision logs are written to
`logs/hanabi-live/` in the repository (whatever the working directory) unless
`--trace-dir PATH` names another directory.

Run `python scripts/hanabi_live_bot.py --help` for every option. These
environment variables configure the bot:

| Variable                          | Option                | Meaning and default                                     |
| --------------------------------- | --------------------- | ------------------------------------------------------- |
| `HANABI_USERNAME`                 |                       | Bot account name (required).                            |
| `HANABI_PASSWORD`                 |                       | Bot account password (required).                        |
| `HANABI_BASE_URL`                 | `--base-url`          | Server origin; `https://hanab.live`.                    |
| `HANABI_ENGINE_BIN`               | `--engine`            | Engine binary; `target/release/hanabi-engine`.          |
| `HANABI_ENGINE_EXACT_WORLD_LIMIT` | `--exact-world-limit` | Worlds allowed in exact endgame planning; 4,096.        |
| `HANABI_ENGINE_EXACT_NODE_LIMIT`  | `--exact-node-limit`  | Nodes allowed in exact endgame planning; 50,000.        |
| `HANABI_TRACE_DIR`                | `--trace-dir`         | Trace directory; `logs/hanabi-live/` in the repository. |

An option overrides its variable.

## Documentation

- [Technical overview](docs/technical-overview.md): architecture, planning,
  conventions, APIs, bridge internals, diagnostics, and CI.
- [H-Group architecture](docs/architecture.md): reducer boundaries, connection
  lifecycle, design guardrails, invariants, and extension guidance.
- [H-Group convention interpreter](docs/h-group.md): level matrix and convention
  algorithm.
- [H-Group documentation coverage](docs/h-group-coverage.md): pinned source
  revision, section inventory, and coverage enforcement.
- [Inverse planning](docs/inverse-planning.md): inference from a teammate's
  choice and its limits.
- [Future-card quality](docs/future-card-quality.md): how endpoint comparison
  ranks secured future cards.
- [Decision explanations](docs/explanations.md): `--explain` output, projected
  lines, and comparison evidence.
- [Test provenance](docs/testing.md): test categories, reviewed fixtures,
  profiling, and coverage gaps.
- [Self-play benchmark](docs/self-play.md): the opt-in 200-seed strength test,
  reports, and baseline updates.
- [Replay reviews](docs/replay-reviews/README.md): recorded human rulings on
  replay positions.
- [Refactor history](docs/refactor-history.md): dated architectural changes and
  the properties they preserve.
- [Historical reports](docs/history/): dated audits, profiles, and
  investigations, kept as records and not maintained.

## Developer scripts

- `scripts/check.sh`: the CI checks; `--help` lists its modes.
- `scripts/check-exhaustive.sh`: the full-game rollout matrix for every H-Group
  profile.
- `scripts/check-self-play.sh`: the 200-seed self-play benchmark.
- `scripts/generate-hanab-live-link.sh`: a verified Hanab Live replay link for a
  fixture and turn.
- `scripts/build-web.sh`: the WebAssembly analysis page.
- `scripts/replay_scan.py`: compare the engine with every turn of a fixture.
- `scripts/replay_reviews.py`: look up recorded human reviews of a replay turn.
- `scripts/workflow.py`: local task timing, command records, and failure
  baselines.
- `scripts/hanabi_live_bot.py`: the Hanabi Live bot.
