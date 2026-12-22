# Refactoring audit

Each section records one full-codebase audit as a checklist. Items name the
files, the change, the reason, and the expected impact. Refactors must preserve
behavior; items that would change behavior are listed separately under "Defects
and review questions".

The architectural history of completed refactors lives in
[`docs/refactor-history.md`](docs/refactor-history.md).

## 2026-12-20

Scope: every tracked file except fixture JSON bodies (all of `crates/`,
`scripts/`, `web/`, `docs/`, `.github/`, `.config/`, manifests, and top-level
documents). Claims were checked against the code with grep and caller counts;
the highest-impact claims were re-verified by hand.

Path abbreviations: `core/` = `crates/hanabi-core/src/`, `protocol/` =
`crates/hanabi-protocol/src/`, `cli/` = `crates/hanabi-cli/src/`, `search/` =
`crates/hanabi-search/src/`, `h_group/` = `crates/hanabi-search/src/h_group/`,
`recognition/` = `h_group/recognition/`, `htests/` = `h_group/tests/`.

### Defects and review questions found during the audit

These are not behavior-preserving refactors. Each needs a fix (with a regression
test) or a decision before the related refactor proceeds.

- [x] **CLI omits documentation links for two move kinds.** Files:
      `cli/explain.rs:242-260`, `search/h_group.rs:521-532`. Change: replace the
      source-text parser with `HGroupMoveKind::documentation_url()` (see the
      cross-cutting move-kind item). Why: `convention_url` only accepts a URL on
      the doc line immediately before the variant, so `UnrevealedBluff` and
      `PermissionToDiscard` (URL one line higher) return `None` and their
      `semanticEvidence.documentation` is missing.
      `htests/architecture.rs:14-46` parses the same source differently and
      passes. Impact: medium.
- [x] **p4v0s3 parity test checks an archived fixture.** Files:
      `search/h_group/tests.rs:83-88`, `htests/replay.rs:3903-3906`,
      `htests/architecture.rs:4-11`. Change: have the parity harness load
      `game-{seed}.json` from the manifest itself. Rename
      `expert_replay_p4v0s3()` to `p4v0s3_before_turn1_purple()` for the 24
      position tests pinned to it, and fix the `expert_replays()` labels. Why:
      since 445e8d6 `fourth_expert_replay_matches_engine` checks the manifest's
      `p4v0s3` contract against `game-p4v0s3-before-turn1-purple-revision.json`.
      The active `game-p4v0s3.json` gets no parity check. Record the new result
      in the known-failure baseline. Impact: high.
- [x] **Good Touch filter never enforces its documented exception (needs
      review).** Files: `h_group/interpretation.rs:117-121,473-481`. Change:
      decide whether the comment's rule should be implemented. If not, delete
      `conditional_connection_cards` and the comment. Why:
      `(!conditional.contains(c) || promptable.contains(c)) && promptable.contains(c)`
      simplifies to `promptable.contains(c)`, so the set never affects a result.
      Implementing the comment would change behavior, which is a convention
      question. Impact: medium. Status (2026-12-22): deleted; no decision was
      needed. The rule is already enforced by `active_invisibly_clued`, which
      counts only the first card of a Finesse as promptable.
- [x] **Review anchors are mostly stale because of format-only changes.** Files:
      `scripts/replay_reviews.py:14-37`, `docs/replay-reviews/README.md:14-19`.
      Change: hash a normalized position (decoded actions plus the materialized
      deck, players and options) instead of raw fixture JSON. Check
      `historicalFixture` entries against that fixture. Re-anchor only after
      verifying each entry. Why: only 22 of 133 anchored entries match any
      fixture. Format-only commits 658266e and 87e721e turned p4v0s2 anchors
      STALE (confirmed: 3 of 4 anchored p4v0s2 reviews show STALE), so STALE has
      stopped protecting rulings. Impact: high.
- [x] **Four whole-replay parity tests run nowhere routinely.** Files:
      `.github/workflows/ci.yml:92-104`, `AGENTS.md` (Validation),
      `docs/testing.md:32,53-56`, `docs/technical-overview.md:449-452`. Change:
      move the exclusions into a named nextest profile or a checked-in
      known-failures file. Have CI call `scripts/check.sh --slow`. Correct the
      docs, which claim CI provides full validation and that all five replays
      are parity oracles (p4v0s1 is legality-only). Why: CI runs a raw
      `cargo nextest --profile slow`, which AGENTS.md forbids, with an inline
      exclusion list, so `workflow.py ci` cannot report these tests. Impact:
      high.
- [x] **p4v0s415 review boundary disagrees across sources (needs review).**
      Files: `docs/testing.md:187,211-221`,
      `crates/hanabi-protocol/tests/fixtures/expert-manifest.json:2-8`,
      `htests/replay.rs:3535`, `docs/history/audit-implementation.md:62-63`.
      Change: confirm the actual boundary with the user, then make all four
      agree. Why: testing.md says the review covers moves through 36. The
      manifest says every move (`reviewedThrough: null`). The test comment says
      "through turn 46". Impact: medium. Status (2026-12-22): the user asked to
      mark the replay as not reviewed at all; the manifest, docs and tests now
      say so.
- [x] **Manifest `checks` field is never executed.** Files:
      `htests/replay.rs:3400-3458`, `expert-manifest.json`. Change: add a fast
      test that runs `replay.replay()` for every entry whose `checks` contains
      `legality`. Dispatch the parity tests on `checks` instead of asserting the
      two-check form. Why: p4v0s1's `["legality"]` contract is never read.
      Impact: medium.
- [x] **Ledger lists a deleted regression test.** Files:
      `docs/replay-reviews/p4v0s9.json:269`. Change: move
      `planner::tests::reviewed_occupied_recipient_does_not_need_unextended_play_acceleration`
      (deleted in bf4e107) to `removedRegressions`. Add the ledger validator
      below. Impact: low.
- [ ] **Known-failure baseline names renamed or deleted tests.** Files: the
      recorded baseline (`scripts/workflow.py known-filter`). Change: re-record
      the baseline from the next full run. Why: it lists
      `third_replay_move_forty_uses_green_to_advance_the_final_stack` and two
      deleted `planner::tests::reviewed_turn_*` tests. Impact: low. Status
      (2026-12-21): not done: re-recording the baseline needs a full
      `scripts/check.sh --full` run.
- [x] **Usage text is wrong for the wasm build.** Files:
      `cli/main.rs:22-31,647-678`. Change: format the usage text from
      `DEFAULT_EXACT_*` and `MAX_MOVE_TIME_MS`, and remove the stray blank lines
      that split the command list. Why: it hard-codes "1–120000", but
      `MAX_MOVE_TIME_MS` is 1,800,000 on wasm. Impact: low.

### Cross-cutting: hanabi-core helpers and constants

Each item replaces open-coded copies across `hanabi-core`, `hanabi-protocol`,
and `hanabi-search`.

- [x] **Export the game-rule constants and `hand_size`.** Files:
      `core/state.rs:9-13,757-759`,
      `protocol/hanabi_live_online.rs:12-13,253,349,398,416-418`,
      `h_group/{turn_context.rs:22,play_order.rs:20,52,history_reducer.rs:236,inverse_planning.rs:383}`,
      `recognition/order_chop.rs:135-139`. Change: make `hand_size(players)`,
      `STANDARD_DECK_SIZE`, `MIN_PLAYERS` and `MAX_PLAYERS` public. Add
      `MAX_SCORE` (25) and `IDENTITY_COUNT` (25). Replace the protocol's private
      copies, the literal `3` strikes, `25` and `50`, and
      `search/information_set.rs:8-9`. Why: the hand-size rule is written 8
      times. The score literal appears in at least 10 places (`planner.rs` ×6,
      `h_group.rs:1245`, `draw_distribution.rs:25`). Impact: high.
- [x] **Add `PlayerView::stack_heights() -> [u8; 5]`.** Files: about 22 sites,
      e.g. `search/baseline.rs:36-39`, `planner.rs:1516,3192`,
      `h_group/interpretation.rs:655,930,1005,2124,3108,3469`,
      `strategic_value.rs:125,455,774`, `action_schedule.rs:442`,
      `efficiency.rs:42`, `constraint_graph.rs:91`. Change: one core accessor
      (plus the `FullState` equivalent). Why: removes 22 copies of
      `u8::try_from(len()).expect(..)` that use five different messages. Impact:
      medium.
- [x] **Add rank navigation: `Card::successor()`/`predecessor()`,
      `Rank::from_number`, `Suit::from_index`, `Card::from_index`.** Files: 65+
      `Rank::ALL[..]` index sites (e.g. `h_group.rs:1049,1317`,
      `interpretation.rs` ×15, `interpretation/knowledge.rs` ×8,
      `frontier_value.rs:54-64,402-421`, `recognition/bluffs.rs:85,160`,
      `recognition/extras.rs:1370,1409`, `history_reducer.rs:1988,2402`),
      `protocol/hanabi_live.rs:590-610`,
      `protocol/hanabi_live_online.rs:716-736`. Change: add the methods in
      `core/card.rs`, plus a `connectors(suit, height, rank)` iterator. Why:
      hand-written index arithmetic can panic at height 5 (`bluffs.rs` indexes
      at `:85` before guarding at `:160`). The protocol carries two identical
      5-arm suit and rank matches. Impact: medium.
- [x] **Add seat helpers.** Files: `PlayerId::new(x.try_into().expect(..))` at
      `core/state.rs:313`, `core/view.rs:190`, `recognition/extras.rs:1414`,
      `late_game.rs:76,1232,1427`;
      `PlayerId::new(u8::try_from(..).unwrap_or(0))` at
      `special_discards.rs:73,135,175` and `extras.rs:1415`; 26
      `(a + n - b) % n` sites. Change: use `PlayerId::from_index` everywhere.
      Promote `recognition/extras.rs:20 cyclic_distance` to shared
      `seat_distance`, `previous_player`, `players_after(p, n)` and
      `turns_until` (0 maps to a full round). Why: three mutually inconsistent
      conversions; `unwrap_or(0)` silently redirects to seat 0. Impact: medium.
- [x] **Add `ObservedEvent` accessors.** Files:
      `history_reducer.rs:153,521,1034,1059,592`, `hypothesis.rs:113`,
      `chop_safety.rs:60,242`, `tempo.rs:708`, `extras.rs:513`,
      `hand.rs:128-148`, `decision.rs:675`. Change: add `actor()`,
      `acting_player()` (excluding `Drew`), `lost_identity()` (discard or
      misplay) and `last_action(history)`. Why: 7 hand-written actor matches, 8
      lost-card matches and 4 "previous non-draw" searches. Impact: low.
