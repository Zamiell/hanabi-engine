# Replay review memory

Store human explanations in `<seed>.json` beside this file. Keep importable
fixtures minimal: these records are reasoning and provenance, not game data or
inputs to engine move selection.

Before investigating a turn:

```bash
python3 scripts/replay_reviews.py p4v0s1 --turn 11
rg -n 'discard|finesse' docs/replay-reviews
```

The lookup takes a seed or a fixture path. It prints the current position
fingerprint and all notes for that turn, including stale and historical notes.
It does not run the engine. `MATCH` means only that the setup and preceding
actions match, not that the ruling is approved or its tests pass. Changing the
proposed move or later actions preserves the anchor; changing setup or an
earlier action invalidates it. An entry with a `historicalFixture` is checked
against that fixture instead of the current one.

The key hashes a normalized position, not the fixture's JSON: the deal (an
explicit `deck`, or the deck a canonical seed such as `p4v0s1` implies), the
player count, the variant, any other non-cosmetic setup field, and the actions
before the turn in a format-independent form. Whitespace, key order, card notes,
player names, the game ID, and the replay format (legacy numeric or current
tagged actions, deck or seed, `variant` or `variantRecipe`) do not change it.

## Recording a review

Each entry has a stable `id`, one-based `turn`, `positionKey`, `status`,
`perspective`, `source`, `explanation`, and `regressions`. Use status
`user-explained`, `unresolved`, or `superseded`. A source should contain a short
exact user excerpt and a conversation reference/date when available. Never
invent unavailable message IDs or dates. Record hypothetical branches explicitly
and distinguish what the player knows from simulator truth. Include assumptions,
candidate actions, intended line, and rejected reasoning where relevant.

For a new current-position review, copy the key printed by the lookup. If only a
historical explanation is recoverable and its exact position cannot be verified,
use `null`, explain the uncertainty, and treat it as historical context only.
Never bind an old explanation to today's position just because the turn matches.

When the user revises a ruling, preserve it as `superseded` and add a new record
referencing the old ID. Do not automatically update stale hashes. Verify the
prefix/knowledge assumptions first; if necessary, recover the old fixture from
Git. Notes about a future continuation must be rechecked even when the root
position key matches.

Record the focused test names enforcing the interpretation/line in
`regressions`, or explicitly state that coverage is missing in `coverageNote`.
When a listed test is deleted, move it to `removedRegressions` (`tests`, plus
where and why it was removed). Move-parity tests alone do not verify reasoning.
This ledger is not a second oracle, an instruction to force fixture agreement,
or permission to introduce replay-specific engine exceptions.
`scripts/tests/test_replay_reviews.py` tests the lookup and validates every
ledger: unique ids, required keys, the `status` values, `supersededBy` targets,
existing `historicalFixture` files, and that each `regressions` name is a test
function in `crates/`.

## Backfill limits

The initial records contain only explanations recoverable from this
conversation. They are not an exhaustive import of past discussions. In
particular, the earlier assistant's assertion that the current turn-14 question
was already settled did not identify the exact prior explanation; do not turn
that assertion into a user-approved rule.

## Normalized re-anchoring (2026-12-21)

When the key changed from raw JSON to the normalized position, entries were
re-anchored only mechanically: for each anchored entry, the fixture revision in
Git whose old raw-JSON key equaled the entry's key was found, and the entry took
the new key only if that revision's normalized position at the entry's turn is
identical to the current (or `historicalFixture`) position. 82 entries were
re-anchored this way. 50 entries stay `STALE` because an earlier action really
changed since they were recorded (most p4v0s1 entries anchored before its #7
revision, among others). `p4v0s415`
`t35-branch-low-future-efficiency-prefers-tempo` stays `STALE` because no
fixture revision has its key (it was likely recorded against a branch fixture).
Verify these before relying on them, as above.
