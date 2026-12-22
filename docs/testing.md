# Test provenance

Seeded replay fixtures may omit `players`: the canonical seed supplies the
player count and the loader uses Alice, Bob, Cathy, Donald, and Emily in order.
Explicit names are preserved. Replays without a seed must supply `players`.
Generated Hanab Live replay links are unchanged by omitting default names.

Convention tests must not make an invented game authoritative merely because the
engine once played it successfully. A legal replay is not necessarily a
strategically valid replay, and a passing test is not evidence that its expected
convention interpretation was correct.

## Retained coverage

The all-prefix architecture test compiles each fixture/turn/observer once and
runs state validation, independent knowledge rebuilding, causal-effect checks,
and focus-domain checks against that same immutable result. These are separate
assertions, not three independent repetitions of the expensive inference pass.
The independent knowledge rebuild remains intentional and must not be cached
away: it verifies the compiler result.

## Test categories

| Category                        | Evidence and permitted assertions                                                                                                                                                                                                                                                                                                                          |
| ------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Reviewed expert replays         | `game-p4v0s415`: no moves count as reviewed (user, 2026-12-22), legality only; `game-p4v0s1`: full user-supplied continuation revised from turn 18 on 2026-09-23; automated full-replay parity test removed at the user’s request; `game-p4v0s9`, `game-p4v0s2`, and `game-p4v0s3`: full action parity. All retain focused, reviewed interpretation tests. |
| Replay-based hypotheses         | Alternative clues and hidden-world branches from identified reviewed positions; these are comparisons, not permission to rewrite the fixture.                                                                                                                                                                                                              |
| Superpositions and architecture | Reviewed snapshot expectations; incremental/replayed equivalence, perspective isolation, causal bookkeeping, and consistency invariants.                                                                                                                                                                                                                   |
| Recorded self-play failures     | Specific established-rule failures and legality/consistency checks. Earlier moves and whole-game strategy are not certified.                                                                                                                                                                                                                               |
| Ordinary unit tests             | Game rules, seed generation, codecs, exact-search algorithms, identity sets, focus ordering, and data structures may use artificial inputs with independently defined expectations.                                                                                                                                                                        |
| Completion smoke tests          | Generated games check legal actions and bounded completion across profiles; they do not prescribe moves, identities, or a target score.                                                                                                                                                                                                                    |

The expensive `h_group_max_self_play_200` benchmark remains separate from
`check.sh`. Its scores measure performance, not convention correctness.

`crates/hanabi-protocol/tests/fixtures/expert-manifest.json` is the
action-parity contract: it records each seed's reviewed boundary, continuation
provenance, convention profile, objective, and checks. Three seeds check
`reviewed-action-parity`; `p4v0s1` and `p4v0s415` check only `legality`. A
standard-tier test executes every declared check: it replays each fixture whose
checks include `legality` and requires exactly one slow-tier
`replay::expert_parity::{seed}_matches_engine` test per `reviewed-action-parity`
seed. The comparison helper loads the active `game-{seed}.json` itself, consumes
the contract's values and prints the actual reviewed/total move counts. A
catalog test requires exactly one entry per expert fixture. A generated
continuation is never silently promoted to reviewed strategy by a passing
legality check.

Infrastructure contracts additionally cover cancellation without partial
decisions, lazy constraint traversal, shared snapshot identity, versioned CLI
handshakes, and atomic stale-result rejection in the live bridge. These are
algorithm/protocol assertions, not new invented convention examples. CI includes
an MSRV workspace build (toolchain pinned in `.config/tool-versions.env`),
independently of stable-toolchain linting.

## Test layout

The `hanabi-search` unit tests load replays through the crate's `test_fixtures`
module: one loader per fixture file, named after it
(`game-p4v0s1-before-turn19-revision.json` is `p4v0s1_before_turn19()`), parsed
once and documented with its provenance. Its position helpers take the Hanab
Live position, so `position(p4v0s9(), 7)` is the board a replay link ending in
`#7` shows; `deductions_for`, `actor_deductions` and `ALICE`..`DONALD` cover the
usual setup. Reviewed-position tests live in `h_group/tests/replay/{seed}.rs`,
one module per seed, whether they read the active fixture or one of its archived
revisions; `h_group/tests/replay/expert_parity.rs` holds the manifest contracts.
Rule and focus unit tests stay in `learning_rules.rs`, and large module tests
live in a sibling `<module>/tests.rs`.

