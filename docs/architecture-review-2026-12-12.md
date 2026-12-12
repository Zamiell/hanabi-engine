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
