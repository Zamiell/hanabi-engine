# Architecture review: open items

The review of December 12 to 14 is finished apart from the items below. The
completed work is in the Git history (`3372364` through `cdd72f6`). This file
keeps only what is still open and what was tried and rejected, so the same
experiments are not repeated blind. Delete it when the open items are done.

Every experiment was measured against the default test tier and a scan of all
five reviewed replays (`scripts/replay_scan.py SEED --all`).

## Open

1. **Bluff candidates from recognition.** The generator's `generator_bluff_kind`
   still decides whether a clue is proposed as a Bluff. Taking the kind from the
   giver's own reading works on all five replays, but fails
   `fifth_replay_bluffs_through_the_givers_known_green_four`: the giver knows
   her green 4 only by Good Touch elimination (it has just a 4 clue), and the
   reducer has no card notes for the reader's own hand while it replays. Her
   reading therefore counts two blind plays and records a 5 Color Ejection where
   the reviewed meaning is a Bluff through her own known card. The fix is to
   give the reducer the reader's settled own-card identities; the Bluff rule
   (`bluff_through_clued_cards`) and `unassigned_finesse_ranks` both need them.
2. **Forecast branches for the forecaster's own chop.** The last teammate to act
   before the forecaster sees the forecaster's chop, and their move depends on
   it. Splitting the forecast over the chop's identities was built twice. On top
   of the world-by-world checkpoint comparison it still fails 8 default-tier
   tests (among them the reviewed p4v0s3 #7 and p4v0s1 #14) and runs 1.3 times
   slower. Limited to chops with at most four identities it passes every test
   but never fires on a reviewed position. The remaining cause: the branch
   summaries `forecast_discard_risk`, `clue_cost_at`, `risk_horizon` and
   `play_refunds_after` still take the worst branch of each line separately.
3. **Elimination from recognition.** No test or replay turn proposes an
   Elimination candidate, so the swap cannot be verified.
4. **Rule ladders.** `schedule` (456 lines) and `BasicClueContext::proposal`
   (530 lines) are ordered rule ladders. Further stages need the loop's mutable
   search state made explicit first.
