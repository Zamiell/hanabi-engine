# Repository Instructions

## Windows Subsystem for Linux (WSL) file ownership

If this repository is cloned inside WSL, ensure that newly created files are
owned by the same user and group as the repository parent. Windows-hosted
editing tools can accidentally create files owned by `root:root`.

## Validation

Optimize for short, evidence-backed interactive turns. Full validation is a
checkpoint, not an automatic tax on every prompt. Preserve all tests and their
assertions; change when they run, not their strength.

| Change                                        | Local validation before responding                                                     |
| --------------------------------------------- | -------------------------------------------------------------------------------------- |
| Discussion / diagnosis                        | Relevant read-only inspection; no full suite                                           |
| Documentation                                 | Formatting and any affected examples/scripts                                           |
| Fixture edit                                  | Parse and replay legality; inspect/test the affected position                          |
| Localized convention fix                      | Reproduce the failure; focused regression and related tests; `scripts/check.sh --fast` |
| Shared inference/planner refactor             | Focused checks first; one `scripts/check.sh` after implementation settles              |
| Milestone or explicit full-validation request | `scripts/check.sh --full`                                                              |

`--fast` retains build, lint, documentation, Python, and dead-code checks but
omits the Rust test suite. The default `scripts/check.sh` adds every Rust test
except the slow tier listed in `.config/nextest.toml` (whole-replay and other
minute-scale regressions). Only `--full` runs everything and counts as full
validation. Run relevant Rust tests separately (`cargo test` ignores the nextest
tier). A slow-tier test that directly covers the change may run on its own. Do
not run the whole slow tier locally: CI runs it on every push, and the next
task's `workflow.py start` reports anything it broke. Run
`scripts/check.sh --slow` only when the user asks; it excludes the known
failures (the checked-in `.config/known-failures.txt` plus the recorded
baseline; add `--include-known` only when the change targets one). Never use a
raw `cargo nextest --profile slow`, and never wait on a test already in the
baseline. Run inexpensive formatting/Clippy before launching broad tests. A
failing focused test is a reason to keep debugging, not to start full
validation.

Run the standard `scripts/check.sh` at most once per task, after the code and
its regression tests are final. While iterating, run the focused test, the tests
near the changed code, and the tests that cover its reviewed positions. Rerun
the standard check only if a later code change invalidates it. When a test
routinely takes over 30 seconds, move it to the slow tier.

CI runs the standard check and `scripts/check.sh --slow` as parallel jobs on
each push, plus the MSRV and exhaustive profile jobs and a non-blocking
`scripts/check.sh --known-failures` job for the checked-in known failures. The
blocking jobs are therefore not full validation: only `scripts/check.sh --full`
also runs the known failures. Do not wait for CI unless requested or necessary
for the task. Never describe local fast/focused success or an unobserved CI run
as a full pass. Report what ran, what was deferred to CI, and any known
failures.

Do not overlap full validation runs or CPU-heavy benchmarks. For performance
comparisons, use the same precompiled workload and configuration, run before and
after sequentially, and distinguish reduced test setup from engine speed.
`check.sh` completes all stages even when tests fail. Do not restart the entire
suite for a formatting-only fix or test-only assertion adjustment: rerun the
affected stage/tests. Rerun the full suite only if subsequent implementation
changes invalidate its coverage. Do not run full validation repeatedly to
rediscover unchanged pre-existing failures.

### Timing and failure records

For implementation/investigation tasks, start
`python3 scripts/workflow.py start "short task label"` at the beginning and use
`finish` before the final response. These measure the recorded work session, not
the app's complete prompt latency or model thinking time. If interrupted, finish
the stale session before starting another; do not quietly overwrite it. Pure
conversational answers need no timer.

`start` also compares the latest finished CI run on the branch with the recorded
baseline (`workflow.py ci` does this alone). When it lists new failures, tell
the user and fix them before starting the new task, unless the user says
otherwise: they are regressions from an earlier push.

`check.sh` automatically records commands, output logs, stage times, exit codes,
and Git/worktree identity under ignored `target/workflow/`. Wrap other
substantive commands with
`python3 scripts/workflow.py run --label LABEL -- COMMAND ...`. Use `wait-start`
/ `wait-end` only for intervals spent waiting, not intervals used to investigate
or edit while checks run. Unrecorded waits are unknown. `report` shows task
durations, command execution, explicitly recorded waiting, and full-run counts.
Do not add overlapping command durations to task duration.