## Running the tests

The validation matrix, check modes, timing records, and failure baselines are
defined in the [Validation section of AGENTS.md](../AGENTS.md#validation), and
`scripts/check.sh --help` lists the check modes. This document does not restate
them; it records only the test-specific details below.

`check.sh` runs every stage without fail-fast, reports each stage's elapsed
time, and exits nonzero if any stage failed. A repository-local lock rejects a
second simultaneous `check.sh`; it does not govern arbitrary Cargo invocations,
so do not run benchmarks or other test suites concurrently with it.

The slow tier is the explicit list of minute-scale tests (mostly whole-replay
regressions) in `.config/slow-tests.txt`.
`python3 scripts/test_tiers.py --write` generates the `slow` profile of
`.config/nextest.toml` from it and the `default` profile's exact negation, and a
Python test keeps the two filters current and complementary so no test drops out
of both. The tier changes only when a test runs, never its assertions; nextest
flags tests over 30 seconds as `SLOW` in the standard run. `cargo test` ignores
the tiers.

The whole-replay parity tests that fail while fixture disagreements are under
review are listed in the checked-in `.config/known-failures.txt`.
`python3 scripts/workflow.py known-filter` prints a nextest filterset for that
list plus the local recorded baseline. `scripts/check.sh --slow` excludes them;
`scripts/check.sh --known-failures` runs only the checked-in list. CI's blocking
jobs run the standard check and `--slow`; a separate non-blocking "Known
whole-replay failures" job runs `--known-failures` so `workflow.py ci` can
report them. The blocking CI jobs are therefore not full validation: only
`scripts/check.sh --full` runs every test. Known failures still exit nonzero;
they are not ignored or deleted.

The workflow records under ignored `target/workflow/` survive prompts but are
removed by `cargo clean`; archive them elsewhere first if needed.

Unit tests in `hanabi-search` use a 30-minute move-time ceiling instead of the
live two-minute limit. With the live limit, an analysis that ran long returned
an unfinished best-so-far move, so a test's result depended on machine load.
Under the test ceiling, a planner deadline fallback fails the test with
"analysis ran out of time" unless the test requested a short limit itself.
Correctness tests therefore check completed decisions; engine speed for live
play must be measured separately, not inferred from these tests passing.

To find replay disagreements, use `scripts/replay_scan.py SEED` rather than the
whole-replay Rust tests. It builds the CLI with the `scan` Cargo profile
(release optimization without LTO, for quick incremental rebuilds) and analyzes
all turns in parallel.

## Profiling and differential checks

For per-turn, nested stage timings of an expert action-parity test:

```bash
HANABI_PROFILE_REPLAY=1 cargo test --locked -p hanabi-search --lib \
  h_group::tests::replay::expert_parity::p4v0s2_matches_engine -- --exact --nocapture
```

`REPLAY_PROFILE` lines are tab-separated: seed, one-based turn, stage, calls,
inclusive seconds, exclusive seconds (preceded by the marker). Inclusive times
overlap; exclusive times subtract nested instrumented scopes. The `total` row is
a separate wall-clock measurement, not an additional stage to sum. Compile
before measuring if comparing execution times. Instrumentation is test-only,
disabled unless requested, and does not alter planner limits or assertions. See
[the September 16 replay profile](history/replay-profile-2026-09-16.md) for the
measured bottleneck.

`HANABI_REPLAY_MEMO=recursive` selects the previous recursive-only cache scope
in test binaries, for before/after measurements. It has no effect on production
builds. With profiling enabled, `REPLAY_MEMO` rows report hits, misses, repeated
exact-key misses, untracked misses, peak entries, and capacity flushes. The
diagnostic exact-key tracker retains at most 8,192 keys per turn; nonzero
untracked counts mean repeated-miss counts are lower bounds, not exhaustive.

For cache eviction comparisons, the ignored
`h_group::tests::replay_memo::benchmark_reviewed_replay_cache` test runs the
clear-all and two-generation policies sequentially in the same precompiled
binary. It compares complete fixed-work outputs and alternates timing order. See
the [eviction benchmark](history/replay-cache-2026-10-03.md) for commands,
controls, and measurements. Profiling also reports generation rotations and
evicted entries; these are distinct from complete capacity flushes.
`HANABI_REPLAY_MEMO=clear` selects the original clear-all policy in test
binaries for reproducing failures without the eviction change; production
ignores it.

When changing replay memoization, also run the full-output differential check:

```bash
cargo test --locked -p hanabi-search --lib \
  h_group::tests::replay_memo::request_memo_preserves_full_replay_analyses \
  -- --exact --ignored --nocapture
```

This deliberately expensive check runs all 47 positions of p4v0s2 with the old
and new cache scopes, clearing inverse-planning certificate caches before each
pass. It compares complete `PositionAnalysis` values, knowledge effects, and
strategic deductions including their per-world witnesses. Lightweight ordinary
tests cover representative positions, key isolation, eviction, nesting,
cancellation, and unwinding. None replace the existing replay assertions.

Within a memo scope, the history reducer also resumes from per-round checkpoints
keyed by the observer's view truncated at a round boundary. Each history entry
is read with only what was known two rounds after it (plus the observer's own
cards' identities revealed later), so views with the same past share those
checkpoints. The `history_reducer::prefix_reuse` tests check that truncated
views are the observer's actual past views and that resuming from checkpoints
matches reducing every view from the start.

For changes to inverse-planning projection reuse, additionally run the
cold-cache differential certificate check:

```bash
cargo test -p hanabi-search --lib projection_cache_preserves_complete_reviewed_proof -- --ignored --nocapture
```

It compares all inferred card domains, knowledge effects, assignment counts, and
full per-world witnesses with reuse disabled/enabled, rather than merely
checking the selected move. This deliberately expensive diagnostic is separate
from the ordinary suite; the reviewed inverse-planning regression still runs
normally. Perspective selection/execution reuse also has an ordinary
differential test covering several projection horizons.

## Pending review: p4v0s415

On 2026-12-22 the user could not recall how much of this replay they had
reviewed, and asked for it to be marked as not reviewed at all: they will review
it from scratch. The manifest therefore records `reviewedThrough: 0`, the replay
is checked only for legality, and its whole-replay parity test was removed.
Restore the parity check (the manifest's `checks`, `PARITY_TESTS` and a
`p4v0s415_matches_engine` test) once a reviewed boundary exists. The recorded
game has 46 moves and finishes with 25 points and no strikes.

This covers the replay's moves, not the individual rulings the user gave on
specific positions. Those keep their own quotes and status in
`docs/replay-reviews/p4v0s415.json`, and their focused tests remain.

`crates/hanabi-search/src/h_group/tests/fixtures/game-p4v0s415-reviewed-branch.json`
preserves the previous rank-3 branch for existing position-specific convention
tests and its reviewed superposition snapshot. These historical interpretations
remain useful. On that branch the user ruled (2026-12-20) that 3 to Donald is
better than 4 to Alice at turn 35: future efficiency is low, so tempo matters
more than the extra Elimination Finesse. The `p4v0s415_reviewed_branch` fixture
loader explicitly loads that historical branch.

## Synthetic corpus retirement (2026-09-05)

Removed 93 tests from the old H-Group scenario corpus:

- 66 tests using hard-coded `paired_sample_*` deals and scripted continuations.
- 26 tests using `state_with_prefix` to construct convention situations.
- One additional hand-written `PlayerView` with a fabricated clue history.

The unused deck builders and observation helper were removed too. This is in
addition to the two duplicate-rank-one tests removed previously. The deleted
tests and their setup remain recoverable in Git history; do not restore their
expectations without reviewed replay evidence.

No production convention or strategy code was changed by this retirement. The
five expert replay fixtures and the superposition golden file were not changed.
The retained completion/profile smoke tests assert only successful execution,
not correctness of a convention line.

## Self-play assertion audit

- `p4v0s10`, turn 4: preserve the pending play as an admissible action; do not
  assert that it beats every possible clue.
- `p4v0s10`, turn 23: retain the user's specific purple-Fix decision and the
  comparison against rank 3. This does not certify the whole preceding game or
  every older note in the engine's belief history.
- `p4v0s15`, turn 9: require that the 5 Save is available and interpreted as a
  Save, not that it is the unique best action.
- `p4v0s20`, turn 11: retain the user-reviewed immediate Finesse despite an
  off-position visible copy. The earlier recording is not validated strategy.
- `p4v0s15`, turn 48: retain the user-reviewed Good Touch exclusion used by the
  Gentleman's Discard interpretation.
- `p4v0s14`, turn 17: replace unreviewed exact Hard-3 identity expectations with
  a nonempty-belief invariant.
- Other self-play checks retain narrow duplication, impossible-belief,
  causality, or legal-action checks. The ignored blue-Clarity reproduction is
  still an unresolved diagnostic, not a passing convention oracle.

## Coverage gaps and adding tests

Retiring the synthetic corpus reduces dedicated coverage of saves, layered
connections, emergency discards, advanced clues, and strategic preferences. The
implementation inventory in `h-group-coverage.md` must not be interpreted as
validated behavioral coverage of all those cases.

Previously reviewed rules still apply even when their synthetic reproduction was
removed. In particular, the rank-2 direct-play/delayed-play/2-Save superposition
must not be collapsed into a mandatory Self-Prompt. The removed three-way
synthetic example has no newly validated replacement in this cleanup; add one
when an appropriate reviewed replay position is available. Do not substitute a
different two-way example and claim equivalent coverage.

For a new convention assertion, record the replay fixture, one-based Hanab Live
turn, observer, and the reviewed reason. Use the replay-link generator when
requesting human review. If no reviewed position establishes an expected move or
identity, retain it as a question rather than inventing an answer to make the
suite pass.

## Historical fixture positions

The active fixture keeps turns 1–18 and replaces everything from #19 with the
user's purple-to-Bob continuation supplied on 2026-12-11, ending at #58. The
earlier replays are retained in
`crates/hanabi-search/src/h_group/tests/fixtures/game-p4v0s1-before-turn18-revision.json`
`crates/hanabi-search/src/h_group/tests/fixtures/game-p4v0s1-before-turn27-revision.json`,
and
`crates/hanabi-search/src/h_group/tests/fixtures/game-p4v0s1-before-turn26-purple-revision.json`
for position-specific regressions. Those tests keep their original assertions;
the user subsequently requested deletion of the full action-parity test and
`first_seed_turn_eighteen_compares_reviewed_full_lines`. No automated
full-replay parity coverage remains for this seed. Original ledger hashes are
not re-anchored to the changed positions. A legal 25-point replay does not imply
that the engine currently agrees with all of its moves.

Further frozen copies keep tests on the positions they were written for:

| Copy                                            | Version                                 | Revised by                          |
| ----------------------------------------------- | --------------------------------------- | ----------------------------------- |
| `game-p4v0s1-before-turn11-revision.json`       | `e91764f^`                              | turn-11 five stall (2026-09-18)     |
| `game-p4v0s1-before-turn34-revision.json`       | `20134e7` (reviewed green continuation) | `f4d8fb8` (2026-09-19)              |
| `game-p4v0s1-before-turn19-revision.json`       | `1f6ecb8` (4s-to-Alice continuation)    | purple to Bob on #19 (2026-12-11)   |
| `game-p4v0s1-before-turn8-revision.json`        | `b0a4fc5` (purple-to-Bob continuation)  | yellow to Donald on #8 (2026-12-11) |
| `game-p4v0s2-before-turn39-revision.json`       | `4ccf766^`                              | 4s to Alice on turn 39              |
| `game-p4v0s3-before-turn10-revision.json`       | `2ece7a4^`                              | turn-10 Self-Bluff line             |
| `game-p4v0s3-before-turn1-purple-revision.json` | `faaa333` (yellow-to-Donald game)       | purple to Cathy on #2 (2026-12-13)  |

Revising a fixture silently moves every test that reads it at or after the first
changed action. Before committing a revision, list the tests that load that
fixture at a later position and pin each to a frozen copy of the version it was
written against, unless the user re-reviews the position on the new line. On
2026-12-10, 17 standard-tier failures were checking drifted positions; 12 passed
once pinned and 5 are genuine regressions on the original positions.
