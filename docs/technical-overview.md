# Technical overview

Hanabi Engine is a deterministic belief-state planner for standard five-suit
Hanabi. For installation and common commands, start with the
[README](../README.md).

## Workspace

- `hanabi-core` implements cards, legal actions, authoritative game state, event
  history, and player-safe observations.
- `hanabi-protocol` reconstructs games from Hanabi Live replay and live-action
  formats.
- `hanabi-search` derives logical knowledge, interprets conventions, and plans
  actions.
- `hanabi-cli` exposes replay analysis and the persistent protocol used by the
  online bridge.

Only Hanabi Live `No Variant` games are currently supported.

## State and knowledge

- `FullState` is simulator truth, including hidden identities and deck order.
- `PlayerView` is everything one player may legally observe.
- `LogicalDeductions` derives convention-free identity domains from direct
  clues, visible cards, and card-count elimination.
- `InformationSet` represents correlated hidden identities and can count or
  enumerate complete consistent worlds.
- `ConventionInferences` stores interpretations such as focus, saves, finesses,
  chop movement, and connection promises separately from logical facts.
- A Finesse card separately retains its convention-compatible physical domain
  and its exact promised identity. For example, a card promised as yellow 1 may
  physically be another card that will successfully blind-play; the connection
  still requires the player to act on the yellow-1 promise.
- Focus is event-local: it marks the card selected by the latest clue and is
  cleared after the next action. The identities and promises established from
  that focus remain locked in, while historical focus stays in the clue log.

Hidden simulator truth is never passed to an action-selection policy.

Logical feasibility uses compact 25-bit identity sets and Hall-capacity
matching. A canonical convention constraint graph intersects per-card domains
and lazily traverses factored, mutually exclusive alternatives for ambiguous
connections and relational `OneOf` claims. Demonstrated branches are resolved
against public history before the graph reaches exact world enumeration.

## Deterministic planning

The engine has one planning path. In openings and midgames, unknown identities
remain symbolic. Every convention-permitted root action receives a lexicographic
semantic tier and a stable within-tier priority derived from convention
semantics and public facts: certain playability or uselessness, newly touched
cards, immediately playable touches, critical-card protection, and oldest-card
protection. Identical input therefore produces identical output without a random
seed or iteration budget.

Hard convention constraints filter the action set. Unless exact search proves
the choice first, every remaining root action is projected, regardless of its
heuristic priority. Continuations follow the convention policy through strategic
choices, leaving unknown draws blank. They stop at unresolved action identities
or clue touches, unavailable perspectives, game completion, or a 32-action
safety bound. These are conditional forecasts, not proofs that a line wins in
every hidden world.

A 4 Charm forecast also stops at `UnknownInterpretation` if a blank card visible
to the reactor could supply an external connector and reduce the required blind
plays below three. Blanks are not proof that such connectors are absent. This
preserves the candidate without crediting its conditional blind play as certain;
diagnostics expose `interpretationBranch` separately from an unresolved
played-card identity.

Priority forecasts use the same uncertainty boundary: a blank in another hand
may contain the connecting card, redirecting the apparent Priority Finesse or
requiring a Load Clue. The forecast stops before the unsupported blind play,
without crediting a success or predicting a strike. The guard checks feasible
identities and ignores cards drawn after the Priority signal; blanks that
exclude the connector do not stop the line.

Conversely, missing nested visibility must not erase a publicly demonstrated
Layered Finesse. A successful off-colour blind play uniquely attributable to an
outstanding delayed colour clue restores the relational connection when the
blind player's hand is blank in that observer projection. The focus identity is
updated from the demonstrated connection; the connector's physical slot remains
subject to normal layered-play resolution. Ambiguous attributions and
already-explained blind plays do not trigger this recovery.