- [x] **Add copy-counting helpers.** Files: `symbolic_line.rs:784-791`,
      `frontier_value.rs:17-45`, `hand.rs:108-117`, `positional_value.rs:86-98`,
      `projection_requirements.rs:148-163`, `private_policy.rs:117-132`,
      `planner.rs:1530`,
      `recognition/{advanced.rs:113,285, tempo.rs:413,815, extras.rs:887, late_game.rs:488,650}`.
      Change: add `discarded_copies`, `visible_copies`, `unseen_copies`,
      `is_last_copy` and `copies_removed_before(view, turn, identity)`. Why:
      about 14 variants that count subtly different places (`positional_value`
      omits stacks), with undocumented `+1 >=` vs `+1 ==` differences. Impact:
      medium.
- [x] **Keep one "highest reachable rank per suit" implementation.** Files:
      `search/planner.rs:61-80`, `search/baseline.rs:47-62`,
      `h_group/efficiency.rs:7-23`. Change: one core helper that takes stack
      heights and discards. Why: three implementations with three indexing
      schemes. Impact: medium.
- [x] **Add `Display for Clue`, `Clue::is_color()`, and a short card label.**
      Files: `cli/main.rs:257`, `cli/explain.rs:181,200-218`,
      `cli/narrative.rs:22-24,153`, `htests/snapshots.rs:951-968`,
      `crates/hanabi-protocol/tests/seeded_decks.rs:63-67`, 22
      `matches!(clue, Clue::Suit(_))` sites. Change: add the trait and methods.
      Delete `narrative::card_name`, which duplicates `Card`'s `Display`. Why:
      three copies of clue formatting and three suit-letter tables. Impact: low.
- [x] **One clue-facts fold over history.** Files:
      `core/state.rs:590-595,912-929`, `h_group/chop_safety.rs:207-226,276-292`,
      `inverse_planning.rs:407-420`. Change: a shared
      `record_clue`/`clue_facts_from(history)` helper. Use
      `ClueFacts::is_untouched()` for `chop_safety::positively_clued` and
      `decision.rs:1685-1692,1815-1820`. Why: the touched → positive, untouched
      → negative loop is written five times. Impact: low.
- [x] **Add `ClueFacts::pins(identity)`.** Files: `h_group.rs` ×8 (e.g.
      1644,1842,2063,2426), `decision.rs:1840,1985`, `history_reducer.rs`,
      `interpretation/knowledge.rs`, `recognition/extras.rs:1772`. Change: add
      the method. Why: `identity_mask() == 1 << identity.index()` exposes the
      bit layout at 12+ sites. Impact: low.
- [x] **Promote the identity lookup to `PlayerView`.** Files:
      `h_group/identity.rs` (`identity_of`, 163 call sites),
      `planner/majority.rs:80,375,476`. Change: add `PlayerView::identity(card)`
      in core. Why: hand-rolled `hands.flatten().find(..)` chains. Impact: low.

### Cross-cutting: hanabi-search shared helpers

- [x] **One `touched_cards(view, target, clue)` helper.** Files: about 39
      production sites in 13 files, including private copies at
      `h_group/same_move.rs:28` and `symbolic_line.rs:921` (blank-aware;
      document why it differs), `decision.rs:790,1501,2682`,
      `candidate_pipeline.rs:86,182,205,386`, `interpretation.rs` ×8,
      `principle_validation.rs:197,290,430,463`, `clue_outcome.rs:47,67`,
      `strategic_value.rs:531,577,881`; 14 more in tests. Change: one
      `pub(crate)` helper, computed once per proposal in
      `candidate_pipeline::validate_proposals`. Why: the most-duplicated filter
      in the crate, recomputed 3-4 times per proposal on the admission hot path.
      Impact: high. Status (2026-12-21): done: `hand::touched_cards` replaces
      the open-coded filters (`symbolic_line` and `same_move` keep documented
      variants), and `candidate_pipeline::validate_proposals` computes each
      proposal's touched cards once for its reading checks.
- [x] **Add `IdentitySet::single()`, `from_facts(&ClueFacts)`, `insert` and
      `all_nonempty(pred)`.** Files: 41
      `(len()==1).then(|| iter().next()).flatten()` sites (e.g.
      `decision.rs:1399,1484,1700`, `claims.rs:36,101,110`,
      `frontier_value.rs:197,229,715`, `history_reducer.rs:1438,1595`,
      `epistemic.rs:130`), 59 `IdentitySet::from_mask(x.identity_mask())` sites,
      fold-to-mask at `interpretation/knowledge.rs:1260,1326,1516,1987,2041`,
      `strategic_value.rs:837` (`expect("singleton")`), and 15
      `!set.is_empty() && set.iter().all(..)` sites. Change: add the methods.
      Use the existing `FromIterator` (`information_set.rs:91`), and delete
      `h_group.rs:2814 identity_set`. Why: three spellings of "exactly one
      identity" drift apart. Impact: medium.
- [x] **Give `HGroupMoveKind` family predicates and `documentation_url()`.**
      Files: finesse-family lists at `h_group.rs:2736`, `decision.rs:637,1906`,
      `constraint_graph.rs:126`, `facts.rs:92`,
      `compiled_line.rs:60-68,204-222,284-288`,
      `interpretation/knowledge.rs:594`, `history_reducer.rs:2865` (deliberately
      omits `HiddenFinesse`), `recognition/late_game.rs:1621`,
      `recognition/extras.rs:644,1259`, `advanced_bluffs.rs:184,698`,
      `order_chop.rs:52`, `tempo.rs:851`; Ignition lists at
      `interpretation.rs:2464`, `decision.rs:2161`; Debug-string matching at
      `candidate_pipeline.rs:128-136` and `cli/narrative.rs:317,426,500,521`;
      `htests/architecture.rs:13-46`; `cli/explain.rs:242-260`. Change: add
      `const fn` predicates (`is_basic_finesse`, `is_connection`,
      `is_bluff_form`, `is_ejection`, `is_discharge`, `is_ignition`), plus
      `display_name()`, `documentation_url()` and `ALL`. Use a predicate only
      where a site's list matches the family exactly; keep explicit `matches!`
      elsewhere. Remove the `include_str!` of `h_group.rs` from the CLI and wasm
      binary. Why: overlapping lists in 15+ places already differ (for example
      `compiled_line` omits `ChopMoveIgnition`).
      `format!("{kind:?}").ends_with(..)` makes admission depend on variant
      names. Impact: high. Status (2026-12-21): done: `ALL`, `display_name()`,
      `documentation_url()`,
      `is_basic_finesse`/`is_connection`/`is_bluff`/`is_ejection`/`is_discharge`,
      no Debug-string matching, no `include_str!` of `h_group.rs`, and
      `is_ignition` (moved from `interpretation_resolution`, the whole family).
      `decision/endgame.rs`'s multi-action list omits `Ignition` and
      `UnnecessaryIgnition`, and `compiled_line.rs`'s lists are narrower still,
      so those keep explicit `matches!`.
- [x] **Add `HGroupInferences::card(id)`, `is_forced_play(id)` and
      `has_forced_play()`.** Files: 132 `find(|x| x.card == …)` sites (e.g.
      `prospective.rs` ×10, `decision.rs` ×13); forced-play scans at
      `decision.rs:1209,1520,2422,1074,2272,2331,2887`. Change: add the
      accessors on `model.rs:369`. Why: linear scans written out in full
      everywhere. Impact: medium.
- [x] **Use `ConnectionManager::active()` and `actor_has_active()`.** Files: 35
      `iter()` + `is_active` scans, e.g.
      `history_reducer.rs:416,428,474,699,1210,1356,2831,3295`, `model.rs:471`,
      `information_value.rs:84`, `perspective.rs:375`, `line_state.rs:237`.
      Change: use the existing accessors (`connection.rs:294`). Add
      `active_starting_with(actor, card)`. Why: `is_active` is itself O(n), so
      these scans are quadratic and hide intent. Impact: low.
- [x] **Name the action-priority and clue-score ladders.** Files:
      `decision.rs:36,1606,1633-1657,2321-2394,2441,2482,2502,2729,2787`,
      `candidate.rs:323,333,349`, `draw_distribution.rs:25,51,54,110,424`,
      `interpretation.rs` (about 35 literals: 330 ×5, 390 ×2, 450, 600, …).
      Change: one documented `priority` const block and one `clue_score` const
      block. Better still, have `draw_distribution` return a typed preference
      that `decision.rs` encodes. Why: cross-tier ordering is encoded only by
      scattered literals and comments, and `draw_distribution`'s `101 + score`
      silently depends on `decision.rs`'s `100 + score`. Impact: medium.
- [x] **Replace string principle names with an enum.** Files:
      `search/convention.rs:228-243`,
      `h_group/principle_validation.rs:11-27,207-233,313,470`,
      `symbolic_line.rs:308` (`== "responseSafety"`),
      `projection_requirements.rs:16,351`. Change: add a `CluePrinciple` enum
      with `as_str()` for JSON, and named fields in place of `[_; 3]`. Reconcile
      `Option<[CluePrincipleCheck; 3]>` with `Vec<CluePrincipleCheck>`. Why:
      production code branches on a string compare and on array position.
      Impact: medium.
- [x] **Type the remaining stringly diagnostics.** Files:
      `search/planner.rs:784-813` (`ComparisonBasis.stage`, 10 literals),
      `candidate.rs:255-258`, `convention.rs:283` (`recognition: &'static str`).
      Change: add `ComparisonStage` and `ClueRecognition` enums with `as_str()`.
      Impact: low.
- [x] **Index `HistoricalView::identity`.** Files:
      `h_group/turn_context.rs:21-86`. It has about 60 callers in
      `history_reducer.rs`, plus `h_group.rs:1854,2619` inside per-card filters.
      Change: precompute a per-view `CardId → (draw turn, owner, identity)`
      table. Measure before and after. Why: every call scans all of history, and
      it runs inside hand × card loops on the replay hot path. Impact: medium.
- [x] **Back `CardSet` with a `u64` bitset.** Files:
      `h_group/ledger.rs:116-142`, `model.rs:28`. Change: replace the `HashSet`.
      Why: `mask()` folds a hash set at least twice per entry and once per rule
      (`rule_engine.rs:79,131`), and `protected_cards` allocates repeatedly.
      Standard games have at most 50 IDs. Impact: medium.
- [x] **Replace stale `#[allow(clippy::…)]` with `#[expect]`.** Files: 107
      `allow(clippy` sites. Known-stale examples:
      `interpretation.rs:43,939,2989,3459`,
      `interpretation/knowledge.rs:1450,1520,1673,1769,1843,2010`,
      `clue_outcome.rs:36`, `history_reducer.rs` (`reduce_draw`),
      `h_group.rs:851,1087`,
      `recognition/{bluffs.rs:10, advanced.rs:301,510, special_discards.rs:8, tempo.rs:543, trash.rs:264, late_game.rs:697, extras.rs:537,736}`.
      Change: delete the stale allows and convert the rest to `#[expect]` (MSRV
      1.100 supports it). Why: stale allows hide future violations, and `expect`
      reports itself once it is unneeded. Impact: low. Status (2026-12-21):
      done: no `allow(clippy` remains; the last three (`cli/explain.rs` ×2,
      `htests/replay/p4v0s1.rs` ×1) are fulfilled `#[expect]`s.
