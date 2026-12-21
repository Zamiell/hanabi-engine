# Future-card quality

Source: the user's September 15, 2026 review of the p4v0s1 opening, not an
additional H-Group convention or a new clue-admission exception.

## Comparison

The endpoint evaluator retains the quality of each distinct secured future
identity instead of treating all secured cards as interchangeable:

- Prefer lower ranks, and fewer missing predecessors within a rank.
- Prefer a visible next card when rank and predecessor distance match.
- A 3 with two missing predecessors outranks a 4 with one missing predecessor.
- A 4 with at most one missing predecessor and its visible 5 outranks that
  distant 3. A 3 with at most one missing predecessor remains above it.

These are ordered categories, not additive point weights. The near-4 category
also includes zero missing predecessors so improving its accessibility cannot
make it worse. "Missing" means neither played, secured, nor visible from the
planning player's view. It is not a predicted number of turns. Unknown cards and
draws are not silently assigned identities to make a chain accessible.

The collection of future cards is sorted and compared pairwise. One excellent
promise does not numerically cancel out a weaker second promise. This quality
comparison participates in endpoint dominance when the two lines have equal
current score and equal numbers of secured future identities. Existing score,
token, danger, blockage, and opportunity comparisons remain; quality cannot
block converting a secured card into a point or substitute for an extra play.

## Reviewed opening

The reviewed position is p4v0s1 at #1; later fixture revisions kept the opening.

| Line    | Protected future card | Missing predecessors | Visible successor |
| ------- | --------------------- | -------------------: | ----------------- |
| 3 Bluff | p3                    |                    1 | p4                |
| 3 Bluff | r3                    |                    2 | None              |
| 4 Charm | b4                    |                    1 | None              |
| 4 Charm | g4                    |                    3 | None              |

The Charm cannot be declared endpoint-superior merely because it has an extra
counted protected risk or a visible successor to its b1 play: its future cards
are weaker. No clue bonus, seed condition, or fixture change supports this
ordering.

Tests cover the ordering, the visible-5 reversal, and the actual four cards and
distances from the reviewed replay.

The [September 15 report](history/future-card-quality-2026-09-15.md) records the
original scores and validation.