The planner first compares funded progress at the latest shared elapsed-turn
checkpoint, including every retained reveal branch. Additional realized points
and executable commitments precede static convention scores when required clue
funding, protected cards, and safety are preserved. Protected-but-unplayable
cards and speculative finesse opportunities are not executable points. Surplus
tokens cannot by themselves defeat that progress; unfunded continuations cannot
claim it. This applies to clue/discard comparisons too.

Critical Saves must be covered by the required reserve; an already-funded Save
is not charged a second time solely for remaining pending at the cutoff. For
comparison only, an excess funded pending critical Save can account for an equal
protection deficit; it never creates executable points or changes the reported
secured-card count. Clue-cost comparisons include these outstanding Saves, so
delaying protection is not counted as free efficiency. At equal endpoint
progress and no greater completed/pending clue cost, achieving points earlier
without ever falling behind across the shared checkpoints is preferred.

At equal realized progress and executable commitments, a line that spends fewer
clues in every retained branch can win on clue efficiency, provided protection
and required funding do not worsen. Complexity and speculative opportunities
remain later preferences. Full-tail discard-risk totals are comparable only when
their assessed horizons match; an unsearched leaf discard does not supply
strategic evidence against a longer line.

For lines with the same action horizon and stopping reason, the planner also
compares resource dominance within the same policy tier. Otherwise it uses the
stable heuristic ranking, with predicted strikes and the existing root-action
costs (consecutive-Save pressure and foregone useful-touch opportunities) taking
precedence. These costs apply in both endpoint and fallback comparisons rather
than vanishing at an incomparable forecast horizon. These comparisons can
conflict: A can beat B on endpoint resources, B can beat C on heuristics, and C
can beat A. The selector builds a preference graph, retains its top strongly
connected component, and resolves a cycle using the stable ranking. It never
irreversibly eliminates one member of a cycle before considering the other
comparisons. Unambiguous endpoint improvements still win; endpoint summaries are
not claimed to prove strategic dominance. Frontier assessment includes score,
clue tokens, secured future plays, protection of single-visible-copy identities
against bottom-deck risk, exposed critical chops, and blocked clued cards. A
played card counts toward both current score and total secured progress, so
playing a promise does not lose its value. Clued ambiguity is not automatically
a hand blockage: visible predecessor coverage can make every remaining identity
feasible to play soon.

The assessment also records conditional options: visible successors, a successor
on another player's finesse position if that player clues instead of drawing,
possible additional useful touches after a loaded Save recipient draws, and
possible consecutive-Save pressure on the newly exposed chop. Token shortages
increase that pressure. Unknown-draw possibilities use remaining identity counts
and do not assign a particular card, estimate a probability, or assert that a
specific future Finesse/Bluff/Ignition exists. These fields are exposed in the
live diagnostic JSON under `symbolicLine.positionValue`.

A speculative future finesse remains a tiebreaker, not secured progress. The
planner separately records visible, currently playable, unpromised identities
already on finesse position. These are accessible development opportunities, not
guaranteed plays; neither category establishes strict resource dominance.

Among remaining choices, fewer projected strikes precede root heuristics. Other
trajectory metrics break remaining ties. Each line also retains a checkpoint
after one table rotation, exposed as `symbolicLine.firstRotation`. Lines that
eventually stop at different horizons can therefore be compared at the same
elapsed turn without shortening either projection. For play-versus-clue
scheduling, the development heuristic compares known progress, ready positional
access, clue reserves, and exposure; it favors fewer discards when progress and
required funding are preserved. Surplus tokens do not automatically outweigh
development. This is a strategic preference, not an exhaustive proof of
optimality. Clue-versus-clue comparisons can also prefer strictly greater
realized progress at a shared horizon when both lines fund their own evidenced
clue needs and safety does not worsen. Speculative positional access alone
cannot override causal efficiency and Clarity. At equal progress and tokens,
additional protection of an endangered card can outweigh that newly secured
card's waiting slot, but not unrelated hand congestion. These scheduling edges
take precedence over cycles introduced by weaker policy fallbacks. No actual
hidden hand or deck order is used to fill a projection's unknown cards.