- [x] **Shared bounded and two-generation caches.** Files:
      `history_reducer.rs:79-109` (`Checkpoints`), `h_group.rs:900-945`
      (`ReplayMemo`), `inverse_planning.rs:49-57,284,344,568`,
      `prospective.rs:188-228,388-399,585-620,704-736`. Change: add a generic
      `TwoGenerationCache<K, V>` and a bounded FIFO cache backed by a hashed
      map. Why: the two-generation logic is written twice with drift (`>=` vs
      `limit / 2`). Six linear `Vec<(K, V)>` caches use `remove(0)`. Impact:
      low. Status (2026-12-21): done: `cache.rs` adds `BoundedFifo` (the three
      `inverse_planning` caches, same oldest-first eviction without `remove(0)`)
      and `TwoGenerationCache` (the replay memo, with its exact policy, and the
      reducer checkpoints at the same 4,096-entry generations; checkpoints no
      longer rotate when overwriting a present key, which only changes what a
      pure memo retains). Their keys are whole views, so the FIFO stays a linear
      scan rather than a hashed map. The `prospective` caches are unbounded
      per-analysis scopes, not FIFO caches, and stay.

### hanabi-core

- [x] **`WorldTemplate` should hold a skeleton `FullState`.** Files:
      `core/state.rs:100-116,680-710,737-753`. Change: store the validated
      placeholder state that `new` already builds, and delete `build_state`.
      Why: 11 of its 14 fields duplicate `FullState`, so every new field must be
      added in three places. Impact: medium.
- [x] **Share legal-action enumeration.** Files: `core/state.rs:296-342`,
      `core/view.rs:173-221`. Change: one private helper used by both
      `FullState` and `PlayerView`. Why: about 40 nearly identical lines, so
      legal-action ordering must be changed in two places. Impact: medium.
- [x] **Fix the stale `ClueFacts` doc and literal invariant messages.** Files:
      `core/view.rs:6-8`, `core/state.rs:433,449,452,517,954,1050`,
      `core/card.rs:98,114`, `core/view.rs:34-46`. Change: the doc says facts
      are not stored, but `FullState.clue_facts` stores and validates them.
      Format invariant messages from the constants. Name `SUIT_MASK`. Impact:
      low.
- [x] **Make module paths private.** Files: `core/lib.rs:7-12`,
      `protocol/lib.rs:3-4`. Change: keep the root re-exports, make the modules
      private, and re-export
      `HanabiLiveCard`/`HanabiLiveAction`/`HanabiLiveOptions` at the protocol
      root. Why: every public type has two import paths. Only two test files use
      the module paths. Impact: low.
- [x] **Inline `view_for` → `build_view`.** Files: `core/view.rs:232-236`. Why:
      a one-line wrapper with no other caller. Impact: low.

### hanabi-protocol

- [x] **One `Action` → wire conversion.** Files:
      `protocol/hanabi_live.rs:157-185`,
      `protocol/hanabi_live_online.rs:287-326`, `cli/explain.rs:190-198`.
      Change: build `HanabiLiveActionCommand::from_engine_action` from
      `HanabiLiveAction::from`, and compare through that conversion in
      `explain::fixture_action`. Why: the online version re-encodes suit indexes
      by hand. Impact: medium.
- [x] **Merge the `replay` and `state_at_turn` action loops.** Files:
      `protocol/hanabi_live.rs:479-539,579`. Change: one private
      `apply_actions(stop_at)` loop. Why: duplicated GameOver and error mapping,
      and it removes the library `unreachable!`. Impact: medium.
- [x] **Typed `ReplayLinkError`.** Files:
      `protocol/replay_link.rs:72-114,281-296,341`, `cli/replay_link.rs:57`,
      `cli/main.rs:38-41,131`. Change: return an error enum, and let the CLI
      word the flags. Add `CliError::ReplayLink` and `CliError::Reading`. Why:
      the library hard-codes CLI flag names, and every runtime failure prints
      the usage text. Impact: medium.
- [x] **`LiveViewBuilder` should wrap a `PlayerView`.** Files:
      `protocol/hanabi_live_online.rs:328-367,469-471,612-613,666-691`. Change:
      store `view: PlayerView` plus the three builder-only fields, and a
      validated `player_count: u8`. Use `refunded_clues`/`status_after_play`.
      Why: 12 of its 15 fields mirror `PlayerView`, and it re-derives core rules
      by hand. Impact: medium.
- [x] **Small protocol cleanups.** Files: `protocol/hanabi_live.rs:400-402`,
      `replay_link.rs:15,130,214,236,286,294`, `hanabi_live_online.rs:248`,
      `seed.rs:33-39`, `hanabi_live.rs:560-565`. Change: one `pub(crate)` "No
      Variant" constant. Use `matches!` on `HanabiLiveActionType` instead of
      numeric codes, and name the `"15"` deck header. Implement
      `From<Card> for HanabiLiveCard` and `TryFrom` back. Impact: low.

### hanabi-cli

- [x] **Shared `PlanningOptions` struct.** Files:
      `cli/main.rs:308-352,405-449,482-534,556-618`, `cli/live_action.rs:78-87`,
      `cli/explain.rs:138-149`. Change: one struct with `parse_flag` and
      `planner_config()`, embedded in both argument structs. Drop
      `Option<ConventionChoice>` (always `Some`), use one
      `select_convention(.., default_profile)`, and share `parse_turn_flag`.
      Why: this removes an 8-parameter function, three copies of
      `PlannerConfig { .. }`, and two `.expect("has a default")`; it also fixes
      inspect's "missing --turn" error, which ignores `--live-turn`. Impact:
      high.
- [x] **Build reports from typed data, not JSON read-back.** Files:
      `cli/explain.rs:386-387,421-428,456-458,503`. Change: read
      `comparison.basis.horizon` and per-root projections directly instead of
      indexing `serde_json::Value` by string key. Why: a renamed key silently
      yields `None`/`Null`. Impact: medium.
- [x] **Break up `explain::candidates()` and `report()`.** Files:
      `cli/explain.rs:151-161,262-321,371-382`. Change: extract
      `rejection_evidence`, `semantic_evidence`, `principle_check_json` (written
      twice) and `rejection_explanation`. Pass `&CapturedEvidence` instead of
      three slices. Why: a 9-parameter function and 200-column `json!` chains
      that rustfmt cannot format. Impact: medium.
- [x] **Move shared JSON serializers to `cli/json.rs`.** Files:
      `cli/live_action.rs:97,134-140,257,344,403,486`, 12
      `crate::live_action::…` paths in `cli/explain.rs`. Change: move them, and
      take `&ConventionInferences` (both callers clone today). Collapse the
      three `include_planning_details` branches with
      `#[serde(flatten)] Option<..>`. Impact: low.
- [x] **Name Hanab Live turn offsets.** Files: `cli/narrative.rs:197`,
      `cli/explain.rs:221,311,474,509,832,915,930,947`,
      `cli/live_action.rs:381,420-475`. Change: add `live_position(turn)` and
      `live_move(turn)`. Why: 23 bare `+1`/`+2`/`+3` offsets encode two
      numbering conventions that AGENTS.md makes load-bearing. Impact: low.
- [x] **Small CLI cleanups.** Files: `cli/replay_link.rs:1-3` (stale module doc
      that cites the wrong upstream path), `cli/explain.rs:420,450`
      (`action_label` computed twice), `cli/narrative.rs:36-63` (`next_id` is
      `50 - deck_size`). Impact: low.

### hanabi-search: planner

- [x] **Move the 2,770-line test module out.** Files:
      `search/planner.rs:3328-6098`. Change: `#[cfg(test)] mod tests;` in
      `planner/tests.rs`. Test paths and nextest filters are unchanged. Why: 45%
      of the file is tests. Impact: high.
- [x] **Split the production half along its seams.** Files:
      `search/planner.rs:15-298,593-793` (types), `251-591` (position value),
      `1232-1339` (follow-up), `1538-2923` (comparator; risk comparators
      `2369-2596`), `61-80,1385-1450,2925-3298` (exact solver). Change: create
      `planner/{types,position_value,follow_up,compare,risk,exact}.rs`. Keep
      orchestration in `planner.rs`. Why: these parts share almost no state, and
      `majority.rs`/`discard_assignment.rs` already follow this layout. Impact:
      high.
- [x] **Break the planner ↔ `h_group::symbolic_line` cycle.** Files:
      `planner.rs:1232-1339`, `planner/majority.rs`,
      `symbolic_line.rs:310,413,650`, `h_group.rs:78`. Change: move the H-Group
      forecast chooser and `majority` behind the h_group boundary, and keep a
      single `choose_follow_up(.., excluding)`. Re-export
      `project_leaf_projection` and make `mod symbolic_line` private. Why: each
      module calls the other, and the chooser has three wrappers. Impact:
      medium. Done differently: the planner's chooser takes the leaf projector
      as a closure, so `majority` stays under `planner/` without calling into
      `h_group`.
- [x] **Add `EndpointComparison::from_ordering` and `prefer(reason, l, r)`.**
      Files:
      `planner.rs:1902-1924,1980-1990,2045-2061,2093-2190,2237-2251,2313-2366`.
      Change: replace 27 mirrored `Greater => PreferLeft, Less => PreferRight`
      and `if f(a,b) … else if f(b,a)` blocks. Why: they account for most of the
      two `too_many_lines` comparators, and one basis call is copied verbatim
      (2172/2182). Impact: medium.
- [x] **Remove comparator hot-path allocations.** Files:
      `planner.rs:1872-1873,2007-2044`. Change: reuse
      `left_values`/`right_values`, and compute min/max without collecting
      `checkpoints_at` inside the `.all` closure. Why: this runs for every
      candidate pair in every forecast decision. Impact: medium.
- [x] **Move `#[cfg(test)]` shims out of production code and make the source
      view non-optional.** Files:
      `planner.rs:845-859,918-922,1538-1558,1693-1699,3231-3251`. Change: move
      the shims into the tests module, and take `&PlayerView` instead of
      `Option<&PlayerView>`. Why: production callers always pass `Some`, and
      `None` silently disables coverage and discard assignment. Impact: low.
- [x] **Make `ComparisonReason::authority` exhaustive.** Files:
      `planner.rs:709-734`. Why: the `_ => Heuristic` arm silently classifies
      new reasons, which affects cycle handling. Impact: low.
- [x] **Exact-solver cleanups.** Files:
      `planner.rs:117-124,1011-1059,1096-1113,1129-1157,1403-1438,2930-2991,3019-3025,3083-3178,3289-3298`.
      Change: derive `Default` for `ExactActionValue` (4 zero literals). Extract
      `advance_worlds`. Use one `tie_key`, and drop the redundant
      `policy_tier()` compare, since `ActionPreference`'s `Ord` already compares
      it first. Reuse the worlds enumerated by the terminal proof. Implement
      `From<ExactAbort>`. Impact: low.