Use an explicit `baseline LOG --revision REVISION` from a completed full run to
distinguish new, persistent, and no-longer-reported test failures. Exclude
baseline failures from focused runs instead of rerunning them (or rerunning old
code) to learn whether they are pre-existing:
`cargo nextest run --profile full -E "test(foo) - $(python3 scripts/workflow.py known-filter)"`.
Run a known failure only when the change targets it. Re-record the baseline
after a full run that fixes baseline failures. Never automatically accept new
failures into the baseline. Baselines are diagnostic: all failures retain
nonzero exit status, including in CI. Stage failures and incomplete runs must
also be reported; missing results are not proof of fixes.

## Test provenance

Do not add invented game histories as authorities for convention meanings or
optimal moves. Use a human-reviewed replay position, identify its fixture and
turn, and explain the reviewed expectation. Hypothetical alternatives may branch
from that position, but must not silently replace its recorded moves.

Self-play recordings are bug reproductions, not validated strategy. Keep their
assertions limited to established rules, legality, consistency, or a specific
human-reviewed interpretation; do not freeze an old engine choice as the best
move. Artificial inputs remain appropriate for ordinary game-rule, codec,
algorithm, and data-structure unit tests and invariant-only smoke tests. See
`docs/testing.md` for the categories and known coverage gaps.

## Clear bugs discovered during examination

When examining code, explaining an engine decision, auditing behavior, or
investigating a replay, autonomously fix clear implementation bugs discovered
within that task. This is standing authorization to make those scoped fixes,
even when the immediate question asks why something happens. Do not stop after
identifying the bug or ask for another prompt merely to implement it. Reproduce
the issue, add or update appropriate regression coverage, fix it, run the
applicable implementation checks above, and resume the original examination.

A clear bug has an established expected behavior supported by the convention
documentation, a reviewed user interpretation, or an ordinary software
invariant. An unexplained score difference or uncertain convention is not
enough. Ask for judgment when the intended behavior is genuinely ambiguous; do
not invent convention rules, one-off exceptions, or fixture changes to force
parity. Respect an explicit request for read-only analysis or no edits. This
standing authorization does not expand a localized task into unrelated fixes or
a full replay scan, and documentation-only requests remain documentation-only.

## Version control

After every user prompt that changes this repository:

1. Run the relevant checks according to the validation matrix above.
2. Commit all in-scope changes with a descriptive commit message.
3. Push the commit to the current branch's configured upstream.

Do not create empty commits for prompts that make no repository changes. Do not
include unrelated pre-existing worktree changes in the commit. If validation,
the commit, or the push fails, report the failure instead of claiming the task
is complete.

