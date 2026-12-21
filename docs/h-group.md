# H-Group Convention Interpreter

The engine implements the pinned H-Group learning path as a cumulative
public-history interpreter. `h-group:N` enables Levels 1 through N;
`h-group:max` is treated internally as the effective 26th cumulative level. The
source revision is exposed as `H_GROUP_RULESET_REVISION`.

Named H-Group moves are compositions of a smaller set of typed state effects.
The interpreter records an append-only `HGroupSignal` explanation log, maintains
separate indexed `ConventionFacts` for current truth, and routes Prompt/Finesse
changes through one lifecycle manager. For example, a Trash Push Finesse
combines `TrashPush` and `Finesse`; it does not need a second implementation of
finesse resolution.

|    Level | Title                    | Engine effect                                                              |
| -------: | ------------------------ | -------------------------------------------------------------------------- |
|        1 | Basic conventions        | Play/Save focus, Good Touch, Prompt, Finesse                               |
|        2 | Basic moves              | 5 Stall; multiple, Reverse, and Self-Finesse connections                   |
|        3 | Basic strategy           | 1 ordering, Fix Clue, Sarcastic Discard, information-lock-compatible notes |
|        4 | Chop moves               | trash, 5, and order chop movement; invisible chop status                   |
|        5 | Special finesses         | hidden/layered/queued/ambiguous connection disjunctions                    |
|        6 | Tempo clues              | valuable tempo, stall tempo, TCCM, focus shifting, and Clarity             |
|        7 | Emergency discards       | Scream/Shout chop movement and must-clue obligations                       |
|        8 | End-game                 | pace phase, no chop moves, positional play signals, Distribution Clues     |
|        9 | Stalling                 | severity-gated stalls, fill-ins, locked-hand saves, Anxiety Play           |
|       10 | Special discards         | sarcastic/gentleman/baton transfer and Certain Discard                     |
|       11 | Bluffs                   | immediate unrelated blind-play and clue-target reinterpretation            |
|       12 | Context                  | asymmetric/selfish connections and contextual interpretation               |
|       13 | Intermediate bluffs      | 3, critical-color, hard, known, and Good Touch forms                       |
|       14 | Trash moves              | trash order, pushes, trash connections, and trash chop movement            |
|       15 | Double bluffs            | two-seat immediate blind-play obligations                                  |
|       16 | Ejections and discharges | second/third finesse-position overrides                                    |
|       17 | Duplication              | duplication, assisted chop movement, and time-travel effects               |
|       18 | Elimination              | positive/negative single-out and elimination play effects                  |
|       19 | 5 tech                   | low-score phase, pulls, 5NE/5ND, and rank-5 precedence                     |
|       20 | Out-of-order play        | occupied/suboptimal/no-information and OOO connection redirection          |
|       21 | Ignition                 | multi-play promises and double/triple ignition compositions                |
|       22 | Phantom playable cards   | Scream/Sacrifice/Echo/Composition/Rebellious discard effects               |
|       23 | Charms                   | 4 Charm, Blaze, and Hesitation effects                                     |
|       24 | Unnecessary moves        | reinterpretation as ignition, chop movement, or trash push                 |
|       25 | Priority                 | blind/connection/5/rank/position play order and follow-on connections      |
| max (26) | Max                      | the uncommon extensions collected in the H-Group extras chapters           |

This is the source list of level titles; `H_GROUP_LEVELS` in
`crates/hanabi-search/src/h_group/levels.rs` is its machine-readable version. The
[documentation coverage](h-group-coverage.md) inventory counts each level's
documentation sections.

## Algorithm

1. Reconstruct each historical hand in oldest-to-newest storage order while
   replaying public events.
2. Derive direct clue facts and Level 1 focus at clue time, then run only the
   semantic passes enabled by the selected cumulative profile.
3. Persist invisible clues, chop movement, queued connections, forced
   plays/discards, and must-clue obligations across turns. Connection starts,
   advancement, invalidation, repair, and cancellation are audited by one state
   machine.
4. Keep ambiguous Prompt and layered-Finesse candidates as exact disjunctions:
   every earlier candidate must be a wrong but immediately playable card, and
   one candidate must have the promised identity. Known-trash pushes can span
   adjacent touched trash cards. Level 24's extra Ignition is recognized at clue
   time, before either blind play, and the giver must validate it; downstream
   plays unlocked by these indirect promises contribute to clue value.
5. Intersect those promises with the observer's logical identity sets. The
   planner keeps the resulting constraints symbolic until exhaustive endgame
   enumeration is feasible.
6. Generate only rule-legal convention candidates, apply hard convention
   constraints first, and then project each clue from every player's
   perspective. Outcomes are Clarity-equivalent only when they produce both the
   same promised plays and the same owner-visible superposition on every clued
   card; among those outcomes, unnecessary connections pay a Clarity penalty.
   Broader confusing or stalled multi-step lines also pay complexity penalties,
   even when their nominal outcome is stronger. Lines that leave fewer teammates
   with useful promised actions separately pay a team-action-coverage penalty.
   Play Clues receive no bonus merely for focusing chop. A separate, bounded
   opportunity-cost heuristic penalizes a direct play that draws over an
   available Bluff/Ejection position when the original direct touch could be
   preserved by taking the blind play first. Critical touches are excluded;
   unknown draws are not assigned identities. This is not proof that every
   future clue remains legal, and it is not a blanket bonus for advanced moves.
   Bottom-deck-risk protection is valued separately from this timing cost. Its
   comparison is uniform across clue labels; urgent Saves and Fixes remain
   policy constraints, not exemptions from risk scoring. When two clues protect
   the same cards and establish the same public line, the one that gives owners
   additional playable commitments without broadening any clued identity domain
   or adding connections ranks above the less informative alternative.
7. From Level 8, compare conditional completion schedules for drawing an unseen
   connector now versus letting the next player draw it. Seating order, existing
   first-turn obligations, clue turns, and visible alternative copies of
   successors all matter; simply counting cards per player is insufficient.
   Prefer discarding only when its schedule is faster and the next player can
   give the same non-urgent direct clue after every possible discard identity.
   This is a scheduling heuristic, not an exhaustive convention-line proof.
   Unknown draws and ambiguous own cards stay unknown, and the preference does
   not override plays, repairs, urgent saves, or low-pace constraints.
8. Use the same selected framework for belief constraints, action availability,
   priorities, and predictable continuations.

The current simulator is standard five-suit Hanabi. Rules whose only observable
trigger exists in a non-standard variant remain unreachable until that variant
is represented by `hanabi-core`; they are not guessed from a standard-game
state.

Distribution Clues use one shared recognition path for historical interpretation
and candidate admission. A seating-order schedule compares completion of a known
stack sequence with and without the intentionally duplicated card. This includes
queued plays, not just cards playable immediately, and requires an earlier
completion without inventing missing predecessors. The named interpretation
permits the purposeful duplication under the
[Distribution Clue rule](https://hanabi.github.io/level-8/#the-distribution-clue).