- [x] **Compute shared request state once.** Files:
      `planner.rs:766,828-843,868-872,980,1000,1037`,
      `search/analysis.rs:59-60`. Change: enter `budget::Scope` and the replay
      memo once. Compute `planning_candidates`/`has_conditional_clues` once.
      Impact: low.
- [x] **Small planner cleanups.** Files: `planner.rs:1462-1524` (anonymous
      4-tuple from `clue_effects` → `ClueTouchSummary`), `2565-2570` (inline
      `compare_save_principle_risks`), `1184,1372,2652,3016` (name the 32, 8, 3
      and 512 limits), `5695-5696` (stray mid-module imports). Impact: low.
- [x] **`planner/majority.rs`: avoid whole-evaluation clones.** Files:
      `planner/majority.rs:49-64,203-213,320-352`. Change: borrow evaluations
      and pass `&ProjectionEvidence`. Reuse `LogicalDeductions`'s remaining
      counts through a `remaining_counts()` accessor. Why: `choose` runs at
      every forecast follow-up decision and clones nested projection branches.
      Impact: medium.

### hanabi-search: support modules

- [x] **Unify the two world recursions in `information_set.rs`.** Files:
      `search/information_set.rs:556-589,650-735`. Change: one generic recursion
      that propagates `Result<_, AnalysisStopped>`. Why: `visit_identity_worlds`
      swallows the stop, and the caller spends another checkpoint to recover it.
      Impact: medium.
- [x] **`information_set.rs` cleanups.** Files:
      `information_set.rs:168-178,289-342,344-364,513-528,795-806`. Change: add
      a visitor struct for the 8-parameter `visit_assignments`, indexing
      `possibilities[slot]` instead of a per-level `find_map`. Derive the manual
      `Clone`/`PartialEq`, but keep `InformationSet`'s custom `Eq` with a
      comment. Merge the three single-caller feasibility layers. Hoist
      `locations`. Narrow `visit_worlds`, which has only test callers. Impact:
      low.
- [x] **Remove `HGroupConventionDecision`.** Files:
      `search/convention.rs:385-398`, `h_group/decision.rs:1006-1018`. Change:
      return `ConventionAnalysis` directly. Why: a nine-field copy kept in sync
      by hand. Impact: medium.
- [x] **`convention.rs` and `baseline.rs` cleanups.** Files:
      `convention.rs:55-107,307,357`, `baseline.rs:44,104,116-152,161,178-180`.
      Change: replace the 25-arm `HGroupLevel::try_from` with an `ALL` lookup,
      and merge the two `impl SupportedConvention` blocks. Delete the
      never-constructed `PolicyError::NoConventionAction`. Inline the
      single-caller helpers. Impact: low.
- [x] **`diagnostics.rs`: stop cloning `PlayerView` for lookups.** Files:
      `search/diagnostics.rs:75-129,158-209,224-227`. Change: key maps as
      `HashMap<PlayerView, HashMap<Action, _>>`, and use one generic
      `with_capture`. Share the dedupe-and-record logic. Narrow
      `capture_decisions`, which has only test callers. Impact: low.
- [x] **Narrow the public API in `lib.rs`.** Files: `search/lib.rs:5-54`,
      `planner.rs:230-263`, `h_group/hypothesis.rs:75-127`. Change: about 40
      re-exports are never named outside the crate. Make standalone items
      `pub(crate)` (`infer_h_group`, `capture_decisions`, `H_GROUP_LEVELS`).
      Re-export or narrow `ExposedChopCards` and `AssumptionDependency`, which
      are public types reachable only through public fields. Impact: low.
- [x] **Fix the stale "two minutes" docs and the duplicated interrupt check.**
      Files: `search/analysis.rs:24-27`, `planner.rs:90-92`,
      `search/budget.rs:13-21,77-92`, `search/control.rs:66-82,108-121`. Change:
      point the docs at `MAX_MOVE_TIME` (30 minutes on wasm). Have
      `AnalysisControl` reuse `RequestInterrupt::reason`. Read `Instant::now()`
      once per budget check. Impact: low.

### hanabi-search: h_group root and decision

- [x] **Reduce `h_group.rs` to wiring and entry points.** Files:
      `search/h_group.rs:187-2820`. Change: move `HGroupMoveKind` (197-533) to
      `move_kind.rs`, and the levels (535-849) to `rules.rs`/`levels.rs`. Move
      the replay memo (880-985, 1065-1130) to `replay_memo.rs` with its test
      knobs in one `#[cfg(test)]` submodule. Move connection planning
      (1403-2789) to `connection_planning.rs`. Move the declined-direct-play
      code (1132-1226) to `history_reducer`, `has_higher_basic_priority`
      (1298-1401) to `play_order.rs`, and team supply (987-1063) to
      `planner/discard_assignment.rs`. Why: 2,823 lines with almost no root
      logic; each block has a single consumer. Impact: high.
- [x] **Replace the root's ~100-item `use` hub.** Files: `h_group.rs:8-185`,
      `decision.rs:3-19`. Change: have children import from the defining module,
      or add an explicit `prelude`. Why: the hub hides where symbols come from,
      and every move ripples through the root. Impact: medium. Status
      (2026-12-21): done: children import from the defining module; the root
      keeps only the public API, crate-visible re-exports and its own imports.
- [x] **Clean up `ConnectionPlanningContext`.** Files:
      `h_group.rs:1551-1568,2015-2030,2197-2207,2308-2320` (field-copy
      prologues), `1700-1714,2321-2335` (duplicate `elimination_card_for`
      closures passed as `&dyn Fn`), `1785,2038,2073-2086,2361,2387-2398,2550`
      (gotten set and unclued candidates rebuilt per seat), `1634,2802`
      (duplicate focus-pin lookup), `1403-1432` (misplaced docs). Change: use
      `self.` fields, add methods `elimination_card_for`, `unclued_candidates`
      and `clue_focus_pins`, compute `gotten` once per step, and reattach the
      docs. Why: about 50 lines of boilerplate, and a `CardSet` allocated per
      seat on the hottest replay path. Impact: medium.
- [x] **Give `has_higher_basic_priority` a context and features struct.** Files:
      `h_group.rs:1298-1401`. Why: 13 parameters, a positional 4-tuple, and a
      `collect::<Vec<_>>() == [next]` per card. Impact: medium.
- [x] **Split `decision.rs` (3,303 lines).** Files: `h_group/decision.rs`.
      Change: create
      `decision/{inference (21-431), ordering (433-821), constraints (1193-1456, 2981-3034), discard (1579-1847), endgame (1849-2261), priority (2263-2800), connection_response (2802-2979)}.rs`.
      Keep selection in `decision.rs`. Split `infer_h_group_from_replay`
      (75-431) into named phases. Why: each seam is already a contiguous block.
      Impact: high.
- [x] **Stop building the owner read model in release builds.** Files:
      `decision.rs:402-428`. Change: move `owner_knowledge_read_model` and its
      check under `#[cfg(debug_assertions)]`, delete
      `_convention_only_trash_count`, and fix the stale "in production" comment.
      Why: verified that the result feeds only a `debug_assert!` and an unused
      binding, yet `infer_h_group_from_replay` runs at 15+ projection sites.
      Impact: high.
- [x] **Delete the unreachable duplicate chop-discard branch.** Files:
      `decision.rs:600-605`. Why: verified identical to 584-589, which already
      returned; nothing in between mutates state. Impact: medium.
- [x] **Decision parameter and clone cleanups.** Files:
      `decision.rs:487-499,1544-1554,2904-2935` (unused `_view`/`_profile` on
      `connection_layer_demonstrated`; `legal_connection_actions` can derive two
      of its 9 parameters), `3052,3088-3098` (`HGroupInferences` cloned then
      `expect`ed; double filter), `690-691` (redundant arm), `458-459,838-839`
      (admitted clues sorted twice per decision; cache a sorted copy and keep
      admission order), `831-834,933-934` (return `&HGroupActionSet`),
      `2128,2546` (expects), `165-173,1530-1537,3055-3062` (add
      `logically_playable`), `2588-2591,2719-2722` (add
      `LineOutcome::same_consequences`). Impact: low.
- [x] **Move inline test modules out.** Files: `decision.rs:3138-3303` (three
      modules → one), `candidate_pipeline.rs:401-570`. Impact: low.
- [x] **`candidate_pipeline.rs`: keep proposals and checks together.** Files:
      `candidate_pipeline.rs:223-366`. Change: one `Vec<(ClueProposal, checks)>`
      and a plain `retain`. Downgrade the malformed-proposal `assert!` at 228.
      Why: three manual index-tracking `retain` blocks keep two parallel vectors
      aligned by hand. Impact: medium.
- [x] **Small root-slice cleanups.** Files: `admission.rs:75-99` (throwaway
      `RecipientCardConsequence` plus `expect`), `action_preference.rs:12,46-53`
      (encapsulate `teammate_play_priority`; one tier setter),
      `action_analysis.rs` (fold the 34-line module into its producer),
      `candidate.rs:184-186` (setter for `required_response`), `h_group.rs:187`
      (move `KNOWN_TRASH_COLLATERAL_BONUS` to its only user),
      `h_group.rs:851-858` (wrong doc on `replay_h_group`). Impact: low.

### hanabi-search: history reducer and state

- [x] **Split `history_reducer.rs` (3,826 lines) into a directory module.**
      Files: `h_group/history_reducer.rs`. Change: create `mod.rs` (core loop,
      27-55 and 219-797) plus `checkpoints.rs`, `permission_to_discard.rs`,
      `clue_fix.rs`, `clue_reading.rs`, `clue_connections.rs` and
      `play_discard.rs`, following the reviewed seams. Child modules keep
      `impl ReplayReducer` blocks. Why: seven `too_many_lines` allows, while
      `docs/architecture.md:69` already describes separate handlers. Impact:
      high.
- [ ] **Group the eight card-fact fields into `ConventionCardState`.** Files:
      `history_reducer.rs:28-55,243-297,437-443,657-686,739-786,2178-2184`,
      `model.rs:405-418`, `ledger.rs:175-201`, `event_reducer.rs:30-62`. Change:
      one field, with `capture`/`reconcile` methods shared with
      `HGroupRuleEffects`. Why: `finish()` reassembles exactly that struct, and
      the five-set capture/reconcile sequence is written out by hand at five
      sites. Impact: medium. Status (2026-12-21): done: the reducer's five
      provenance-backed sets live in `ConventionCardSets` with shared
      snapshot/reconcile; remaining: `HGroupRuleEffects` still borrows the five
      sets separately. Sharing the type would turn its read-only
      `explicitly_clued` borrow into a mutable one (recognizers could then write
      explicit clues) and rewrite about 145 `effects.<set>` accesses in 30
      files, so it was not done.