When reporting a commit, always link it on GitHub instead of writing a bare
hash, for example
[`9f20d56`](https://github.com/Zamiell/hanabi-engine/commit/9f20d56). Link only
commits that have been pushed.

## Other Repositories

- The "[hanabi-live](https://github.com/Hanabi-Live/hanabi-live)" repository
  contains the source code for the website where everybody plays the game. This
  engine has to integrate with it in various ways. The repository should be
  checked-out next to this one. You can reference the source code when you need
  to confirm a specific game mechanic or server data structure.
- The ["hanabi.github.io"](https://github.com/hanabi/hanabi.github.io/)
  repository contains the source code for the website that documents every
  H-Group convention. The engine uses these conventions when playing in H-Group
  mode. The repository should be checked-out next to this one. You can reference
  the source code when you need to confirm how a specific convention should
  work.

## Replay Positions and Human Review

Whenever reporting a replay disagreement, convention bug, or position requiring
human review, use the following instructions.

### Scope and replay checkpoints

Before analyzing a replay turn, run
`python3 scripts/replay_reviews.py SEED --turn N` and read the matching records
in `docs/replay-reviews/`. Search that directory for related principles, cards,
and hypothetical lines too: turn numbers alone are not stable across fixture
edits. Follow the recording and staleness rules in
`docs/replay-reviews/README.md`.

Record new user explanations there in the same change as their implementation or
fixture update. Include the user's actual reasoning, perspective, conditions,
and source excerpt, not just the preferred move. Link focused regression tests
when available; explicitly mark missing coverage. Never promote an assistant's
inference to a user ruling. Before asking the user a convention question, check
these records and accessible conversation history; explain any genuinely new
condition instead of asking them to repeat an established explanation.

Also read `docs/replay-reviews/principles.md` for cross-position rulings. An
implementation guard is not itself a convention rule: before treating a changed
actor, turn, or preceding action as a new exception, identify documentation or a
user ruling that makes that distinction relevant. If the guard merely omits a
case of an already-reviewed principle, fix the omission. For repeated mistakes,
add a principle-level record and a table-driven regression across the reviewed
positions, testing the inference and its downstream evaluation rather than only
the final move. Include negative controls so the fix does not assume hidden
identities or apply without its evidentiary conditions.

A user's objection is a claim to check, not an instruction to implement. When
the user says a move is not allowed or is a bug for a stated reason ("Bob can't
play, because purple 2 would be discarded"), first test that reason against the
position: the hands, the clue marks on each card, and what the acting player can
see. Enumerate the cases from that player's perspective. If the reason does not
hold, or no case loses anything, say so with the evidence and ask, before
changing the engine or a fixture. Do not look for a different justification for
the same conclusion and implement that instead.

After fixture edits, inspect affected review anchors. Do not silently refresh
hashes or apply stale notes as current authority. Preserve historical reasoning,
mark superseded decisions, and re-anchor only after verifying that the same
reasoning applies. A missing record is not evidence that a turn was never
discussed. This ledger supplements, rather than replaces, executable regression
tests and the expert manifest's review boundary.

For a request to fix a specific bug, verify that position and related behavior,
then report the fix. Do not automatically search for the next disagreement or
expand into other replays. Fixture edits likewise do not authorize changing
subsequent moves. A full replay scan is a separate task or checkpoint.

When the user explicitly asks to continue through a replay, re-run that replay
from the beginning and proceed until a non-obvious convention/strategy question
or genuine blocker. Do not silently switch replays. Full replay scans belong in
this workflow, not every small fix or explanation.

Scan with `scripts/replay_scan.py SEED` (for example `p4v0s3`, or a fixture
path). It rebuilds the CLI with the fast `scan` Cargo profile, analyzes every
turn in parallel, reports in turn order, and stops at the first disagreement,
saving its JSON report under `target/replay-scan/`. Use `--from N` to resume and
`--all` to list every disagreement. Do not write ad hoc sequential scan scripts,
and do not rerun whole-replay Rust tests merely to find the next disagreement.

Within the user's authorized bug-fixing scope, investigate and fix obvious bugs
without waiting for another prompt. Stop for a non-obvious convention or
strategy question and provide the review context below. Do not change fixtures
or expected moves merely to obtain agreement.

An unexplained disagreement is an investigation task, not automatically a
request for user input. Do not stop merely because a candidate has a higher
heuristic score, its projection ends at an unknown identity, or the next bug is
in a different helper. Inspect scoring terms, actual projected actions, and
uncertainty handling, then fix clear implementation errors and continue. Unknown
cards must remain unknown; an unfinished forecast is neither proof that an
action is good nor grounds to reject it automatically.

When an explicitly requested replay investigation ends with an unresolved
disagreement, state the specific convention/strategy question that requires the
user's judgment (and why the documentation and already-reviewed expectations do
not answer it), or the concrete external blocker. If no such question or blocker
exists, continue working rather than asking the user to authorize the same
investigation again.

For that replay investigation, report the next unresolved disagreement (with
link, seed, turn, candidate clues, and reasoning), agreement for the tested
replay/range, or the concrete blocker. For localized fixes, report the fix and
focused validation; do not claim untested replay-wide agreement.
Documentation/workflow-only requests do not authorize additional engine fixes.

### Replay Link

Link only positions that need the user's call: an open convention or strategy
question, or a review the user must make. For each, include a generated
clickable Hanab Live replay link, the seed, the one-based turn, and the
competing actions. This applies in status reports and recaps too, even if the
link was given earlier.

When asking a strategy or convention question that compares projected lines,
give one replay link per line as well: a temporary replay that keeps the
fixture's moves up to the position and continues with that line's projected
moves as a hypothetical. Generate it with `--hypothetical-turn N` (the position
in question) instead of `--turn N`: the link opens at that position, the later
moves open as a hypothetical, and the hand of the player to move shows only what
they know. Build these replays in the scratchpad, never in the fixtures; label
each link with its line ("The fixture's line", "The engine's line"); and say
where each hypothetical ends.

Do not link positions that need no decision from the user, such as a fixed bug,
a regression test's position, or an example. Name those by seed and turn only.

Use a normal solo replay (`/replay-json/`), not a shared replay
(`/shared-replay-json/`), unless the user explicitly requests a shared replay.
The common generator must produce solo links for fixture reviews.

The expert replay comparison prints a link on disagreement. For a ready-to-paste
Markdown link, generate it with:

```bash
scripts/generate-hanab-live-link.sh path/to/game.json --turn 1
```

Use Hanab Live's **one-based** turn number.

Copy the generator's complete Markdown link verbatim into the response. Never
retype, reconstruct, shorten, or manually edit the compressed URL, including its
turn fragment; rerun the generator with the desired turn instead. The generator
checks that its payload decodes to the original player count, deck, actions,
variant, and seed before printing. That check protects generation, not later
transcription: compare the final response link against the tool output before
sending. If using the comparison tool's URL directly, copy that URL verbatim.

### Naming Cards and Turns

When talking to the user, never identify a card by its card order (such as
`CardId(18)` or "card 18"). Name it by identity and Hanab Live slot, for example
"red 4 in slot 1" (slot 1 is the newest card, on the left). When the relevant
player does not know the card, say so and use what is known, such as "Donald's 3
in slot 1 (actually blue 3)". Card orders remain fine inside code, tests, and
tool output.

Write turns with `#` as Hanab Live numbers them. Position `#N` is the board
after N-1 moves (what a replay link ending in `#N` shows), and a move is labeled
by the position that first shows its result, as in the clue log. So the 6th
action of a game is "#7": in p4v0s415, Bob clues red to Donald on #7. The player
deciding at position `#12` makes the move labeled #13. Do not write "T3" or
"turn 3", and never use `#` for a card.

### Candidate Clues

Do not enumerate all valid or considered clues when reporting a disagreement.
Focus on the fixture move and the engine's preferred move; mention another
candidate only when it is needed to explain the disagreement.

### Move Reasoning

Whenever the engine disagrees with a fixture, include the projected lines for
both the fixture move and the engine's preferred move. Identify the players and
actions in each line, and clearly mark conditional assumptions and where the
projection stops. If a move was rejected or has no available projection, explain
that limitation rather than inventing a line.

Before giving lines to the user, and whenever you investigate lines yourself,
check each projected move for obvious bugs. Is it what that player would do from
their own perspective? Examples of obvious bugs: discarding instead of playing a
known playable card, a misplay or strike, playing a card before giving another
player the chance the conventions require, a stop that hides an obvious next
move, or a clue reading that contradicts an earlier ruling. Treat any such move
as a clear bug: investigate and fix it under the standing authorization before
asking the user anything about that line.

Describe every move by what it is, not just its action. For a clue, give its
convention meaning and the cards it gets; for a play or discard, the card. A
play of a card no clue has touched is a blind-play: write "Alice blind-plays
purple 2", not "Alice plays purple 2", as the explanation lines do. Label the
fixture's move "In the fixture", not "Reviewed". For example:

```text
Engine: purple to Bob as a Reverse Finesse on Alice's purple 2. Then Donald
clues red to Alice as a Play Clue on her red 1.
In the fixture: 4 to Alice as a Bluff on Donald's red 1.
```

Give each projected line as a numbered list with one move per item, each
starting with its Hanab Live move number. The explanation prints every projected
move in that form ("#9: Donald discards slot 4, an unknown card (actually purple
2).") and ends each line with where and why the forecast stops. Copy those
sentences; do not renumber, merge, or summarize them into a paragraph, in recaps
as well as first reports. For example:

```text
In the fixture:

1. #8: Cathy clues 3 to Bob, touching slot 4 (yellow 3), as a Tempo Clue on
   Bob's yellow 3 and a Tempo Clue Chop Move on Bob's green 4.
2. #9: Donald clues yellow to Alice, touching slot 2 (yellow 4), as a Play Clue
   on Alice's yellow 4.
3. The forecast stops before #10, at score 2 with 4 clue tokens.
```

Take the meanings from the engine's explanation lines, which state each
projected clue's reading; do not substitute your own interpretation.

Explain why the engine prefers its move over the fixture move, using the actual
comparison evidence and both projected lines.

Use the built-in explanation before adding temporary diagnostics:

```bash
cargo run --profile scan -p hanabi-cli --bin hanabi-engine -- \
  analyze path/to/game.json --live-turn 15 --convention h-group --h-group-level max \
  --objective perfect-score --explain --lines 2
```

Here `--live-turn 15` means Hanab Live turn 15 (`--turn 14` is equivalent). Use
`--format json` for structured evidence. Reports include the fixture action when
evaluated, all admission/rejection decisions, and recorded pairwise comparisons.
See [decision explanations](docs/explanations.md). Do not treat display order as
a strict ranking or a forecast discard as necessarily forced.

To see how a player reads a clue, run
`hanabi-engine inspect GAME --live-turn N --reader NAME` (add
`--modelled-by NAME` for another player's model of them) before writing a
temporary test that prints reducer state.

When a temporary diagnostic projects lines itself, diagnose shallow first:
project two or three actions before the full depth, which can take minutes per
candidate. Deepen only when the short frontier does not explain the result.

Use repeatable `--candidate purple:Donald` / `--candidate 4:Alice` selectors to
include the specific competing actions, or `--lines all`. Inspect
`projectedDecisions` for a future player's actual alternatives and
`comparisons[].evidence.actualBasis` for the operands and horizon actually used.
Do not substitute raw endpoint values for normalized comparison values. Generic
exclusion classifications and unrecorded exact principal variations are
explicitly marked; never present missing evidence as a proven explanation.