When a selected unknown discard is safe under every remaining identity, its
action and token refund are known even though its face is not. Strategic
projections enumerate the possible revealed faces (at most 16 leaves per root),
preserving separate histories and blank subsequent draws. Common actions are
shared in diagnostics; checkpoint comparisons must hold across every branch.
This is exhaustive within the retained domain, not random sampling. If the
branch budget is insufficient, the projection records the safe action and stops
at `SafeDiscardReveal`, without inventing an endpoint. Leaf-policy forecasts
retain each possible immediate post-discard checkpoint without extending another
reveal tree. Inverse-planning certificates retain the conservative frontier. The
bounded leaf horizon is reported; it is not a proof about all future play.
Funding comparisons may count refunds from an already-recorded uninterrupted
play continuation, but not a future clue/discard or a refund beyond an immediate
critical-card/save obligation. Explanations record this separate funding credit.

When every remaining rank is visible or exactly known in the observer's hand,
funded final-plan clues take precedence over surplus known-trash discards. This
includes unclued connectors, not just final 5s; only 5s earn token refunds.

Before attempting an exact endgame, the planner counts worlds only up to
`--exact-world-limit` (4096 by default) and performs a conservative complexity
preflight against `--exact-node-limit` (50000 by default). If the belief is too
large, it stays entirely symbolic.

When both gates pass, the planner enumerates every admitted own-hand and deck
identity assignment and solves through the final turn. Exact recursion groups
worlds by the acting player's complete `PlayerView` and selects one action per
observation group. This avoids strategy fusion: a player cannot act on their own
identity or a future draw before it becomes observable.

Convention-forced continuations collapse to one action. An ordinary known play
predicted by the rollout policy is not a forced root action: the planner still
projects admitted clue alternatives. In particular, holding an ordinary clued
play does not forbid reacting to a Bluff; an unresolved Finesse obligation does.
An ordinary 5 may also wait for an expiring multi-card clue: the clue must
obtain at least two new cards, and the next player's existing play must threaten
to draw over its blind-play anchor. This scheduling preference requires enough
current tokens for the clue and visible urgent needs; it is not a general bonus
for Bluffs or permission to interrupt a forced play. For `perfect-score`, exact
values compare perfect worlds first, then total official score, fewer
strikeouts, and reachable score ceiling. `expected-score` compares total score
first. If the node ceiling is reached, partial exact results are discarded and
the symbolic result is used.