- [ ] **Pass typed `ClueEvent`/`PlayEvent` into handlers.** Files:
      `history_reducer.rs:545-550,1116,2087,2351,2536,2643,2731,3169,3445,3577`;
      `recognition/` (25 `let ObservedEvent::Clued{..} = .. else { return }`
      blocks; re-borrows at `extras.rs:547,567,746,868,1141,1355,1542`). Change:
      destructure once in the dispatcher and in `HGroupTurnContext`. Why:
      removes 8 `unreachable!` calls in library code, about 60 lines of
      unpacking, and most of the recognizers' `too_many_arguments` allows.
      Impact: medium. Status (2026-12-21): done: the reducer dispatcher
      destructures once into `ClueEvent`/`PlayEvent`/`DiscardEvent`, and its
      `unreachable!` calls are gone; remaining: `HGroupTurnContext` and the
      recognizers still unpack `ObservedEvent` (see the follow-ups).
- [x] **Extract repeated reducer steps.** Files:
      `history_reducer.rs:534,1088,2060,3370,3425` (`release_invisible`),
      `3380-3392,3561-3572` (`remove_from_hand` plus `refunded_clues`; the
      refund is also reimplemented at `decision.rs:2123`,
      `prospective.rs:1915,1929`, `plan.rs:136`),
      `1170-1176,1527-1533,2570-2576` (apply literal clue facts once before
      `focus()`), `1222-1315,2106-2127` (build the
      `SnapshotContext`/`ConnectionPlanningContext` once), `1987-2002,2401-2416`
      (`connection_complete`), `1518,2925,2943,873` (`RequiredFix::fixed_by`),
      `1177,1686,1720,2764` (identity domain from facts), 10 inline stack
      compares (use `is_playable_at`/`is_trash_at`, add `is_delayed_at`).
      Impact: medium. Status (2026-12-21): done: the reducer helpers, single
      literal-clue recording, single `SnapshotContext`,
      `RequiredFix::is_fixed_by`, `identity_domain`, `is_delayed_at`, and
      `refunded_clues` in the reducer, decision, prospective and plan code
      (`ProjectedConsequences::discard` derives its gain from it).
- [x] **Unify declined-direct-play state.** Files:
      `history_reducer.rs:48-50,613-649,725-736,2826,3483-3508`,
      `h_group.rs:1166-1225`. Change: one `DeclinedDirectPlays` type (card →
      `Option<turn>`) that computes `known_playable` itself. Why: two parallel
      structures kept in sync by hand, and a 12-line filter copied verbatim.
      Impact: medium.
- [x] **Remove O(n²) history rescans.** Files:
      `history_reducer.rs:933,2664,3699-3718`. Change: use the existing
      `public_removed` counter and a `five_stall_seen` flag, with a transitional
      `debug_assert_eq!`. Why: each entry rescans `history[..entry]`. Impact:
      medium.
- [x] **Bundle replay configuration.** Files:
      `history_reducer.rs:70-77,197-232,301-307,360-400`, `h_group.rs:881-887`.
      Change: add
      `ReplayConfig { profile, perspective_depth, allow_blind_reverse_empathy }`,
      and reuse `ReplayMemoKey` as `CheckpointKey` (same five fields). Impact:
      medium.
- [x] **Reducer plumbing and parameter cleanups.** Files:
      `history_reducer.rs:1218,1316-1350,2338-2350,1966` (4 parameters
      duplicated from the passed context, and an always-empty input),
      `197-217,404,445,501-555,677,1027-1056,2076,3168,3543,3576` (outcome
      copy-in/out, duplicate `clue_tokens_before`, needless `&mut`, rebuilt
      `HistoricalView`, unused return), `2128`/`h_group.rs:1529` (`commit`
      returns a fix its only caller drops), `838-881` (whole-view clone per
      candidate), `64,132,139,377,733,1476,2154` (avoidable `expect`s). Impact:
      low.
- [x] **Fix misplaced reducer docs.** Files:
      `history_reducer.rs:886-891,1288-1293,3575,3696-3698`. Change: reattach
      the docs. Confirm the 1288 comment against `commit_play_connections`'s
      actual snapshot source before rewording it. Impact: low.
- [x] **`effects.rs`: apply signals directly.** Files:
      `effects.rs:405-416,442-508,560-600`, `h_group.rs:1260-1280`. Change:
      `ConventionJournal::record(signal)` replaces `EffectBatch`. Keep the
      current order. Implement `at_turn` through `of_kind`. Why: 139
      `push_signal` calls each allocate a batch and clone card vectors. Impact:
      medium.
- [x] **Deduplicate the commitment-closure fixpoint.** Files:
      `line_state.rs:35-126,129-289`. Change: one
      `close_commitments(seed,     candidates, pick)`, and split
      `projected_line_state` into named builders. Impact: medium.
- [x] **Small state-module cleanups.** Files: `transition.rs:84-87` and
      `knowledge_effects.rs:88-92` (identical added/removed enums),
      `event_reducer.rs`/`effects.rs` (rename to `rule_effects.rs`/`journal.rs`;
      update `docs/architecture.md:173`), `knowledge_effects.rs:187-227` (unit
      struct → private fn), `hypothesis.rs:5-73` (inline the single-use
      `InterpretationHypotheses`), `epistemic.rs:120-180` (write-only
      `CardBelief.observer`), `hand.rs:5-22,105-166` (move non-hand predicates;
      base `finesse_position` on `finesse_position_id`; move `card_owner`),
      `identity.rs:96-101,166-242` (one `stack_height`),
      `public_layers.rs:20-97` (make the 9-parameter function a reducer method).
      Impact: low.

### hanabi-search: interpretation and connection

- [x] **Split `interpretation.rs` (3,878 lines).** Files:
      `h_group/interpretation.rs:44-1196,1198-2597,2599-3518,3520-3878`. Change:
      create
      `interpretation/{basic_candidates, advanced_candidates, connection_scoring}.rs`.
      Move `infer_clue_to_self` next to `knowledge.rs`. Move the routing
      wrappers (43-76) to `decision.rs`/`candidate_pipeline.rs` and
      `creates_false_anxiety*` (890-994) to `principle_validation.rs`. Fix the
      module doc (1-5, `docs/architecture.md:207`). Why: clean seams, and
      `advanced_clue_candidates` alone is about 660 lines. Impact: high.
- [x] **Split `interpretation/knowledge.rs`.** Files:
      `interpretation/knowledge.rs:17-1366,1429-2043`. Change: move the
      clue-time snapshot functions to `interpretation/snapshot.rs`. Break
      `apply_clue` (85-546, with a closure of about 280 lines) into `apply_*`
      methods, and compute its duplicated predicates once (221/318, 276/349,
      398/452). Add narrowing and lookup helpers (9 `if !narrowed.is_empty()`
      blocks). Stop cloning the whole note vector inside loops (549, 613, 646,
      907). Impact: medium.
- [x] **Compute each target's subjective projection once per position.** Files:
      `interpretation.rs:125-136,356,375,1406,1420,3564`. Change: a per-player
      lazy cache in the candidate context, deriving both convention cards and
      playable cards from it. Why: `subjective_h_group_replay` is uncached and
      runs once or twice per legal clue. Impact: high.
- [x] **Make `ClueReading` lazy and allocation-free.** Files:
      `interpretation.rs:1204-1273,1664-1734`, `prospective.rs:238-249`. Change:
      memoize signal kinds, and evaluate `anyone_reads` operands only in the
      branch that needs them. Why: eager reads project every player even when an
      earlier branch already won. Impact: medium.
- [x] **Precompute the unresolved visible-prefix steps.** Files:
      `interpretation.rs:837-879,239`, `candidate_validation.rs:38`. Why: a
      clues × clues × signals scan per touched card per clue. Impact: medium.
- [x] **Remove unreachable code in `advanced_proposal` and
      `named_extra_signal`.** Files:
      `interpretation.rs:1347-1357,1928,2093-2100,2275,2303,2398,2407,2421,2486,2500`.
      Change: delete the `ChopMove`/`Stall`/`SaveClue` arms, the `all_trash`
      computation, and the never-admitted discharge kinds. Why: the private
      caller never classifies these kinds. Impact: medium.
- [x] **Share the Finesse-position and Prompt-order walks.** Files:
      `interpretation.rs:3192-3212,3484-3518,3631-3637`,
      `interpretation/knowledge.rs:1749-1764,1818-1835,1884-1904`. Change: one
      `finesse_reaches(..)` and one prompt-order helper. Why: three copies of
      each algorithm. Impact: medium.
- [x] **Type `loaded_connection_plan`'s inputs and output.** Files:
      `interpretation.rs:643-660,2905-2914,3096,3293-3311`,
      `interpretation/knowledge.rs:1548`, `h_group.rs:1489,1583`,
      `history_reducer.rs:858,2910`. Change: take `Option<HistoricalHands>`
      (callers pass all three or none) and return `LoadedPlan`. Why: removes
      `option_option`, the 12-parameter allow, and
      `.is_some_and(|f| f.is_some())`. Impact: medium.
- [x] **Interpretation cleanups.** Files: `interpretation.rs:526-536,2235-2245`
      (`ConnectionScoreContext::from_replay`),
      `406-413,750-810,1044,1130,2478-2516,3585` (named `ClueProposal`
      constructors; `connection_steps_to` duplicated), `3774-3823`,
      `knowledge.rs:126,578` (`played_after` helper), `knowledge.rs:1944`,
      `candidate_validation.rs:13` (unused parameters), `knowledge.rs:1971`
      (redundant check), `interpretation.rs:1012` (`FixObligations::is_empty`),
      and over-wide `pub(super)` functions used only in their own file:
      `interpretation.rs:1276,2619,2659,2732,2845,2990,3460,3520,3598` and
      `knowledge.rs:1303,1388,1521,1674,1991`. Impact: low.
- [ ] **`connection.rs` lifecycle cleanups.** Files:
      `connection.rs:10,144,207,357-385,426-445,465-520,723-732,832-889`.
      Change: replace the `PromiseId::UNASSIGNED` sentinel and `any`+`find`
      double scan with `Option`. Call `is_active` instead of re-inlining it. Add
      `remove_candidate` and `status_before`. Remove the `expect`s that exist
      only because of duplicated checks. Impact: low. Status (2026-12-21): done:
      one-scan promise lookup, `remove_candidate`, `status_before`, `is_active`
      reuse, dropped expects and dead `UNASSIGNED` checks; remaining:
      `PromiseId::UNASSIGNED` stays as the placeholder of an unstarted
      obligation. An `Option<PromiseId>` field would add an unwrap at each of
      about 40 reads of active obligations, whose id is always assigned, and a
      separate unstarted-obligation type would reshape about 20 construction
      sites plus `lie_component`, which returns either an active or an unstarted
      obligation and starts only the latter.
- [x] **Clarify the constraint types.** Files: `constraint_graph.rs:13-157`,
      `constraints.rs:28,64-75`, `decision.rs:1084`, `inverse_planning.rs:116`,
      `claims.rs:41-126`. Change: make `ConventionConstraintGraph` a function
      (both callers call `.into_belief_constraints()`), keeping an equivalent
      test. Rename `ConventionConstraints` to `ConventionRequirements`. Simplify
      `single_required`. Document how claims.rs relates to the snapshot claim
      functions. Impact: low.

