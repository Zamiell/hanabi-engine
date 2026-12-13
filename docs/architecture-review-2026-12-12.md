# Architecture review: December 12, 2026

A review of the convention bugs fixed on December 10–12 (about 90 commits) and
of the code they touched. It records what was changed in this pass and what
remains proposed, not implemented.

## What the recent bugs have in common

1. **A clue's meaning is computed in two places.** Recognition
   (`history_reducer.rs`, `recognition/`) decides what players read after a
   clue. Candidate generation (`interpretation.rs`) decides, with separate code,
   what the giver intends before giving it. The Tempo Clue, Reverse Finesse,
   Hidden Finesse, Trash Chop Move and Bluff-claim bugs were all the two copies
   disagreeing. The December 11 guard (a clue is admitted only under a kind some
   player reads) catches drift but does not remove the second copy.
2. **A reading can depend on who is asking and when.** The same history is
   reduced once per observer, again for each modelled teammate, and a second
   time with "blind reverse empathy" enabled when it is the observer's turn.
   Bugs: a Finesse that existed only on the reader's own turn (p4v0s1 #31),
   modelled views that treated the forecaster's hidden cards as proof of absence
   or presence (949f520, 167dc74, 1659cec, 9faeca8).
3. **Each fix is a new guard inside a very large function.** `reduce_clue` is
   about 1,500 lines, `advanced_clue_candidates` 1,200, `apply_extra_effects`
   1,100 and the connection search 830. A guard that is correct for the reviewed
   position routinely breaks another reviewed position and is then narrowed two
   or three times (the #31 fix needed three rounds). The suite catches this, so
   the cost is time rather than wrong behavior.
4. **Diagnosis needed throwaway code.** Nearly every fix began with a temporary
   test printing reducer state for one observer, and sometimes temporary
   `eprintln!` calls in the planner. That was most of the time spent per bug.
5. **Forecasts stop or guess when a teammate's choice depends on the
   forecaster's own hidden cards.** Private branching exists only for a
   threatened chop of the next player (`private_policy.rs`). Elsewhere the
   forecast stops (p4v0s1 #30, #34), and comparisons then fall back to a
   scheduling rule or a convention preference.

## Changed in this pass

- **`hanabi-engine inspect`** prints one player's reading of a replay position:
  clue interpretations and their connection hypotheses, signals, pending
  connections, forced plays and the reader's card notes. With `--modelled-by` it
  prints another player's model of that reader, which is what forecasts use. See
  [decision explanations](explanations.md). This replaces the temporary probe
  tests of point 4.
- **The connection search is a method of `ConnectionPlanningContext`.** It was a
  free function with 23 positional arguments, passed identically from two call
  sites. Behavior is unchanged.

## Tried and rejected

- **Removing the second "blind reverse empathy" reduction.** With the pass
  disabled, nine reviewed tests fail (ambiguous layered Finesses and 3 Bluff
  readings need it). It cannot be deleted without replacing the turn-based rule
  by one that separates Bluffs from Finesses on evidence.

## Proposed, in order of value

1. **Generate candidates from recognition.** Enumerate legal clues, simulate
   each one through the reducer (already done and cached by `clue_outcome.rs`),
   and take the kind, connections and value from the giver's reading. Keep only
   scoring in `interpretation.rs`. This removes the second implementation of
   point 1, roughly 2,000 lines. It changes behavior wherever the two copies
   disagree today, so it needs the December 11 drift survey rerun and each
   difference checked against the review ledger; it is not a mechanical change.
2. **A typed answer for "what does this reader see of that card".**
   `identity_of(view, card)` returns `None` both for the reader's own card and
   for a card hidden only because the view is a model. About 20 call sites
   resolve that with `is_none_or`/`is_some_and`, each deciding separately
   whether a hidden card counts as a match. An enum (`Seen(card)`, `OwnHidden`,
   `ModelHidden`) would make the choice explicit and searchable.
3. **Split `reduce_clue` into phases with typed hand-offs**: classify the clue,
   build hypotheses, select the reading, commit connections, record signals. The
   local state shared across those phases today is what makes a guard in one of
   them affect another.
4. **Private branches for the forecaster's own chop.** When the next discard in
   a forecast is the root player's own unseen chop, branch on whether a teammate
   would save it, as `threatened_chop` does for a visible chop.
5. **Replace the empathy pass** with an evidence rule (see "Tried and
   rejected"), so that a reading never depends on whose turn it is.

## Refactor baseline (recorded at 3372364)

The replay fixtures do not yet agree with the engine, so the refactors below are
judged against this record rather than against full agreement.

- Default test tier: 510 of 510 pass.
- Slow tier (CI at 5c16fd6): 15 failures, all in the recorded baseline
  (`python3 scripts/workflow.py known-filter` lists them).
- `scripts/replay_scan.py SEED --all`, disagreeing Hanab Live turns:

  | Seed     | Disagreements | Turns                       |
  | -------- | ------------- | --------------------------- |
  | p4v0s1   | 5 of 54       | 34 38 46 47 50              |
  | p4v0s2   | 10 of 46      | 6 8 12 18 33 35 37 39 40 41 |
  | p4v0s3   | 9 of 50       | 1 9 10 14 16 25 28 29 41    |
  | p4v0s415 | 1 of 46       | 29                          |
  | p4v0s9   | 2 of 49       | 13 20                       |

A refactor that is meant to preserve behavior must leave every turn's engine
choice identical. One that changes behavior must not add a disagreement without
a reviewed reason.

## Done after the review

- **Typed card visibility.** `CardSight` (`Seen`, `OwnHidden`, `ModelHidden`)
  and `sight_of` replace 97
  `identity_of(..).is_none_or / is_some_and / is_none()` checks. Each site now
  says `may_be` (a hidden card is not ruled out) or `is_seen_as` (a hidden card
  is no evidence). Behavior is identical on every baseline turn.
- **The clue reducer is split into phases.** `reduce_clue` went from 1,487 to
  834 lines: `settle_fix_before_clue` (Fix detection and repair),
  `longer_connection_readings` (multi-connector hypotheses) and
  `commit_play_connections` (committing the chosen reading), with `FixPhase` and
  `PlayCommit` as the typed hand-offs. Behavior is identical on every baseline
  turn.
- **Candidate generation asks recognition through one `ClueReading`.** The
  advanced generator built the prospective reading up to eight times per clue
  with separate ad hoc lookups. Each legal clue now gets one `ClueReading`
  (`reads(player, kind)`, `anyone_reads(kind)`), used for the 5 Color Ejection,
  Unknown Trash/Dupe Discharge, Unnecessary Ignition, Trash Push Discharge,
  Distribution Clue, Double Bluff and Chop Move Ignition checks.
- **The 5 technique comes from recognition.** The generator's own 27-line
  classifier for 5 Pull, 5 Number Ejection and 5 Number Discharge is deleted;
  the kind is whatever a player reads. The generator used to propose a 5 Pull
  that no player read, which the admission guard then rejected (p4v0s9 #5); it
  no longer proposes it. Every baseline turn is unchanged.

- **Six more generator kinds are confirmed by recognition.** A survey of every
  generator call on the five replays showed the hand-written ladder naming kinds
  no player reads (Replay Double Ignition 295 of 295 times, 5 Stall 88 of 755,
  5's Chop Move 6 of 149); the admission guard then rejected them, and the
  clue's real meaning further down the ladder was never proposed. Replay, Poke
  and Trash Double Ignition, 5 Stall and 5's Chop Move now need a player to read
  them, so the ladder falls through to the next meaning. The ladder's remaining
  prospective lookups (Tempo, Trash Chop Move, the Extras signals, Ejection and
  Stacked Ejection checks) go through the same `ClueReading`. Every baseline
  turn is unchanged.
- **Five more reducer phases.** `reduce_clue` went from 834 to about 600 lines:
  `displace_giver_connections`, `three_bluff_targets`,
  `eight_clue_save_identities`, `reclues_only_existing_plays`, `primary_reading`
  (the stall and Save inputs) and `visible_finesse_prefix`.

- **Three more unread generator kinds are gated.** Out-of-Order Play (proposed
  129 times and never read), Fill-In and Extra now need a reading too.
- **The advanced generator is split.** `advanced_clue_candidates` went from
  1,177 to 680 lines. Its inline tests are named functions
  (`only_confirms_existing_connections`, `false_two_save_on_five`,
  `stops_bad_existing_play`, `generator_bluff_kind`, `eight_clue_save`,
  `out_of_order_shape`, `four_charm_shape`, `named_extra_signal`,
  `double_bluff_is_safe`, `generic_play_is_safe`, `trash_chop_move_score`,
  `has_visible_due_play`), and turning a classified clue into a proposal is
  `advanced_proposal`.
- **The basic generator's early exits are functions.**
  `fully_clued_endgame_burns` and `required_fix_candidates`.
- **The Extras recognizer is split by event and by family.**
  `apply_extra_effects` (1,078 lines) is now a dispatcher over
  `apply_finesse_extras`, `apply_chop_move_and_promise_extras`,
  `apply_bluff_and_charm_extras`, `apply_ejection_extensions`,
  `apply_extra_play_effects` and `apply_extra_discard_effects`. The four clue
  stages shared no local state.
- **The clue reducer is at 465 lines** after `choose_connection_identity` and
  `non_focus_readings`.
- **The connection search's Finesse stage is `find_finesse`.** `schedule` went
  from 844 to about 650 lines.

- **Shared helpers replace two repeated idioms.** `IdentitySet` collects from an
  iterator (27 hand-rolled mask folds removed) and `PlayerId::from_index`
  replaces 55 `u8::try_from(..).expect(..)` conversions.
  `ConventionCardState::owes_play` names "has an explicit or forced play".
- **Every recognizer takes `(context, view, effects)`.** Seven recognizers still
  took 6 to 16 positional arguments (Ejections and Discharges, 5 Tech,
  Out-of-Order, Charms, Bluffs, Elimination, Transfers); the rule engine now
  calls all of them the same way.
- **Context structs replace long parameter lists.** `SnapshotContext` carries
  the pre-clue position through the five `snapshot_*` readers (16 parameters
  down to 3), and `ConnectionScoreContext` does the same for `play_clue_score`
  and `delayed_connection_score`.
- **The knowledge compiler's per-clue loop is `apply_clue`**, beside its other
  `apply_*` passes, and the planner's common-horizon comparison is
  `compare_at_common_horizon`.

## Measured and not landed

- **4 Charm from recognition.** Replacing the generator's Charm test with the
  reactor's reading passes every test but changes two openings: p4v0s1 #1
  (reviewed 3 to Donald becomes purple to Donald) and p4v0s3 #1 (the
  disagreement disappears: yellow to Donald is chosen). Generation and
  recognition disagree about a 4 Charm on the first turn, and the reviewed
  positions point in opposite directions, so the generator's test stays until
  that is reviewed.
- **Elimination from recognition.** No test or replay turn proposes an
  Elimination candidate, so the swap could not be verified and was not made.
- **Forecast branches for the forecaster's own chop.** Implemented as an
  exhaustive split over the chop's possible identities, offered to the last free
  teammate before the owner, and only when that teammate's move depends on the
  card. Result: 11 default-tier tests fail, among them reviewed decisions
  (p4v0s3 #10 changes from the reviewed play to a clue; the #14 and #29 planner
  tests change), and the suite runs 1.6 times slower. The cause is not the split
  itself: a forecast that ends in private branches is compared by its worst
  branch, so adding branches changes comparisons that used to be made on one
  unbranched line. This needs the planner to compare branched forecasts world by
  world first; it is not a refactor.

## Still proposed

What is left changes engine behavior, so each item needs its differences checked
against the reviewed positions. None is a mechanical refactor.

1. Candidates recognition reads but the generator never proposes. Every kind the
   generator names is now one some player reads. The reverse is not true: the
   generator's own Bluff, Fix and 8 Clue Save tests decide whether a clue is
   proposed at all, and they differ from the reducer's reading on many calls
   (the Fix flag on over a thousand in the survey).
2. World-by-world comparison of branched forecasts, then the own-chop split.
3. "Is this player already due to play" is still written several ways (with and
   without pending connections, with and without checking the card is seen to be
   playable). The variants may be intended; unifying them needs a ruling per
   site.
4. The inner loops of the basic clue generator (about 430 lines of ordered
   rejections) and of the connection search (about 650 lines). Both are ordered
   rule ladders whose stages share mutable search state; `find_finesse` shows
   the shape further stages would take.