Planning details report the `symbolic` or `exact` phase, bounded world count,
exact node count (including abandoned work), `exactStatus`, structured root
preferences, and exact action values when available. Exact proofs bypass unused
symbolic continuations. The library's `analyze_position_with_control`
additionally supports a request-wide cooperative deadline, cancellation token,
and work limit; interruption returns an error rather than comparing incomplete
candidates. See [architecture](architecture.md#bounded-requests) for the atomic
compiler checkpoint limitation.

## Convention architecture

`SupportedConvention` is the user-facing registry. `none` uses direct logic
only. `h-group` requires a cumulative level from 1 through 25, or `max`, which
is treated as effective level 26. `H_GROUP_LEVELS` is the machine-readable
catalog and `H_GROUP_RULESET_REVISION` pins the implemented documentation. See
the [section-by-section H-Group coverage audit](h-group-coverage.md) for the
pinned 357-section inventory and its enforcement rules.

`SupportedConvention::analyze` returns one `ConventionAnalysis` containing:

- typed convention inferences;
- an ordered candidate list with structured semantic values and admission
  reasons;
- a typed rejection reason for every excluded legal clue;
- preferred and convention-forced actions; and
- hard identity constraints for exact endgame planning.

H-Group uses shared internal boundaries to keep these answers consistent:

- `PerspectiveProjector` reconstructs what another player could know.
- `EpistemicState` makes observer-owned identity domains and their provenance
  explicit without exposing simulator truth; action obligations stay in the
  canonical convention state.
- `HistoricalView` prevents future identity reveals from changing old moves.
- `HGroupTurnContext` exposes explicit pre-event and post-event facts, with an
  `ActorBeliefBefore` projection for knowledge belonging to the actor.
- `ConnectionManager` owns the auditable Prompt/Finesse lifecycle.
- the provenance ledger, implemented by `ProvenancedCardSet`, gives every
  materialized clue, protection, play, and chop-move fact one or more event,
  rule, or `PromiseId` sources. Cancelling a promise atomically retracts only
  its own consequences.
- `ClueInterpretationPlan` is the single primary precedence decision for Play,
  Save, Fix, 5 Chop Move, and Stall meanings.
- typed effects update a `ConventionJournal` incrementally: signals preserve
  provenance, while relational `ConventionFacts` indexes only current truth.
- one executable rule registry dispatches historical and hypothetical events in
  the same semantic order; rule phases and dependencies are validated.
- `ConventionCardState` exposes compact materialized indexes backed by the
  provenance ledger rather than independently maintained truth sets.
- owner knowledge is compiled into an ordered, provenance-indexed
  `CardKnowledgeEffect` program. Effects are attributed when each semantic
  mutation occurs and partitioned into their causal public transitions. A pure
  reducer projects identity restrictions, exact promises, typed fact changes,
  and blind-play obligations; no final-note source guessing remains. Named
  compiler passes make precedence explicit and keep Good Touch, transfer,
  connection, focus, forced-play, and save inference from mutating the same card
  through unrelated ad hoc loops.
- Declined-alternative inference handles a constrained form of retrospective
  reasoning: when a direct one-for-one clue is chosen over a uniquely stronger
  legal Finesse, Good Touch and Efficiency can prove which identity made the
  stronger clue unavailable. The deduction records both actions as provenance
  and does not assume that every unchosen engine-preferred move is informative.
- one canonical owner epistemic read model separates logical identities from
  convention identities and derived classifications. Production diagnostics and
  the expert superposition regression consume that model directly.
- `ActionSchedule` joins direct plays, connection responses, forced plays, and
  required discards behind one read boundary. `StackTimeline` distinguishes
  clue-time, current, and before-player playability.
- `IdentityClaims` is the common observer-safe Good Touch closure boundary;
  exact and relational `OneOf` claims cannot be conflated by individual
  consumers.
- shared identity and hand modules give clue givers, recipients, hypothetical
  projection, and planning one definition of playability, trash, focus, chop,
  and finesse position.
- `ConventionRequirements` applies mandatory semantics before numeric strategy
  priorities, while `ConventionPolicyTier` preserves that ordering at the
  planner boundary.
- `LineOutcome` retains promised actions, protected cards, known trash, and
  connections so strategic comparisons operate on semantics before scores.
  Teamwork compares public action coverage and protection; Clarity compares
  owner-relative promised actions and the identity superpositions on every clued
  card. Clue efficiency counts cards obtained, separately from already-clued
  successors that become playable automatically. Immediate bottom-deck-risk
  credit excludes hands occupied by an existing playable obligation; merely
  touching a card is not evidence that it would otherwise be discarded. Later
  risks belong to projected continuations. This strategic credit is separate
  from semantic strength and cannot grant permission to interrupt a promised
  play. Early-Save waiting penalties do not apply when the clue gives the
  recipient a newly playable touched card.
- `LineOutcome` causality comes from transition deltas, not by mining the
  explanation signal journal or diffing unrelated observer reconstructions.
- candidate primary-meaning checks, signal inspection, hazard checks, and
  strategic comparison reuse a lazy `TeamConventionSnapshot` for one coherent
  hypothetical public position.
- every production transition retains an exact compact delta of added and
  removed materialized card facts plus owner-knowledge effects. Per-rule
  proposals cover explanation signals, promise transitions, and exact card
  replacements.
- connection promises have stable IDs and durable origin metadata rather than
  being inferred later from whichever card sets survived.
- every possible Play identity of a clue retains its own connection steps and
  conditional Fix obligation until an observer can resolve the branch. The
  immutable connection planner distinguishes pre-clue Prompt candidates from
  cards newly touched by the clue, then commits one canonical action schedule.
- clue selection has explicit semantic-admission, recipient-assessment, and
  causal outcome-ranking stages.
- Convention-admissible Fix alternatives compare recipient-visible negative
  information using active promises, likely play timing, criticality, and future
  clue economy before applying the color-over-rank tie-break.
- `HGroupActionSet` is the canonical action analysis used by selection,
  candidate generation, priorities, safety checks, and continuation detection.
- otherwise-equivalent candidates use a typed `ConditionalPlan` of
  observer-relative `ProjectedAction` nodes. The public blank-card line is a
  summary of this plan; projected steps are not authoritative replay events.
- mutually exclusive ordinary and empathy readings are retained as correlated
  whole-state interpretation hypotheses until actor obligations select the
  applicable reading.

See [H-Group architecture](architecture.md) for invariants and extension rules,
and [H-Group convention interpreter](h-group.md) for the level matrix.

The convention-free fallback plays the oldest certainly playable card. If
discarding is legal, it discards the oldest certainly useless card or otherwise
the oldest card. At full clue tokens it blind-plays the newest card. It never
gives or interprets clues.

## APIs and command line

Turn `N` is the position after `N` completed actions; turn zero is the initial
deal.

Replays can specify either an explicit `deck` or a canonical Hanabi Live `seed`
such as `p4v0s1`, alongside `players`, `actions`, and optional `options`. Seed
generation supports No Variant (`v0`) and 2–5 players; the seed's player count
must match `players`. Custom or legacy seed strings are not supported. An
explicit deck takes precedence over seed metadata, preserving custom deals. The
loader materializes the deck once, so downstream replay APIs are unchanged.

The seeded shuffle reproduces Hanabi Live's CRC64-ECMA hashing, Go's legacy
`math/rand` generator, and ascending swaps (including the first RNG call). It
requires neither Go nor a network connection. Compact, fixed full-deck golden
tests retain all five original export orders independently of generation.

```sh
cargo run --release -p hanabi-cli --bin hanabi-engine -- \
  analyze /path/to/replay.json --turn 17 \
  --convention h-group --h-group-level max \
  --objective perfect-score
```

Applications with a legal `PlayerView` can use the library facade:

```rust
let result = hanabi_search::analyze_position(
    &view,
    hanabi_search::SupportedConvention::None,
    hanabi_search::PlannerConfig {
        objective: hanabi_search::PlanningObjective::PerfectScore,
        exact_world_limit: 4_096,
        exact_node_limit: 50_000,
    },
)?;
```

The same closed convention enum is used by the library, CLI, and live bridge, so
persisted selections and match dispatch remain exhaustive.

Replay analysis defaults to the convention-free policy and the `expected-score`
objective; H-Group analysis must specify both `--convention h-group` and
`--h-group-level`. The live commands instead default to H-Group `max` and
`perfect-score`. Add `--include-planning-details` to a live command to receive
the diagnostic action envelope used by the bridge.

## Hanabi Live bridge

The Python launcher owns authentication, the WebSocket, invitations, and
reconnection. Small bridge modules separately own per-table state, persistent
engine processes, and trace recording. A persistent `hanabi-engine live-session`
process reconstructs a player-safe `PlayerView` from newline-delimited updates
and returns one action. `live-action` is the one-shot equivalent used for
testing and snapshot reproduction.

Before connecting, the launcher validates `hanabi-engine protocol-info`: a JSON
handshake naming `hanabi-live-session`, version 1, and required capabilities. It
no longer infers compatibility from help text. Action submission validates table
generation, turn, actor, terminal state, and duplicate status under the same
lock as sending; updates cannot invalidate a result in between the check and
send. This deliberately holds the lock through the bounded transport send.
Action-only responses do not construct unused diagnostic JSON.

Live play defaults to H-Group `max` and the `perfect-score` objective. A failed
engine session is rebuilt from the complete scrubbed snapshot. Reconnection
reattends ongoing tables, while `Ctrl+C` and `SIGTERM` stop cleanly.

Each launcher run writes player-safe traces, including configuration, scrubbed
snapshots, engine requests and responses, and result status, to
`logs/hanabi-live/` in the repository unless `--trace-dir PATH` or
`HANABI_TRACE_DIR` names another directory. Credentials and hidden identities
are not logged.

The launcher accepts exact world/node limits, convention and H-Group level,
objective, engine path and timeout, server URL, trace directory, and debug
logging; `python scripts/hanabi_live_bot.py --help` lists them, and the
[README](../README.md#try-the-bot-on-hanabi-live) lists their environment
variables. At the table, `/level 3` changes that game's cumulative level and
`/level` reports it.

## Development and CI

Install Node.js/npm and run `npm ci` once before running `scripts/check.sh`. The
script runs `npm run format:check` across all Prettier-supported files in the
repository, using `prettier.config.mjs` and respecting `.gitignore`. Use
`npm run format` to apply formatting. Rust remains covered by `cargo fmt`.

The workspace uses Rust 2024 and supports Rust 1.100 or newer.
`scripts/check.sh` is the single entry point for the checks GitHub Actions runs:
formatting, build, Clippy, the nextest suite, doctests (nextest does not run
them), warning-free rustdoc, Hawk dead-code analysis, and the Python checks. Run
`scripts/check.sh --help` for its modes, and see [testing](testing.md) for the
slow tier, known failures, and what CI does and does not cover. Pinned tool
versions (MSRV toolchain, Hawk and its toolchain, cargo-nextest) live in
`.config/tool-versions.env`, which `check.sh` and CI both read.

Compatibility tests use the sibling `hanabi-live` repository when available and
skip only those cross-repository assertions when it is absent.

The ordinary suite keeps representative full-game rollouts for Levels 1, 10, and
Max. `scripts/check-exhaustive.sh` runs the independently scheduled full-game
matrix for every cumulative profile; CI runs it in a separate job. Rust test
binaries use `opt-level = 2` while retaining debug assertions and overflow
checks.

The five curated replays (`game-p4v0s415.json`, `game-p4v0s9.json`,
`game-p4v0s2.json`, `game-p4v0s3.json`, and `game-p4v0s1.json`) are listed in
`crates/hanabi-protocol/tests/fixtures/expert-manifest.json`. The first four are
action-parity oracles: the planner must choose the fixture action at every
reviewed position. `p4v0s1` is checked for legality only. Their decks are
specified by seed; custom replay tests can still use explicit decks.

The Python checks run `ruff format --check` and `ruff check` (configured in
`ruff.toml`), `ty check` (pinned in the development requirements; `ty.toml`
checks every script and test module against Python 3.10),
`python -m compileall scripts`, and the `unittest` suite. The bridge tests are
split into `scripts/tests/test_hanabi_live_{bot,engine,game,trace}.py`, and
shared script helpers live in `scripts/repo.py`. Ruff's `ANN` rules reject any
function with a missing parameter or return annotation.

The workspace also enables Rust's `dead_code` and `unreachable_pub` lints. Hawk
treats the `hanabi-engine` binary declared in `hawk.toml` as the shipped product
and fails CI for public items that are dead across that closed world.
Visibility-narrowing suggestions remain an optional manual audit because
integration tests can legitimately require public APIs. Hawk and the toolchain
embedded in its Linux release binary are pinned in `.config/tool-versions.env`
because Hawk uses version-specific compiler internals.