### hanabi-search: recognition and rules

- [x] **Split `recognition/late_game.rs` per rule.** Files:
      `late_game.rs:1-435,438-695,697-1141,1142-1498,1499-1766`. Change: create
      `recognition/{ignition,phantom,charms,unnecessary_moves,priority}.rs`.
      Move `retract_loaded_priority` (a reducer hook) to the reducer. Impact:
      high.
- [x] **Split `recognition/extras.rs` by family.** Files:
      `extras.rs:11-415,554-733,735-853,855-1126,1128-1340,1342-1583,1585-1988`.
      Change: create
      `recognition/extras/{lie_component,finesse,chop_moves,bluffs_charms,ejections,plays_discards,special}.rs`
      behind the existing entry points. Replace `extended_finesse_plan`'s
      7-tuple with a `FinesseChoice` struct. Impact: high.
- [x] **Name recognition modules after their `HGroupRuleId`.** Files:
      `recognition/tempo.rs` (L6-L9), `advanced_bluffs.rs` (Context L12,
      Duplication L17), `advanced.rs` (L18-L20), `h_group/distribution.rs`
      (recognition-only; move under `recognition/`). Change: create
      `emergency_discards.rs`, `end_game.rs`, `stalling.rs`, `context.rs`,
      `duplication.rs`, `elimination.rs`, `five_tech.rs` and `out_of_order.rs`,
      so that each `apply_rule` arm maps to one module. Do not merge
      `distribution` with `draw_distribution`. Impact: medium.
- [x] **Add shared recognizer accessors.** Files: 30
      `protected_cards(effects.…)` calls (e.g. `basic.rs:29`, `extras.rs` ×9,
      `late_game.rs` ×4, with a redundant recompute at
      `advanced_bluffs.rs:843`); 13+ `clues.iter().rev().find(turn)` lookups
      plus two `.last()` variants (`advanced.rs:397`, `extras.rs:285`); 50
      `same_turn_signal` calls and 24 `signal.turn == entry.turn` scans. Change:
      add `effects.gotten()`, `effects.clue_at(turn)` and
      `has_any_at_turn(turn, kinds)`, and use the indexed `SignalHistory`
      queries that `effects.rs:9-13` prescribes. Impact: high.
- [x] **Extract repeated recognizer predicates.** Files: release-unbacked at
      `basic.rs:183,277`, `extras.rs:377,713`; blind candidate at Finesse
      Position, about 14 sites (`extras.rs:1057-1918`,
      `late_game.rs:79,1238,1431`, `advanced.rs:411,464`), where the unknown-ok
      variant is the convention-relevant flag; prior gotten at
      `advanced_bluffs.rs:39`, `tempo.rs:89,695`; hand-locked and previous
      action at `tempo.rs:202,712,801`, `late_game.rs:161,645`,
      `advanced_bluffs.rs:62`; clued-connector bluff predicate at
      `bluffs.rs:62,244`, `advanced_bluffs.rs:451,582` (variants already
      diverge); 4 Charm checks at `advanced.rs:549-602` and
      `late_game.rs:727-813`. Change: add one helper per predicate, with each
      caller's differences as explicit arguments. Impact: medium.
- [x] **Rule-engine cleanups.** Files:
      `rule_engine.rs:62,78-79,128-138,186-197,209-312,322-338`,
      `rules.rs:197-292`, `late_game.rs:1564-1571`. Change: drop the duplicate
      per-rule `card_snapshot()` clone (verified: `capture` already takes one).
      Move the Priority, ChopMoves and Charm gating into their recognizers (the
      Charm arm repeats the lie-component search). Delete `HGroupRules` and the
      per-event `registry_is_valid` (a test covers it). Add `HGroupRuleId::ALL`.
      Make `apply_priority_effects` take `effects`. Replace boolean profile
      flags (`extras_enabled`, `trash_order_enabled`) with profile access.
      Impact: medium.
- [x] **Remove avoidable panics and dead code.** Files:
      `late_game.rs:560,814,1093-1098`, `trash.rs:376-385`,
      `extras.rs:932,959,1684`, `advanced.rs:54,144-156`, `late_game.rs:167`,
      `bluffs.rs:16-23,85,159-163`, and the typed-local residue at
      `advanced.rs:16,307,516`, `special_discards.rs:14`, `trash.rs:271`,
      `late_game.rs:704`. Change: use `if let`/`filter_map`, `MAX_CLUE_TOKENS`,
      compute the expected connector once, and drop the dead guard. Impact:
      medium.
- [x] **Recognition per-file cleanups.** Files: `trash.rs:552-577,632-681`
      (hoist predicates), `late_game.rs:28-117,1672,1700-1744` (single match;
      reuse `finesse_position_id`), `special_discards.rs:22-27,314-357`
      (misplaced links; eager clones), `advanced_bluffs.rs:83-125,522`,
      `recognition.rs:7-17` (import bluff helpers instead of 11
      `super::super::bluff::` paths), visibility at `chop_moves.rs:135`,
      `basic.rs:138,218,317`, `tempo.rs:14`. Impact: low.
- [x] **`same_move.rs` and `duplicate_touch.rs`.** Files: `same_move.rs:76-149`,
      `decision.rs:22-72,1110-1115`, `duplicate_touch.rs:14-33,109,179-196`.
      Change: add `HGroupAnalysis::inferences()` instead of re-running
      `infer_h_group`, which clones the replay per decision. Compute candidate
      signatures once (today O(n²) `line_signature`). Project the target once in
      `safe_successor`. Make an RAII `ProofGuard::enter()`. Impact: medium.

### hanabi-search: valuation and projection

- [x] **Compute root opportunities once per line.** Files:
      `frontier_value.rs:377,568-690`, `symbolic_line.rs:387,569,805`. Change: a
      `RootOpportunities` value computed once and passed into `continue_plan`.
      Why: every checkpoint reruns `LogicalDeductions::new`, the whole
      clue-candidate pipeline, and per-player projections for the same root.
      Impact: high.
- [x] **Evaluate each checkpoint once.** Files:
      `symbolic_line.rs:387-393,569-575`. Change: reuse the
      `frontier_value::evaluate` result for `record_checkpoint` and
      `record_rotation`. Why: verified identical expensive calls at every
      rotation. Impact: medium.
- [ ] **Break up `symbolic_line::continue_plan`.** Files:
      `symbolic_line.rs:123,147-174,245-640,659,1597-1613`. Change: add a
      `PlanContext` and extract the admission gate, discard reveals, unresolved
      discard, and private worlds. Drop the `REUSE_SELECTED` const generic,
      which exists for one test. Name the two different `32` limits. Impact:
      high. Status (2026-12-21): done: `PlanContext`, the extracted admission
      gate, discard reveals, unresolved discard and private worlds, named `32`
      limits; remaining: the `REUSE_SELECTED` const generic is still there.
- [x] **Remove repeated inference work in `symbolic_line`.** Files:
      `symbolic_line.rs:252-279,378,463,480-482,710-713,858,906`. Change: run
      inference once per discard step, find the admitted candidate once, and add
      a shared discard-consequence constructor. Impact: medium.
- [x] **Split `prospective.rs` (1,950 lines).** Files:
      `prospective.rs:13-46,61-622,704-736,754-874,1170-1769,1789-1950`. Change:
      create `prospective/{snapshot,hazard,play_safety,subjective}.rs`. Move
      `TeamConventionSnapshot` or fix `docs/architecture.md:186`. Bundle
      `(target, clue, touched)` as `ProspectiveClue` (12 functions). Delete the
      duplicate wrappers (35-59, 438-455, 1036-1080, 1771-1787). Use
      `SubjectiveReplayRequest` end-to-end and core's `refunded_clues`. Name the
      256 world limit, fix the misplaced doc at 984, and move the tests module
      to the end. Impact: medium. Status (2026-12-21): done: the
      `prospective/{snapshot,hazard,play_safety,subjective}.rs` split,
      `TeamConventionSnapshot` doc, duplicate wrappers,
      `SubjectiveReplayRequest`, `refunded_clues`, the named 256 limit and the
      misplaced doc, the tests module at the end, and the `ProspectiveClue`
      bundle (12 methods in `prospective/snapshot.rs`).
- [x] **Split `strategic_value::apply_strategic_clue_values`.** Files:
      `strategic_value.rs:35-441,664-871`. Change: a `StrategicComparison`
      aggregate, one function per adjustment, and an owner-refinement ceiling.
      Add `LineOutcome::effective_action_count()` (3 copies) and
      `scaled(weight, count)` (8 copies). Hoist loop-invariant work (288, 328,
      128). Rename constants reused under the wrong names (206-229). Impact:
      medium.
- [x] **Compute positional value once per candidate.** Files:
      `strategic_value.rs:202-208`, `frontier_value.rs:582-584`. Change: store
      it on the proposal, after checking that the inputs are identical. Impact:
      medium.
- [x] **Split `frontier_value::evaluate_observed`.** Files:
      `frontier_value.rs:105-395,140-224,651-668,704-709,759`, `plan.rs:156`.
      Change: extract `accumulate_player` and `aggregate`. Look up the chop
      once, and cache the source baseline per line. Use `IdentitySet::all()`.
      Share a `CONSECUTIVE_SAVE_CLUES` constant. Impact: medium.
- [ ] **`plan.rs`: one max-over-branches helper and no summary deep-clones.**
      Files: `plan.rs:315-401,542-551,610-614,681-731,811-817`. Change: a
      generic `fold_branches`. Build `shared` without `self.clone()`, and
      compute only what `record_checkpoint` needs. Decide whether a funding
      failure should be a typed error or a `debug_assert!`. Impact: medium.
      Status (2026-12-21): done: `max_over_branches`/`count_steps_within` folds
      and summaries without deep clones; remaining: the funding-failure
      `assert!` vs typed error needs a design call (see the follow-ups).
- [x] **Compact `coverage.rs`.** Files: `h_group/coverage.rs:4-1808`. Change:
      replace 357 five-line struct literals with a table or an `include_str!`
      TSV, and fix the module doc, which claims a cross-check that does not
      exist. Why: about 1,800 lines of test-only boilerplate. Impact: low.

### hanabi-search: remaining h_group modules

- [x] **Build a `ValidationContext` once per `principle_validation::validate`.**
      Files:
      `principle_validation.rs:29-61,89-117,164,195-203,288-303,430-470,565`.
      Change: compute touched cards, the compiled prospective clue,
      `permits_stall`, `promptable`, `gotten` and the convention inferences
      once. Why: each is recomputed 3-6 times per candidate, plus `promptable()`
      per touched card per alternate clue, and three `unreachable!` calls go
      away. Impact: high.
- [x] **Split `clue_outcome::compile_uncached` (about 525 lines).** Files:
      `clue_outcome.rs:56-582,201-315,663-681`. Change: separate observer
      deltas, canonical filtering, recipient consequences, and efficiency. Add
      `exact_commitment` (7 copies). Compute closures once per observer and
      hoist the `giver_visible_promises` set. Stop cloning the replay in
      `demonstrated_response`. Impact: high.
