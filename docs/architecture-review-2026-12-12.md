# Architecture review: open items

The review of December 12 to 14 is finished apart from the one item below. The
completed work is in the Git history (`3372364` through `15e8dfa`). This file
keeps only what is still open and what was tried and rejected, so the same
experiments are not repeated blind. Delete it when the open item is done.

Every experiment was measured against the default test tier and a scan of all
five reviewed replays (`scripts/replay_scan.py SEED --all`).

## Open

**Bluff candidates from recognition.** The generator's `generator_bluff_kind`
still decides whether a clue is proposed as a Bluff, so Bluffs have two
implementations. Taking the kind from the giver's own reading works on all five
replays and the default tier, but fails the slow test
`fifth_replay_bluffs_through_the_givers_known_green_four`.

There the giver knows her green 4 only by Good Touch elimination (it has just a
4 clue). Her reading counts two blind plays for the next player and records a 5
Color Ejection, where the reviewed meaning is a Bluff through her own known
card. That reading is wrong today; it only does no harm because the generator
overrides it.

What it needs: the recognizers must know the reader's own settled cards while
the history is replayed. Two places use them: the Bluff rule's
`bluff_through_clued_cards` check and `unassigned_finesse_ranks`, which also
skips the giver's hand outright. Filling those identities into the view does not
work: `PerspectiveProjector` hides the observer's own hand by design. A side
table of the reader's settled own identities, passed to the recognizers, is the
likely shape.

## Decided against

- **Forecast branches for the forecaster's own chop.** Built twice. On top of
  the world-by-world checkpoint comparison it fails 8 default-tier tests (among
  them the reviewed p4v0s3 #7 and p4v0s1 #14) and runs 1.3 times slower. Limited
  to chops with at most four identities it passes every test but never fires on
  a reviewed position. Making it work means rewriting the planner's 19 uses of
  the worst-branch summaries (`forecast_discard_risk`, `clue_cost_at`,
  `risk_horizon`, `play_refunds_after`, `save_violations_at`) as world-paired
  comparisons. No reviewed position needs it, so the risk is not justified.
  Revisit only if a reviewed position turns on the forecaster's own chop.
- **Elimination from recognition.** No test or replay turn proposes an
  Elimination candidate, so neither implementation can be checked against the
  other. Revisit when a reviewed position proposes one.
- **Further splitting of `schedule` and `BasicClueContext::proposal`.** Both are
  now a flat sequence of named conditions with early returns. Splitting them
  further would move lines without removing any duplicated meaning.
