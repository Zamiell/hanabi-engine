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

## Done on December 13

Each step left the engine's choice identical on every turn of the five replays
(p4v0s1 0 disagreements, p4v0s2 9, p4v0s3 0, p4v0s415 1, p4v0s9 2).

- **8 Clue Save, Fix Clue and 4 Charm come from recognition.** The generator's
  own 8 Clue Save test, Fix shape test (`stops_bad_existing_play`, duplicate
  touch) and `four_charm_shape` are deleted. An 8 Clue Save or Fix is proposed
  when a player reads one; a 4 Charm when the Charmed player reads one and the
  giver sees their Fourth Finesse Position card play. The earlier Charm conflict
  is gone because p4v0s3 #1 was re-reviewed.
- **One "due to play" query.** `HGroupState::has_due_play`, `is_due_play_card`
  and `has_visible_due_play` replace the generator's two copies and the decision
  code's `target_is_occupied`, which tested a connection's promised identity
  where the others tested the card the observer sees.
- **The basic clue generator judges one clue at a time.** The 530-line loop body
  is `BasicClueContext::proposal`; the per-position values are an explicit
  immutable context and each early return is one reason a clue has no basic
  meaning.
- **The connection search names two more stages.** `schedule` went from 655 to
  456 lines: `reverse_connection_available` and `commit_step`.
- **Branched forecasts are compared world by world at the shared horizon.**
  `ProjectionEvidence::world_checkpoints_at` keeps each checkpoint with the
  hidden identities its branch assumed, and `worlds_agree` drops pairs that give
  one card two identities.
- **Minimum Rust is 1.100**, so `let` chains no longer break the MSRV job.

## Done on December 14

- **Bluff candidates come from recognition.** The generator's own Bluff test
  (`generator_bluff_kind`) is deleted; a clue is a Bluff or 3 Bluff when the
  giver's own reading records one. Three recognition bugs had blocked this, and
  each was a place the two implementations disagreed:
  - The giver read the reviewed 3 Bluff at p4v0s2 #2 as a Finesse on Donald's
    purple 1 plus a Layered Finesse on Cathy. A chain that runs through the
    reactor's own blind cards is hidden from the reactor, who blind-plays at
    once; a 1 never connects to a number 3 (level 13, Example 5).
  - The ordinary Bluff rule took the leftmost touched card as the focus even
    when the chop was touched (p4v0s1 #14, yellow to Alice).
  - In forecasts, a reader other than the Bluffed player recorded a Bluff when
    that player's blind card was an unknown draw. This one has no focused
    regression; the five-replay scan covers it.

## Measured and not landed

- **Forecast branches for the forecaster's own chop, again.** Rebuilt on top of
  the world-by-world comparison: 8 default-tier tests fail (11 before), among
  them the reviewed p4v0s3 #7 and p4v0s1 #14, and the suite runs 1.3 times
  slower. Limited to chops with at most four possible identities, every test
  passes, but the split then never fires on any reviewed position, so it was not
  kept. The remaining cause: the other branch summaries
  (`forecast_discard_risk`, `clue_cost_at`, `risk_horizon`,
  `play_refunds_after`) still take the worst branch of each line separately.
- **Elimination from recognition.** No test or replay turn proposes an
  Elimination candidate, so the swap could not be verified and was not made.

## Still proposed

What is left changes engine behavior. None is a mechanical refactor.

1. World-by-world versions of the remaining branch summaries, then the own-chop
   split.
2. Elimination from recognition, once a reviewed position proposes one.
3. The remaining 456 lines of `schedule` and the 530 lines of
   `BasicClueContext::proposal` are ordered rule ladders; further stages need
   the loop's mutable search state made explicit first.