- [x] **Perspective cleanups.** Files:
      `perspective.rs:85-209,237-241,257-314,316-364,417-438,472-674`,
      `prospective.rs:1771-1786`. Change: add one `reobserve` step. Compute
      `models_source` and source knowledge once (remove the static-empty
      `HashMap`). Split `inferred_source_cards` and reuse `was_clued_before`.
      Move `ProspectiveTransition` toward `core::public_transition`, with an
      `{Play, Misplay, Discard}` enum instead of two booleans. Impact: medium.
- [x] **`compiled_line.rs`: named results and hoisted lookups.** Files:
      `compiled_line.rs:33,132-305`. Change: return a struct instead of
      `(usize, usize, Option<Vec<CardId>>)`, look up the current clue once,
      hoist the giver commitments, and make the function private. Impact:
      medium.
- [x] **Scheduling cleanups.** Files: `draw_distribution.rs:52,93,160,314-340`
      (project each player once; compute `discard_domain` once),
      `action_schedule.rs:129-143,208-246,418-465` (delete the
      `StackTimeline`/`StackHorizon` wrapper, whose `horizon` is never read;
      stop cloning the view to change `current_player`),
      `play_order.rs:19-56,121-219` (a named `Ord` struct instead of an 8-tuple
      whose index 2 means different things; build the context once). Impact:
      medium.
- [x] **Skip `LogicalDeductions` for `ClueAdmission`.** Files:
      `projection_requirements.rs:111,165-184`. Change: match before building
      the deductions, and name the Charm `minimum: 3`. Impact: medium.
- [ ] **Merge the historical-view builders.** Files:
      `inverse_planning.rs:382-443`, `chop_safety.rs:170-235`. Change: one
      `historical_view(source, observer,     turn)` next to
      `prospective::subjective_view_before_action`. Why: two builders run in
      opposite directions, and `before_historical_turn` has three callers
      outside `chop_safety`. Impact: medium. Status (2026-12-21): not done:
      `inverse_planning`'s `HistoricalChoice` and
      `chop_safety::before_historical_turn` could not be shown equivalent (see
      the follow-ups).
- [x] **Small cleanups.** Files: `inverse_planning.rs:676-698,742`
      (`is_certifiable`; `clear_test_caches`), `outcome.rs:9-23`
      (`ActionCommitment` ≡ `CluedCardSuperposition`),
      `model.rs:146-154,281-299` (fused and copied docs),
      `facts.rs:256-287,597-609` (parallel `[_; 50]` arrays → `[CardFacts; 50]`
      with an `Agreement` enum), `information_value.rs:49-64` (`Sum`),
      `efficiency.rs:21,76`, `private_policy.rs:26-157` (terse names; duplicate
      `from_mask`), `HGroupState::gotten()` (6 sites), local-only `pub(super)`
      at `draw_distribution.rs:314` and `primary.rs:96`. Impact: low.

### Tests

- [x] **Shared test-fixture module.** Files: 165 inline
      `HanabiLiveReplay::from_json(include_str!(..))` loads across 20 files
      (`htests/replay.rs` 37, `htests/regressions.rs` 36, `planner.rs` 33,
      `symbolic_line.rs` 14, `strategic_value.rs` 8, `frontier_value.rs` 7, …),
      `search/h_group/tests.rs:21-116`. Change: one crate-level
      `#[cfg(test)] mod test_fixtures`, with one `LazyLock` loader per file
      named after the file (`p4v0s1_before_turn19()`). Why: a rename touches
      dozens of sites; relative paths differ by depth; and provenance notes live
      at only one call site. Impact: high.
- [ ] **Shared position helpers.** Files: `htests/replay.rs` (186
      `state_at_turn`, 152 `LogicalDeductions::new`, 29 `analyze_position`
      blocks, 9 symbolic-line walk loops, 44 three-line projector chains, 38
      note finds, 66 candidate scans, 393 `PlayerId::new`), the other `htests/*`
      files, `planner.rs` tests,
      `crates/hanabi-search/tests/self_play_regressions.rs`. Change: add
      `position(fixture, live_turn)` (takes Hanab Live `#N`), `view_at`,
      `deductions_at`, `observer_replay`, `analyze_max`, `apply_symbolic_line`,
      `note`, `candidate`, `root`, `projected_actions`, `has_signal`,
      `set_face`/`hide_draws_from`, `ALICE..DONALD` and `clue(target, c)`. Use
      `projected_h_group_replay` for the projector chain. Keep every assertion.
      Why: these patterns make up most of the test line count, and each call
      site does the off-by-one turn conversion by hand. Impact: high. Status
      (2026-12-21): done: `position(fixture, #N)`, `deductions_for`,
      `actor_deductions` and `ALICE..DONALD`, applied across the h_group,
      planner, decision and candidate-pipeline tests, plus `actor_analysis` in
      `self_play_regressions.rs`; then `view_at`, `actor_view` and `analyze_max`
      (about 160 view lookups and 60 Max-level `analyze_position` blocks in the
      crate's test modules); remaining: `observer_replay`,
      `apply_symbolic_line`, `note`, `candidate`, `root`, `projected_actions`,
      `has_signal`, `set_face`/`hide_draws_from`, `clue(target, c)` and the
      projector-chain replacement, whose call sites vary too much for a
      mechanical replacement.
- [x] **Replace `include!` test files with real modules.** Files:
      `search/h_group/tests.rs:16-19` (`support`, `learning_rules`,
      `regressions`, `strategy`), `.config/nextest.toml`. Change: use
      `mod x; use super::*;`, run `cargo fmt`, and update the five affected
      nextest paths in both profiles. Why: rustfmt does not follow `include!`,
      so about 4,000 lines are never format-checked (`strategy.rs:92` is over
      1,000 characters). Impact: high.
- [x] **Split `htests/replay.rs` (7,383 lines) by seed.** Files:
      `htests/replay.rs`, `.config/nextest.toml` (29 entries per profile),
      `docs/replay-reviews/*.json` (81 references), the baseline. Change: create
      `tests/replay/{p4v0s1,p4v0s2,p4v0s3,p4v0s415,p4v0s9,expert_parity}.rs`.
      Rename the ordinal prefixes (`first_replay` = p4v0s415, but
      `first_seed`/`fifth_replay` = p4v0s1) to seed modules plus `#N`. Update
      the nextest filters, the ledgers and the baseline in the same commit. Why:
      tests for one seed are scattered across five regions of the file. Impact:
      high.
- [x] **Regroup the other h_group test files.** Files:
      `search/h_group/tests.rs:135-1472`, `htests/snapshots.rs:11-253`,
      `htests/learning_rules.rs:17-1065,1113-1590`. Change: move the p4v0s415
      tests to `p4v0s415.rs` and the p4v0s9 tests to `p4v0s9.rs`. Leave
      `learning_rules.rs` for rule and focus unit tests. Fix misleading loader
      names and expect messages (`historical_replay_p4v0s1` loads
      `before-turn18`; "current" names for archived positions). Impact: medium.
- [x] **Move large inline test modules to sibling files.** Files:
      `symbolic_line.rs:15-78,942-1646` (including a stray top-level `#[test]`;
      update its nextest path), `strategic_value.rs:916`,
      `frontier_value.rs:764`, `planner/majority.rs:515`, `plan.rs:856`,
      `connection.rs:979`, `perspective.rs:677`, `cli/narrative.rs:562`. Change:
      `#[cfg(test)] mod tests;`. Why: each module is 30-45% of its file. Impact:
      medium.
- [ ] **Remove redundant test work (no assertion loss).** Files:
      `htests/replay.rs:474-545` (assertions duplicated by a table row at
      547-598), `6547-6596` (a test that calls two other `#[test]` functions),
      `htests/snapshots.rs:531,578,591` (renders the same 47-turn snapshot three
      times), `htests/architecture.rs:270-298` (recomputes every prefix
      reduction; fold it into the all-prefix loop at 87-129),
      `htests/strategy.rs:45-55` (the representative rollouts duplicate three
      exhaustive rows), `htests/learning_rules.rs:1247` (loop-invariant
      assertion), `htests/regressions.rs:256-280,309-641` and
      `learning_rules.rs:1218,1261` (re-typed branch prefixes; use branch
      builders). Impact: medium. Status (2026-12-21): done: the p4v0s1 #26
      duplicate, the test calling two tests, the triple snapshot render, the
      representative rows, the loop-invariant assertion and the re-typed branch
      prefixes; remaining: `htests/architecture.rs`'s transition-partition test
      still recomputes the p4v0s415 prefix reductions. nextest runs each test in
      its own process, so sharing the reductions means folding the test into the
      all-prefix loop, which is in the slow tier: that would delete a
      default-tier test and move its coverage to the slow tier.
- [ ] **Table-drive the select-only and admission-only position tests.** Files:
      `htests/replay.rs:2151-2310,3880,4024,4524,5235-5268,5381,5586-5750`,
      `search/h_group/tests.rs:689-706,1224-1298`,
      `htests/learning_rules.rs:167,552-648`,
      `crates/hanabi-search/tests/self_play_regressions.rs:389-571`. Change: use
      per-seed tables with provenance comments. Keep tests referenced by ledgers
      or the slow tier as named tests. Impact: low. Status (2026-12-21): not
      done.
- [x] **Fix slow-tier membership.** Files: `.config/nextest.toml`. Change: add
      `first_seed_play_is_not_penalized_for_a_longer_discard_forecast` (over 30s
      in 12 of 26 recent runs) and `representative_profile_rollout_max` (slow in
      26 of 26). Re-time five entries that measured 5-16s
      (`first_seed_red_line_…`, `first_seed_purple_line_…`,
      `first_seed_purple_four_…`, `first_seed_unloaded_hand_…`,
      `fourth_replay_turn_twenty_six_…`). Generate both profile lists from one
      source. Impact: medium.
- [x] **CLI integration-test plumbing.** Files:
      `crates/hanabi-cli/tests/{analyze,replay_link,explain,inspect}.rs`.
      Change: add `tests/common` with `engine()`, `run_ok`, `run_with_stdin` and
      `assert_fails_silently`. Move codec decoding to the protocol tests. Clean
      up the temp file at `replay_link.rs:155-191` with a drop guard. Why: about
      120 duplicated lines, and a leaked temp file on failure. Impact: medium.
- [ ] **Small test cleanups.** Files:
      `crates/hanabi-search/tests/{baseline.rs:4-19,information_set.rs:4-19}`,
      `crates/hanabi-core/tests/standard_game.rs:6-37,302-320`
      (`deck_with_prefix` copied in 3 files),
      `crates/hanabi-search/tests/self_play.rs:224-246` (8-argument
      `finish_report`),
      `crates/hanabi-protocol/tests/seeded_decks.rs:3-20,107-123`,
      `crates/hanabi-protocol/tests/hanabi_live_compatibility.rs:35-91` and
      `crates/hanabi-cli/tests/analyze.rs:318` (sibling-fixture lookup; two
      sites skip silently), `htests/support.rs:1-42` (`TestOutcome` wraps only
      `len()`), `htests/replay_memo.rs:5-17,68-72,163-217` (duplicate guards;
      hard-coded turn range; duplicate profiling hook), `planner.rs:6004` and
      `information_set.rs:1034` (play-until-empty loop),
      `htests/architecture.rs:48-85,446-489` (move the unit tests next to their
      types). Impact: low. Status (2026-12-21): done: shared `deck_with_prefix`,
      `finish_report` settings, the sibling-fixture lookups, `TestOutcome`, the
      `replay_memo` guards, the moved architecture unit tests, and the shared
      `standard_deck_played_until_empty` history for `planner/tests.rs` and
      `information_set.rs`; remaining: the overlapping player-count tests in
      `seeded_decks.rs` stay separate, because a single table test would delete
      named tests.

### Scripts

- [x] **Shared `scripts/repo.py`.** Files: `scripts/workflow.py:15,29-33`,
      `scripts/replay_reviews.py:9-10,45-49`,
      `scripts/replay_scan.py:28-30,89-96,123,193`,
      `scripts/hanabi_live_bot.py:725,810,864`,
      `scripts/hanabi_live_trace.py:194-208`,
      `scripts/tests/test_test_tiers.py:7`. Change: one module for `ROOT`,
      `FIXTURES`, `resolve_fixture(seed_or_path)`, `engine_binary(profile)` and
      `write_json_atomic`. Why: the repo root is computed five ways, and
      `replay_scan` accepts paths where `replay_reviews` rejects them. Impact:
      medium.
- [x] **Add a schema validator for the review ledgers.** Files:
      `docs/replay-reviews/*.json`, `scripts/tests/test_replay_reviews.py`.
      Change: check unique ids, the `status` enum, required keys, `supersededBy`
      targets, and that each `regressions` name exists. Settle on one of
      `coverage`/`coverageNote` (36 and about 90 entries). Impact: medium.
- [x] **Typed bot settings instead of argv re-parsing.** Files:
      `scripts/hanabi_live_bot.py:129-132,317-331,674-695,774-778,843-857`,
      `scripts/tests/test_hanabi_live_bot.py:432-552`. Change: a settings
      dataclass from which each game's command is built, and one
      `H_GROUP_LEVELS` constant. Why: today the code patches argv by scanning
      for flag spellings. Impact: medium.
- [x] **One "our move is pending" predicate.** Files:
      `scripts/hanabi_live_bot.py:477-486,574-583`,
      `scripts/hanabi_live_game.py:8-73`. Change:
      `LiveGame.awaiting_our_move(turn)`. Why: the two checks compare the player
      index differently. Impact: medium.
- [x] **Python tooling.** Files: `scripts/check.sh:225-239`,
      `scripts/requirements-dev.txt`,
      `scripts/tests/test_hanabi_live_bot.py:22-49`,
      `docs/technical-overview.md:429-434`. Change: replace the hard-coded
      `py_compile` list (it omits four files) with `compileall`, add
      `ruff format --check`/`ruff check`, and drop the hand-written annotation
      AST walker. Impact: medium.
- [x] **Use the `scan` profile in the link generator.** Files:
      `scripts/generate-hanab-live-link.sh:8-9`. Why: it builds a separate
      dev-profile binary, costing one extra full build per worktree. Impact:
      medium.
- [x] **Shell and script cleanups.** Files:
      `scripts/{check.sh:23,50-58,73,92-100,151,253-260, check-exhaustive.sh, check-self-play.sh, generate-hanab-live-link.sh, build-web.sh}`
      (shared `lib.sh` for the root and PATH; one `finish_check`; forward the
      original `"$@"`), `hanabi_live_bot.py:101-104,181-191,515-667` (reconnect
      reset coded twice; `getattr` trace dispatch → `NullTraceRecorder`),
      `hanabi_live_trace.py:75-189` (typed context dataclass; `_utc_now`),
      `hanabi_live_engine.py:63-121` (one failure helper; redundant asserts),
      bot trace directory (add `--trace-dir`, or fix the README's "by default").
      Impact: low.
- [x] **Script test gaps.** Files: `scripts/replay_scan.py` (no tests),
      `scripts/hanabi_live_game.py`, `scripts/workflow.py:181-189`
      (`known_filter`), `scripts/tests/test_hanabi_live_bot.py:176-366`. Change:
      add unit tests, rename `PersistentEngineTests`, import from defining
      modules, and add an action-message helper. Impact: low.

### Web

- [x] **Consume the JSON report instead of scraping `--explain` text.** Files:
      `web/worker.js:351-388`, `web/app.js:80-81,239-321`,
      `cli/explain.rs:24-101,678`. Change: run with `--format json --lines 2`
      and render from `bestLabel`, `fixtureLabel`, `replayLink` and `lines[]`.
      Remove `LINE_HEADER`, `parseLines` and the prefix matching. Why: any
      wording change in explain.rs silently breaks the published page. Impact:
      high.
- [x] **Build and smoke-test the wasm target in CI.** Files:
      `.github/workflows/{ci.yml,pages.yml:127-160}`, `web/wasi.js:1-4`. Change:
      add `cargo check --target wasm32-wasip1 -p hanabi-cli` and a Node
      `runWasi` smoke test. Unit-test `parseGame`/`linkedReplay` with
      `node --test`. Why: the target compiles only after a push to `main`, and
      the deployed page is never executed. Impact: medium.
- [x] **Small web cleanups.** Files: `web/app.js:150,181-185,211,229,296`
      (`discardWorker()`; parse the input once; rename `line`),
      `web/wasi.js:62-95` (`iovecs` generator), `web/style.css:65-194` (one
      `.panel` rule). Impact: low.

### CI and configuration

- [x] **Cache Cargo builds.** Files:
      `.github/workflows/{ci.yml,pages.yml,self-play.yml}`. Change: add pinned
      `Swatinem/rust-cache` with per-job keys, and pip caching. Why: six Rust
      jobs, including the 90-minute slow tier and the 120-minute self-play run,
      compile from scratch. Impact: high.
- [x] **Pin tool versions in one place.** Files: `scripts/check.sh:165-186,245`,
      `.github/workflows/ci.yml:19-90`, `docs/technical-overview.md:445,463`.
      Change: one versions file (nextest 0.9.152, hawk 0.1.18, toolchain
      1.100.0) read by both, and consider `rust-toolchain.toml`. Impact: medium.
      Done with `.config/tool-versions.env`; no `rust-toolchain.toml`, which
      would pin every local build to 1.100.0 instead of stable.
- [x] **Gate the Pages deploy on CI.** Files:
      `.github/workflows/pages.yml:127-136`. Change: trigger on a successful
      `workflow_run`. Why: today the page deploys even when tests fail. Impact:
      low.
- [x] **Configuration hygiene.** Files: `.github/workflows/ci.yml:18-24` (the
      MSRV job lacks a timeout, step names and a version comment),
      `.github/dependabot.yml` (missing; actions and dev dependencies are
      SHA/exact-pinned), `prettier.config.mjs:9` (tsconfig globs, but no
      tsconfig files exist). Impact: low.

### Manifests

- [x] **Inherit workspace path dependencies and version.** Files:
      `Cargo.toml:15-17`, `crates/*/Cargo.toml`. Change: declare internal crates
      under `[workspace.dependencies]` and the version under
      `[workspace.package]`, and add `publish = false`. Why: `path = …` and
      `version = "0.1.0"` are repeated in every manifest. Impact: low.

### Documentation

- [x] **Relocate `refactor.md`.** Files: `refactor.md:1-6,260-282`, `README.md`.
      Change: rename it to `docs/refactor-history.md` and link it. Move the
      evergreen "Design guardrails" block into `docs/architecture.md`. Why: it
      is unlinked, easily confused with this file, and its guardrails sit
      between dated entries. Impact: medium.
- [x] **Archive the dated one-off reports.** Files:
      `docs/{audit-implementation, audit-removal-results, architecture-review-2026-09-18, charm-giver-exclusion-2026-09-10, convention-admission-audit-2026-09-24, inference-performance-2026-09-15, self-play-2026-09-08, replay-cache-2026-10-03}.md`,
      historical parts of `replay-profile.md` and `future-card-quality.md`.
      Change: move them to `docs/history/` with a banner. Why: they report stale
      counts, versions and `shared-replay-json` links, and one is linked from
      nowhere. Impact: medium.
- [x] **Replace the stale command listing in the technical overview.** Files:
      `docs/technical-overview.md:414-447`. Change: link to `check.sh --help`
      and testing.md. Fix the stale facts (`--fail-fast`; rollouts are Levels 1,
      10 and Max, not five levels). Impact: medium.
- [x] **Separate testing.md from validation workflow.** Files:
      `docs/testing.md:1-183`, `AGENTS.md`. Change: keep provenance and
      categories, and link to AGENTS.md instead of restating it (already
      drifting; "both check modes" when there are four). Impact: medium.
- [x] **Complete the README.** Files: `README.md:18-47,84-127`. Change: list all
      docs and the developer scripts. Recommend `scripts/check.sh` instead of a
      raw `cargo test --workspace --all-targets` (which runs the slow tier and
      known failures). Use `--live-turn` in the example. Document the bot's
      `HANABI_*` environment variables. Impact: medium.
- [x] **Small doc fixes.** Files: `docs/h-group.md:131-161` and
      `docs/h-group-coverage.md:246-300` (two level tables with drifted names;
      self-contradictory enforcement claims), `docs/self-play.md:8-104`
      (undocumented automatic baseline; one-off timings),
      `docs/explanations.md:45-57,202` (ordering; "exactly50%"). Impact: low.

### Follow-ups found during implementation (2026-12-21)

- [x] **The direct Reverse Finesse walk skipped cards.** Fixed as a bug
      (2026-12-22): `snapshot_direct_reverse_finesse_exists` now uses
      `finesse_reaches`, so an unplayable or unseen card stops it, as level 5
      requires of a Layered Finesse. The scheduler's Reverse Finesse search now
      also counts layers that play on each other, like `find_finesse`.
- [ ] **Design call: `plan.rs` funding failure.** Keep the `assert!` on a
      funding failure, or return a typed error.
- [ ] **Historical-view builders could not be merged.** `inverse_planning`'s
      `HistoricalChoice` and `chop_safety::before_historical_turn` could not be
      shown equivalent, so both remain.
- [ ] **Typed events for recognizers and shared rule-effect card sets.** Typed
      `ClueEvent`/`PlayEvent` in `HGroupTurnContext`, and grouping the card sets
      of `HGroupRuleEffects` with the reducer's `ConventionCardSets`, were
      skipped as large churn (the latter would also make the read-only
      `explicitly_clued` borrow mutable).
- [ ] **p4v0s3 parity fails at #12.** The parity test now runs against
      `game-p4v0s3.json` and fails at #12 (in the fixture: a yellow clue to
      Cathy; engine: a discard). It is listed in `.config/known-failures.txt`.
