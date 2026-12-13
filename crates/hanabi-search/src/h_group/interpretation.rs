//! Convention interpretation and clue-candidate construction.
//!
//! This module owns observer-relative clue meaning, card inference, and the
//! generation of convention-admissible clue candidates. Public-history
//! reduction and level-specific event recognition live in sibling modules.

use super::admission::{GoodTouchContext, clue_accounts_for_every_copy, good_touch};
use super::decision::{analysis_clue_candidates, build_h_group_analysis};
use super::interpretation_resolution::named_interpretation_replaces_ordinary;
use super::{
    Action, BluffTargetKind, Card, CardId, CardSet, Clue, ClueFacts, ClueProposal, CluePurpose,
    ClueRecognition, ClueSchedule, ClueValue, ConnectionClueMatch, ConnectionManager,
    ConventionFacts, ConventionKnowledge, ConventionRejectionReason, FixCondition,
    HGroupCardInference, HGroupClueInterpretation, HGroupClueKind, HGroupConnection,
    HGroupConnectionKind, HGroupInferences, HGroupMoveKind, HGroupPlayObligation, HGroupProfile,
    HGroupRuleId, HGroupState, HistoricalView, IdentityClaims, IdentitySet,
    KNOWN_TRASH_COLLATERAL_BONUS, LogicalDeductions, MAX_CLUE_TOKENS, MaterializedCardFact,
    ObservedCard, ObservedEvent, PlayerId, PlayerSet, PlayerView, Rank, RejectedConventionAction,
    RequiredFix, StackTimeline, bluff_play_connects, bluff_target_order_is_legal, card_is_trash,
    chop, convention_information_value, finesse_position, five_chop_moved_card, five_pulled_card,
    focus, identity_of, identity_set, infer_h_group_from_replay, is_convention_trash,
    is_critical_save_identity, is_eventually_useful, is_playable_at, is_playable_now, next_player,
    ordered_playable_cards, pending_card_allows_identity, preferred_due_play_card,
    projected_h_group_replay, prospective_clue_has_unsafe_connection,
    prospective_clue_marks_focus_saved, prospective_clue_primary_interpretation,
    prospective_clue_signal_kinds, prospective_clue_view, prospective_play_view,
    prospective_team_clue_signal_kinds, replay_identity_is_queued, rule_enabled,
    subjective_convention_cards, subjective_playable_cards, was_clued_before,
    with_prospective_analysis_cache,
};

mod candidate_validation;
mod knowledge;
pub(super) use candidate_validation::{
    h_group_rejected_clues_from_replay, recipient_replay_assessment,
};
pub(super) use knowledge::{
    SnapshotContext, build_convention_knowledge, convention_card_inferences, convention_playable,
    delayed_focus_identities, find_prompt, identities_at_distance_at, snapshot_accounted,
    snapshot_good_touch_identities, snapshot_play_identities, snapshot_save_identities,
    two_save_allowed,
};

#[allow(clippy::too_many_lines)]
pub(super) fn h_group_clue_candidates(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
) -> Vec<super::CompiledClueAction> {
    let analysis = build_h_group_analysis(deductions, profile);
    analysis_clue_candidates(deductions, profile, &analysis).to_vec()
}

// Prefer filling in a useful known card over repeating its existing clue.
// A card with no clue yet is not known: touching it is a new touch, not a
// fill-in. Trash collateral and color-versus-rank do not improve a Burn.
fn burn_clue_score(view: &PlayerView, target: PlayerId, clue: Clue, playable: bool) -> u16 {
    let fill_in = view.hands[target.index()].iter().any(|card| {
        !card.clues.is_untouched()
            && !card.clues.has_positive_clue(clue)
            && card.identity.is_some_and(|identity| {
                clue.matches(identity)
                    && usize::from(identity.rank.number())
                        > view.play_stacks[identity.suit.index()].len()
            })
    });
    (if playable { 25 } else { 20 }) + u16::from(fill_in)
}

pub(super) fn h_group_clue_candidates_from_replay(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    replay: &HGroupState,
) -> Vec<super::CompiledClueAction> {
    with_prospective_analysis_cache(deductions.view(), profile, || {
        super::candidate_pipeline::compile(deductions, profile, replay).admitted
    })
}

#[allow(clippy::too_many_lines)]
pub(super) fn h_group_clue_candidates_from_replay_inner(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    replay: &HGroupState,
) -> Vec<ClueProposal> {
    let view = deductions.view();
    if view.clue_tokens == 0 {
        return Vec::new();
    }
    if let Some(burns) = fully_clued_endgame_burns(deductions, profile, replay) {
        return burns;
    }
    if let Some(fixes) = required_fix_candidates(deductions, profile, replay) {
        return fixes;
    }
    let promptable = replay.promptable();
    let fixed_cards = replay.cards.facts.fixed_cards();
    let gotten = replay.gotten_from(&promptable);
    let next_player = PlayerId::from_index((view.current_player.index() + 1) % view.hands.len());
    let convention_cards = convention_card_inferences(deductions, replay);
    let giver_inferred = infer_h_group_from_replay(deductions, replay.clone(), profile);
    let mut baseline_playing = replay.cards.already_playing.clone();
    let mut promised_play_cards = replay
        .pending_connections
        .iter()
        .flat_map(|connection| connection.cards.iter().copied())
        .collect::<CardSet>();
    // Trash Pushes and Ignitions impose explicit play obligations without a
    // pending Finesse connection. They also cannot be bought a second time
    // by calling a direct clue on the same card a new Play Clue.
    // https://hanabi.github.io/level-6/#the-tempo-clue
    promised_play_cards.extend(replay.cards.forced_playable.iter().copied());
    let active_connection_cards = replay
        .pending_connections
        .iter()
        .filter(|connection| replay.pending_connections.is_active(connection))
        .flat_map(|connection| connection.cards.iter().copied())
        .collect::<CardSet>();
    let conditional_connection_cards = replay
        .pending_connections
        .iter()
        .flat_map(|connection| connection.cards.iter().skip(1).copied())
        .collect::<CardSet>();
    baseline_playing.extend(active_connection_cards.iter().copied());
    let mut giver_has_playable_now = false;
    let mut players_with_current_play = PlayerSet::default();
    for player in 0..view.hands.len() {
        let observer = PlayerId::from_index(player);
        if let Some(cards) = subjective_playable_cards(view, profile, observer) {
            if !cards.is_empty() {
                players_with_current_play.insert(observer);
            }
            if observer == view.current_player && !cards.is_empty() {
                giver_has_playable_now = true;
            }
            baseline_playing.extend(cards);
        }
    }
    let mut candidates = Vec::new();

    // Save urgency is measured at the recipient's next turn, not at the
    // giver's current stack heights. An already-promised predecessor may
    // give the recipient a play before their chop is endangered.
    let schedule = super::ActionSchedule::from_replay(view, replay);
    let mut occupied_on_arrival = players_with_current_play.clone();
    for index in 0..view.hands.len() {
        let player = PlayerId::from_index(index);
        if player == view.current_player {
            continue;
        }
        if schedule.occupied_after_clue(view, player) {
            occupied_on_arrival.insert(player);
        }
    }

    for action in view.legal_actions() {
        let Action::Clue { target, clue } = action else {
            continue;
        };
        let hand = &view.hands[target.index()];
        let layout = &replay.hands[target.index()];
        let touched = hand
            .iter()
            .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
            .map(|card| card.id)
            .collect::<Vec<_>>();
        let newly_informed = touched
            .iter()
            .copied()
            .filter(|card| !promptable.contains(card))
            .collect::<Vec<_>>();
        // A physical information check is only a prerequisite for this path,
        // not proof of Minimum Clue Value. Productive Play/Save admission and
        // explicit Fix/Tempo exceptions are checked below.
        let adds_objective_information = hand
            .iter()
            .any(|card| touched.contains(&card.id) && !card.clues.has_positive_clue(clue));
        if !adds_objective_information {
            continue;
        }
        let old_chop = chop(layout, &gotten);
        let Some(focus) = focus(layout, &touched, old_chop, &gotten) else {
            continue;
        };
        let focus_identity = hand
            .iter()
            .find(|card| card.id == focus)
            .and_then(|card| card.identity)
            .expect("another player's cards are visible");
        let five_chop_move = rule_enabled(profile, HGroupRuleId::ChopMoves)
            && clue == Clue::Rank(Rank::Five)
            && five_chop_moved_card(layout, &touched, &gotten).is_some();
        let repairs_required_fix = super::prospective::repairs_recipient_connection(
            view,
            profile,
            &giver_inferred,
            target,
            clue,
            &touched,
        ) || replay.required_fixes.iter().any(|obligation| {
            let required = obligation.required;
            required.actor == view.current_player
                && fix_condition_is_live(view, obligation.condition)
                && required.target == target
                && touched.contains(&required.focus)
                && clue.matches(required.identity)
        });
        let repairs_focus_inversion =
            replay
                .signals
                .of_kind(HGroupMoveKind::FocusInversion)
                .any(|signal| {
                    signal.target == Some(target)
                // Focus Inversion records [old focus, new focus]. The old
                // card's promise was cancelled; only the newly established
                // out-of-order focus requires a Fix before it acts.
                && signal.cards.last() == Some(&focus)
                });
        let repeats_exact_play_promise = replay.clues.iter().rev().any(|prior| {
            prior.focus == focus
                && matches!(
                    prior.kind,
                    HGroupClueKind::Play | HGroupClueKind::PlayOrSave
                )
                && prior.focus_identities == IdentitySet::singleton(focus_identity)
        });
        let recipient_knows_exact_clued_playable = was_clued_before(view, view.turn, focus)
            && is_playable_now(view, focus_identity)
            && subjective_convention_cards(view, profile, target).is_some_and(|cards| {
                cards.iter().any(|card| {
                    card.card == focus && card.identities == IdentitySet::singleton(focus_identity)
                })
            });
        let connection_match = replay
            .pending_connections
            .match_clue(target, clue, &touched);
        let continues_inactive_connection =
            connection_match == ConnectionClueMatch::LaterContinuation;
        if !repairs_required_fix
            && !repairs_focus_inversion
            && !continues_inactive_connection
            && gotten.contains(&focus)
            && (repeats_exact_play_promise
                || recipient_knows_exact_clued_playable
                || baseline_playing.contains(&focus)
                    && (replay.pending_connections.iter().any(|pending| {
                        pending.focus == focus && pending.focus_identity == focus_identity
                    }) || subjective_convention_cards(view, profile, target).is_some_and(
                        |cards| {
                            cards.iter().any(|card| {
                                card.card == focus
                                    && card.identities == IdentitySet::singleton(focus_identity)
                            })
                        },
                    )))
        {
            // Adding a direct clue fact that merely repeats an identity the
            // recipient already knows by convention is not Minimum Clue
            // Value. A genuine Fix remains allowed when their note differs,
            // as does a fill-in that turns a merely saved exact card into a
            // newly scheduled Play connection.
            continue;
        }
        if repairs_required_fix || repairs_focus_inversion {
            // A requested repair is not proof that this particular clue
            // repairs the recipient's note. Apply the same safety check as
            // the explicit RequiredFix path above before making it mandatory.
            // https://hanabi.github.io/level-3/#the-fix-clue
            if prospective_clue_has_unsafe_connection(
                view, profile, target, focus, clue, &touched, false,
            ) {
                continue;
            }
            // A Fix repairs an existing false or ambiguous promise. Once the
            // repair has been identified, it must not flow through filters
            // for creating a brand-new Play Clue: successor fill-in,
            // self-prompt, and anxiety checks answer different questions and
            // can incorrectly erase the mandatory repair.
            candidates.push(ClueProposal::new(
                action,
                Some(HGroupMoveKind::FixClue),
                ClueValue::new(650),
                CluePurpose::Fix,
                ClueSchedule::new(false, is_playable_now(view, focus_identity)),
                0,
            ));
            continue;
        }
        let redundant_delayed_successor_fill_in = gotten.contains(&focus)
            && !is_playable_now(view, focus_identity)
            && focus_identity.rank != Rank::One
            && replay.clues.iter().rev().any(|prior| {
                let predecessor = Card::new(
                    focus_identity.suit,
                    Rank::ALL[focus_identity.rank.index() - 1],
                );
                matches!(
                    prior.kind,
                    HGroupClueKind::Play | HGroupClueKind::PlayOrSave
                ) && prior.target == target
                    && prior.touched.contains(&focus)
                    && prior.focus_identities == IdentitySet::singleton(predecessor)
            });
        if redundant_delayed_successor_fill_in {
            // Level 6 does not make generic identity fill-ins legal. A Tempo
            // Clue must get an already-clued card to play now; merely naming a
            // delayed successor behind an existing Good Touch line creates no
            // new action. The currently-playable case is deliberately kept so
            // it can be classified as valuable Tempo, Tempo Stall, or TCCM.
            // Source: https://hanabi.github.io/level-6/#the-tempo-clue
            continue;
        }
        // The Visible Rule, by inference: a teammate's discard showed they
        // see the other copy of this 2, so it gets no 2 Save.
        let two_save_unneeded =
            clue == Clue::Rank(Rank::Two) && replay.unneeded_two_saves.contains(&focus_identity);
        let save_score = if old_chop == Some(focus) && !two_save_unneeded {
            save_clue_score(
                view,
                hand,
                focus,
                focus_identity,
                clue,
                target == next_player && !occupied_on_arrival.contains(&target),
                &replay.hands,
                &gotten,
            )
        } else {
            None
        };
        let accounts_for_uncommitted_duplicate =
            clue_accounts_for_every_copy(view, clue, &touched, focus_identity)
                && newly_informed
                    .iter()
                    .filter(|card| identity_of(view, **card) == Some(focus_identity))
                    .count()
                    == 1
                && !view.hands.iter().flatten().any(|card| {
                    card.id != focus
                        && card.identity == Some(focus_identity)
                        && baseline_playing.contains(&card.id)
                });
        let duplicates_existing_good_touch = is_eventually_useful(view, focus_identity)
            && !accounts_for_uncommitted_duplicate
            && (convention_cards.iter().any(|card| {
                card.card != focus
                    // Later cards in an ordered Finesse are conditional
                    // alternatives, not independent Good Touch promises—unless
                    // the card already carried physical clue information before
                    // entering that later connection. In that case its older
                    // Good Touch promise remains live and still forbids a
                    // duplicate identity elsewhere.
                    && (!conditional_connection_cards.contains(&card.card)
                        || promptable.contains(&card.card))
                    && promptable.contains(&card.card)
                    && view
                        .hands
                        .iter()
                        .flatten()
                        .any(|held| held.id == card.card && held.identity.is_none())
                    && card.promised_identity.map_or_else(
                        || card.identities.contains(focus_identity),
                        |promised| promised == focus_identity,
                    )
            }) || view.hands.iter().flatten().any(|card| {
                card.id != focus
                    && promptable.contains(&card.id)
                    && card.identity == Some(focus_identity)
            }));
        let adds_valuable_non_focus = newly_informed.iter().copied().any(|card| {
            card != focus
                && super::sight_of(view, card)
                    .is_seen_as(|identity| is_eventually_useful(view, identity))
        });
        let adds_non_focus_tempo = hand.iter().any(|card| {
            card.id != focus
                && touched.contains(&card.id)
                && promptable.contains(&card.id)
                && !card.clues.has_positive_clue(clue)
                && card
                    .identity
                    .is_some_and(|identity| is_playable_now(view, identity))
        });
        if duplicates_existing_good_touch
            && !adds_valuable_non_focus
            && !adds_non_focus_tempo
            && save_score.is_none()
        {
            // A Play Clue cannot spend a clue merely to duplicate an identity
            // already promised by Good Touch. Retouching old cards does not
            // create Duplicitous Value: the clue must get an additional card,
            // not just add a redundant suit/rank fact to cards already gotten.
            // Save clues have their separate Duplication Responsibility rules.
            // Sources:
            // - https://hanabi.github.io/level-1/#good-touch-principle
            // - https://hanabi.github.io/level-17/#the-duplicitous-value-clue
            continue;
        }
        let mut play_score = play_clue_score(
            &ConnectionScoreContext {
                view,
                profile,
                fixed_cards,
                explicitly_clued: &promptable,
                already_playing: &baseline_playing,
                pending_connections: &replay.pending_connections,
                convention_facts: &replay.cards.facts,
                chop_moved: &replay.cards.chop_moved,
                convention_cards: &convention_cards,
            },
            target,
            focus,
            focus_identity,
            clue,
            &newly_informed,
            &touched,
            &replay.cards.invalidated_focuses,
        );
        let fallback_signals =
            prospective_team_clue_signal_kinds(view, profile, target, clue, &touched);
        let recipient_focus_inversion = fallback_signals.contains(&HGroupMoveKind::FocusInversion);
        let mixed_touch_continuation = matches!(clue, Clue::Suit(_))
            && touched.len() > newly_informed.len()
            && !gotten.contains(&focus);
        if play_score.is_none()
            && save_score.is_none()
            && (recipient_focus_inversion || mixed_touch_continuation)
            && prospective_clue_primary_interpretation(view, profile, target, clue, &touched)
                .is_some_and(|interpretation| {
                    let height = view.play_stacks[focus_identity.suit.index()].len();
                    let predecessors_are_queued =
                        ((height + 1)..usize::from(focus_identity.rank.number())).all(|rank| {
                            let expected = Card::new(focus_identity.suit, Rank::ALL[rank - 1]);
                            baseline_playing
                                .iter()
                                .any(|card| identity_of(view, *card) == Some(expected))
                                || replay
                                    .pending_connections
                                    .iter()
                                    .any(|connection| connection.expected == expected)
                        });
                    interpretation.focus == focus
                        && matches!(
                            interpretation.kind,
                            HGroupClueKind::Play | HGroupClueKind::PlayOrSave
                        )
                        && interpretation.play_identities.contains(focus_identity)
                        && (is_playable_now(view, focus_identity)
                            || predecessors_are_queued
                            || (recipient_focus_inversion
                                && interpretation
                                    .hypotheses
                                    .iter()
                                    .any(|hypothesis| !hypothesis.connection_steps.is_empty())))
                })
        {
            // Recipient replay is the canonical semantic compiler. It can
            // recognize a Focus Inversion or Continuation line whose intermediate
            // promises depend on observer-relative knowledge that the
            // giver-side structural search cannot reconstruct. Admit that
            // same Play interpretation when the recipient retains this focus
            // and identity; hazard validation below still rejects unsafe team
            // projections.
            play_score = Some(
                390 + 2 * u16::try_from(newly_informed.len()).unwrap_or(0)
                    + u16::from(matches!(clue, Clue::Suit(_))),
            );
        }
        if five_chop_move {
            // A number-5 clue whose rightmost 5 is exactly one unclued card
            // from chop is a 5CM, not a Play Clue. In particular, it cannot
            // construct a layered line through the 5's visible identity.
            // Source: https://hanabi.github.io/level-4/#the-5s-chop-move-5cm
            play_score = None;
        }
        if save_score.is_some()
            && matches!(
                (clue, focus_identity.rank),
                (Clue::Rank(Rank::Two), Rank::Two) | (Clue::Rank(Rank::Five), Rank::Five)
            )
        {
            // A number-2 or number-5 clue to an unclued chop card is a Save
            // by definition. Candidate generation must use the same Save
            // precedence as replay interpretation; otherwise a visible
            // delayed connection can incorrectly turn the Save into a Play
            // clue and receive play-line bonuses it does not earn.
            // Sources:
            // - https://hanabi.github.io/level-1/#the-save-principle
            // - https://hanabi.github.io/level-1/#the-2-save
            play_score = None;
        }
        if play_score.is_some()
            && (baseline_playing.contains(&focus) || promised_play_cards.contains(&focus))
            && !continues_inactive_connection
            && !fixed_cards.contains(&focus)
            && !replay.cards.invalidated_focuses.contains(&focus)
            && newly_informed
                .iter()
                .all(|card| *card == focus || promised_play_cards.contains(card))
            && (newly_informed.is_empty() || promised_play_cards.contains(&focus))
        {
            // A direct clue on a card already promised to play creates no new
            // action, regardless of whether that promise came from positive
            // information or an invisible connection. Touching only that
            // focus and other already-playing cards is merely extra identity
            // information and fails Minimum Clue Value. A newly touched focus
            // is rejected here only when it already has an explicit play
            // obligation; broader subjective playability must not erase
            // a new Elimination Finesse or other legitimate clue. Every card
            // in an active layered connection is already promised, not only
            // its immediately due member. Required Fixes are handled before
            // ordinary candidate generation above.
            play_score = None;
        }
        let repairable_lie = !is_playable_now(view, focus_identity)
            && rule_enabled(profile, HGroupRuleId::Extras)
            && loaded_connection_plan(
                view,
                None,
                None,
                None,
                view.current_player,
                target,
                focus,
                focus_identity,
                &promptable,
                &baseline_playing,
                &replay.pending_connections,
                std::array::from_fn(|suit| {
                    u8::try_from(view.play_stacks[suit].len())
                        .expect("a standard stack has at most five cards")
                }),
            )
            .is_some_and(|fix| fix.is_some());
        let creates_false_non_focus_self_prompt = is_playable_now(view, focus_identity)
            && touched.iter().copied().any(|card| {
                // Retouching an existing non-focus promise does not introduce
                // a new Self-Prompt. Only newly clued collateral can do so.
                if card == focus || promptable.contains(&card) {
                    return false;
                }
                super::sight_of(view, card).is_seen_as(|identity| {
                    let height = view.play_stacks[identity.suit.index()].len();
                    let rank = usize::from(identity.rank.number());
                    if rank <= height + 1 || height >= Rank::ALL.len() {
                        return false;
                    }
                    let expected = Card::new(identity.suit, Rank::ALL[height]);
                    hand.iter().rev().any(|candidate| {
                        candidate.id != card
                            && promptable.contains(&candidate.id)
                            && candidate.clues.allows(expected)
                            && candidate.identity.is_some_and(|actual| {
                                actual != expected && !is_playable_now(view, actual)
                            })
                    })
                })
            });
        if creates_false_non_focus_self_prompt {
            // Newly touched non-focus cards can expose a false Self-Prompt.
            // Merely retouching an older higher-rank card does not make it a
            // fresh focus. Let recipient interpretation and connection safety
            // below evaluate mixed old/new touches instead of rejecting them
            // solely because there is a gap between the two ranks.
            continue;
        }
        let is_continuation_clue = rule_enabled(profile, HGroupRuleId::Extras)
            // A continuation can delay this recipient's new play behind their
            // own obligation, not behind an unrelated player's pending layer.
            && replay.pending_connections.iter().any(|connection| connection.actor == target)
            && prospective_clue_signal_kinds(view, profile, target, clue, &touched)
                .contains(&HGroupMoveKind::ContinuationClue);
        if play_score.is_some()
            && !repairable_lie
            && prospective_clue_has_unsafe_connection(
                view,
                profile,
                target,
                focus,
                clue,
                &touched,
                is_playable_now(view, focus_identity) && !is_continuation_clue,
            )
        {
            continue;
        }
        if let Some(mut score) = play_score {
            let target_has_known_trash = target != next_player
                && newly_informed.len() == 1
                && layout.iter().copied().any(|card| {
                    card != focus
                        && gotten.contains(&card)
                        && super::sight_of(view, card)
                            .is_seen_as(|identity| card_is_trash(view, identity))
                });
            if target_has_known_trash {
                // Do not spend a clue on an off-turn one-for-one merely to
                // occupy a player who already has a publicly demonstrated
                // trash discard. Recovering a token first preserves both
                // tempo and the later play clue.
                score = score.saturating_sub(50);
            }
            if is_playable_now(view, focus_identity)
                && focus_identity.rank != Rank::Five
                && gotten.iter().copied().any(|card| {
                    card != focus
                        && replay
                            .clues
                            .iter()
                            .rev()
                            .any(|prior| prior.focus == card && !prior.save_identities.is_empty())
                        && identity_of(view, card)
                            == Some(Card::new(
                                focus_identity.suit,
                                Rank::ALL[focus_identity.rank.index() + 1],
                            ))
                })
            {
                // Playing a connector that unlocks an already saved card
                // advances two promises. This is the clue analogue of the
                // Level-25 "leads another play" priority rule.
                score += 85;
            }
            candidates.push(ClueProposal::new(
                action,
                Some(HGroupMoveKind::PlayClue),
                ClueValue::new(score),
                CluePurpose::Play,
                // A Continuation Clue can focus an already-playable card while
                // Information Lock still requires the recipient to finish the
                // pre-existing layer first. The clue is a valid Play Clue, but
                // its focus is not the recipient's immediate action.
                // https://hanabi.github.io/extras/play-clues/#the-continuation-clue-touching-both-inside-and-outside-a-layer
                ClueSchedule::new(
                    false,
                    is_playable_now(view, focus_identity) && !is_continuation_clue,
                ),
                u8::try_from(
                    usize::from(focus_identity.rank.number())
                        .saturating_sub(view.play_stacks[focus_identity.suit.index()].len() + 1),
                )
                .expect("a standard connection has at most four steps"),
            ));
        } else if save_score.is_none()
            && view.clue_tokens == 1
            && hand.iter().any(|card| !gotten.contains(&card.id))
            && hand
                .iter()
                .all(|card| gotten.contains(&card.id) || touched.contains(&card.id))
            && super::prospective::prospective_anxiety_play(view, profile, target, clue, &touched)
                .is_some()
        {
            // The play comes from the locked hand, not necessarily a touched
            // card. Do not manufacture a focus identity or a Finesse promise.
            // https://hanabi.github.io/level-9/#the-anxiety-play-forcing-a-locked-player-to-play
            candidates.push(ClueProposal::new(
                action,
                Some(HGroupMoveKind::AnxietyPlay),
                // Same base as one directly established play; let projected
                // outcomes value the additionally protected/touched cards.
                ClueValue::new(330 + u16::from(matches!(clue, Clue::Suit(_)))),
                CluePurpose::Advanced,
                ClueSchedule::new(false, false),
                0,
            ));
        } else if let Some(score) = save_score {
            if !prospective_clue_has_unsafe_connection(
                view, profile, target, focus, clue, &touched, false,
            ) && prospective_clue_marks_focus_saved(view, profile, target, focus, clue, &touched)
            {
                candidates.push(ClueProposal::new(
                    action,
                    Some(HGroupMoveKind::SaveClue),
                    ClueValue::new(score),
                    CluePurpose::Save,
                    ClueSchedule::new(
                        !occupied_on_arrival.contains(&target)
                            && (focus_identity.rank == Rank::Five
                                || is_critical_save_identity(view, focus_identity)),
                        false,
                    ),
                    0,
                ));
            }
        }
    }

    let immediately_endangered_targets = candidates
        .iter()
        .filter(|candidate| {
            candidate.is_save()
                && candidate.target() == next_player
                && !occupied_on_arrival.contains(&next_player)
        })
        .map(|candidate| candidate.target())
        .collect::<PlayerSet>();
    for candidate in &mut candidates {
        if immediately_endangered_targets.contains(&candidate.target()) {
            // Only an unoccupied next player's chop is time-sensitive.
            // A player with a current play can retain their chop; an available
            // Save is not itself evidence of an imminent discard deadline.
            // https://hanabi.github.io/beginner/other-general-strategy/#give-play-clues-over-save-clues
            // This raises the clue's value when the actor is free, but
            // `urgent_save` separately controls whether it may preempt an
            // already-promised play.
            let color_tie_break = u16::from(matches!(
                candidate.action,
                Action::Clue {
                    clue: Clue::Suit(_),
                    ..
                }
            ));
            candidate
                .value
                .set_base(if candidate.immediate_play() { 550 } else { 540 } + color_tie_break);
        }
    }

    if rule_enabled(profile, HGroupRuleId::BasicMoves) {
        for candidate in advanced_clue_candidates(
            view,
            replay,
            &gotten,
            giver_has_playable_now,
            &convention_cards,
            profile,
        ) {
            candidates.push(candidate);
        }
    }
    if rule_enabled(profile, HGroupRuleId::FiveTech)
        && view.play_stacks.iter().map(Vec::len).sum::<usize>() < 5
    {
        candidates.retain(|candidate| {
            !matches!(
                candidate.action,
                Action::Clue {
                    clue: Clue::Rank(Rank::Five),
                    ..
                }
            ) || candidate.is_save()
                || !candidate.immediate_play()
        });
    }

    candidates.retain(|candidate| {
        candidate.purpose() == CluePurpose::Fix
            || !stomps_unresolved_visible_prefix(view, replay, candidate.action)
    });

    candidates
}

pub(super) fn fallback_clue_proposals(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    replay: &HGroupState,
) -> Vec<ClueProposal> {
    let view = deductions.view();
    let gotten = replay.gotten_from(&replay.promptable());
    if chop(&replay.hands[view.observer.index()], &gotten).is_none()
        || view.clue_tokens == MAX_CLUE_TOKENS
        || has_out_of_order_prompt(view, &gotten)
    {
        tempo_clue_candidates(view, replay, &gotten, profile)
    } else {
        Vec::new()
    }
}

/// A later clue cannot take credit for naming an existing visible Finesse
/// connector merely because its original hidden continuation is unresolved.
/// <https://hanabi.github.io/level-2/#stomping-on-a-finesse>
fn stomps_unresolved_visible_prefix(
    view: &PlayerView,
    replay: &HGroupState,
    action: Action,
) -> bool {
    let Action::Clue { target, clue } = action else {
        return false;
    };
    let touched = view.hands[target.index()]
        .iter()
        .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
        .collect::<Vec<_>>();
    let unresolved = |card: &&ObservedCard| {
        replay.clues.iter().any(|prior| {
            !replay.cards.facts.fixed_cards().contains(&prior.focus)
                && view.hands[prior.target.index()]
                    .iter()
                    .any(|focus| focus.id == prior.focus)
                && !replay
                    .clues
                    .iter()
                    .any(|later| later.turn > prior.turn && later.touched.contains(&prior.focus))
                && !replay.signals.iter().any(|signal| {
                    signal.turn == prior.turn
                        && !matches!(signal.kind, HGroupMoveKind::Context | HGroupMoveKind::Extra)
                })
                && prior.unresolved_visible_prefix.iter().any(|step| {
                    step.actor == target
                        && step.cards.contains(&card.id)
                        && card.identity == Some(step.expected)
                })
        })
    };
    touched.iter().any(unresolved)
        && touched.iter().all(|card| {
            unresolved(card)
                || replay.pending_connections.iter().any(|step| {
                    step.actor == target
                        && step.cards.contains(&card.id)
                        && card.identity == Some(step.expected)
                })
        })
}

fn fix_condition_is_live(view: &PlayerView, condition: FixCondition) -> bool {
    match condition {
        FixCondition::Unconditional => true,
        FixCondition::FocusIdentity {
            focus, identity, ..
        } => identity_of(view, focus) == Some(identity),
    }
}

pub(super) fn creates_false_anxiety_after_forced_play(
    view: &PlayerView,
    profile: HGroupProfile,
    candidate: &ClueProposal,
) -> bool {
    let Action::Clue { target, clue } = candidate.action else {
        return false;
    };
    let next = next_player(view.current_player, view.hands.len());
    let touched = view.hands[target.index()]
        .iter()
        .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
        .map(|card| card.id)
        .collect::<Vec<_>>();
    let after_clue = prospective_clue_view(view, target, clue, &touched);
    let Some((next_deductions, next_replay)) = projected_h_group_replay(&after_clue, profile, next)
    else {
        return true;
    };
    let next_inferred = infer_h_group_from_replay(&next_deductions, next_replay, profile);
    let forced = preferred_due_play_card(next_deductions.view(), &next_inferred, profile);
    let Some((forced, forced_identity)) = forced
        .and_then(|card| identity_of(view, card).map(|identity| (card, identity)))
        .filter(|(_, identity)| is_playable_now(view, *identity))
    else {
        return false;
    };
    let after_play = prospective_play_view(&after_clue, next, forced, forced_identity);
    let following = next_player(next, view.hands.len());
    let Some((deductions, replay)) = projected_h_group_replay(&after_play, profile, following)
    else {
        return true;
    };
    let inferred = infer_h_group_from_replay(&deductions, replay, profile);
    let selected = preferred_due_play_card(deductions.view(), &inferred, profile);
    let Some(selected) = selected else {
        return false;
    };
    super::sight_of(view, selected).is_seen_as(|identity| {
        !is_playable_at(
            std::array::from_fn(|suit| {
                u8::try_from(after_play.play_stacks[suit].len())
                    .expect("a Hanabi stack has at most five cards")
            }),
            identity,
        )
    })
}

#[allow(clippy::too_many_lines)]
pub(super) fn creates_false_anxiety(
    view: &PlayerView,
    profile: HGroupProfile,
    gotten: &CardSet,
    candidate: &ClueProposal,
) -> bool {
    let Action::Clue { target, clue } = candidate.action else {
        return false;
    };
    let actor = next_player(view.current_player, view.hands.len());
    let mut gotten_after = gotten.clone();
    if target == actor {
        gotten_after.extend(
            view.hands[actor.index()]
                .iter()
                .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
                .map(|card| card.id),
        );
    }
    let hand = &view.hands[actor.index()];
    if hand.is_empty() || hand.iter().any(|card| !gotten_after.contains(&card.id)) {
        return false;
    }
    let touched = if target == actor {
        hand.iter()
            .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
            .map(|card| card.id)
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let after_clue = prospective_clue_view(view, target, clue, &touched);
    let Some((deductions, replay)) = projected_h_group_replay(&after_clue, profile, actor) else {
        return true;
    };
    let inferred = infer_h_group_from_replay(&deductions, replay, profile);
    // Having every card touched is not enough to be locked. The recipient
    // can discard known trash at zero clues; test their own knowledge rather
    // than the giver's visible faces or the absence of a playable card.
    if super::decision::convention_known_trash_discard(deductions.view(), &inferred).is_some() {
        return false;
    }

    let selected = inferred
        .connection
        .map(|connection| connection.card)
        .or_else(|| {
            ordered_playable_cards(deductions.view(), &inferred, profile)
                .first()
                .copied()
        });
    selected.is_none_or(|card| {
        super::sight_of(view, card).may_be(|identity| !is_playable_now(view, identity))
    })
}

/// When every remaining card is clued in the End-Game, the only clues left
/// are Burns.
/// <https://hanabi.github.io/level-8/#burning-end-game-stalling>
fn fully_clued_endgame_burns(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    replay: &HGroupState,
) -> Option<Vec<ClueProposal>> {
    let view = deductions.view();
    let stacks = view
        .play_stacks
        .each_ref()
        .map(|stack| u8::try_from(stack.len()).expect("five ranks"));
    let endgame_cards = (view.deck_size <= view.hands.len())
        .then(|| super::convention_card_inferences(deductions, replay));
    if rule_enabled(profile, HGroupRuleId::Stalling)
        && replay.required_fixes.iter().next().is_none()
        && super::primary::fully_clued_endgame(
            stacks,
            view.deck_size,
            view.hands.len(),
            view.hands.iter().flatten().map(|card| {
                let identities = card.identity.map_or_else(
                    || {
                        endgame_cards
                            .as_ref()
                            .and_then(|cards| cards.iter().find(|note| note.card == card.id))
                            .map_or_else(IdentitySet::all, |note| note.identities)
                    },
                    IdentitySet::singleton,
                );
                (replay.cards.explicitly_clued.contains(&card.id), identities)
            }),
        )
    {
        return Some(
            view.legal_actions()
                .into_iter()
                .filter_map(|action| {
                    let Action::Clue { target, clue } = action else {
                        return None;
                    };
                    let playable = view.hands[target.index()].iter().any(|card| {
                        replay.cards.explicitly_clued.contains(&card.id)
                            && card.identity.is_some_and(|identity| {
                                clue.matches(identity) && is_playable_now(view, identity)
                            })
                    });
                    Some(ClueProposal::new(
                        action,
                        Some(HGroupMoveKind::Burn),
                        ClueValue::new(burn_clue_score(view, target, clue, playable)),
                        CluePurpose::Advanced,
                        ClueSchedule::new(false, false),
                        0,
                    ))
                })
                .collect(),
        );
    }
    None
}

/// When the giver owes a Fix whose condition is live, the only clues are
/// the ones that give it, ranked by the negative information they add.
#[allow(clippy::too_many_lines)]
fn required_fix_candidates(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    replay: &HGroupState,
) -> Option<Vec<ClueProposal>> {
    let view = deductions.view();
    if let Some(required) = replay
        .required_fixes
        .iter()
        .find(|obligation| {
            obligation.required.actor == view.observer
                && fix_condition_is_live(view, obligation.condition)
        })
        .map(|obligation| obligation.required)
    {
        let target_hand = &view.hands[required.target.index()];
        let required_focus_card = target_hand.iter().find(|card| card.id == required.focus);
        let required_candidates = view
            .legal_actions()
            .into_iter()
            .filter_map(|action| {
                let Action::Clue { target, clue } = action else {
                    return None;
                };
                let touched = target_hand
                    .iter()
                    .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
                    .map(|card| card.id)
                    .collect::<Vec<_>>();
                let unambiguously_stops_play = required_focus_card.is_some_and(|card| {
                    let mut facts = card.clues;
                    facts.add_positive_clue(clue);
                    let possibilities = IdentitySet::from_mask(facts.identity_mask());
                    !possibilities.is_empty()
                        && possibilities
                            .iter()
                            .all(|identity| !is_playable_now(view, identity))
                });
                let contradicts_promised_play =
                    replay.pending_connections.iter().any(|connection| {
                        connection.actor == required.target
                            && connection.cards.contains(&required.focus)
                            && replay.pending_connections.is_active(connection)
                            && !clue.matches(connection.expected)
                    });
                (target == required.target
                    && clue.matches(required.identity)
                    && touched.contains(&required.focus)
                    // A Fix is interpreted before ordinary direct-clue
                    // playability. Contradicting the identity promised for
                    // this exact Finesse position proves that the blind play
                    // was a lie, even if the new positive clue alone would
                    // still allow some other playable identity.
                    && (contradicts_promised_play || unambiguously_stops_play)
                    && required_focus_card.is_some_and(|card| !card.clues.has_positive_clue(clue))
                    && !prospective_clue_has_unsafe_connection(
                        view,
                        profile,
                        target,
                        required.focus,
                        clue,
                        &touched,
                        false,
                    ))
                .then(|| {
                    let information =
                        convention_information_value(view, profile, replay, target, clue, &touched);
                    (
                        ClueProposal::new(
                            action,
                            Some(HGroupMoveKind::FixClue),
                            ClueValue::new(600),
                            CluePurpose::Fix,
                            ClueSchedule::new(false, false),
                            0,
                        ),
                        touched,
                        information,
                    )
                })
            })
            .collect::<Vec<_>>();
        if !required_candidates.is_empty() {
            let comparison_keys = required_candidates
                .iter()
                .map(|(candidate, touched, information)| {
                    let color_tie_break = matches!(
                        candidate.action,
                        Action::Clue {
                            clue: Clue::Suit(_),
                            ..
                        }
                    ) && required_candidates.iter().any(
                        |(alternative, other_touched, other_information)| {
                            matches!(
                                alternative.action,
                                Action::Clue {
                                    target,
                                    clue: Clue::Rank(_),
                                } if target == candidate.target()
                            ) && other_touched == touched
                                && other_information == information
                        },
                    );
                    (*information, color_tie_break)
                })
                .collect::<Vec<_>>();
            let information_ranks = comparison_keys
                .iter()
                .map(|key| {
                    comparison_keys
                        .iter()
                        .filter(|alternative| *alternative < key)
                        .count()
                })
                .collect::<Vec<_>>();
            return Some(
                required_candidates
                    .into_iter()
                    .zip(information_ranks)
                    .map(|((mut candidate, _, _), information_rank)| {
                        // Valid Fixes are compared by recipient-visible negative
                        // information. The Level 1 color preference is retained
                        // only as the final tie-break for identical touch sets.
                        candidate.value.add_information(
                            u16::try_from(information_rank).unwrap_or(u16::MAX - candidate.score()),
                        );
                        candidate
                    })
                    .collect(),
            );
        }
    }
    None
}

/// What each player would read if one legal clue were given.
///
/// Recognition (the history reducer run on the position after the clue) is
/// the only place a clue's convention meaning is decided. Candidate
/// generation asks it here, then adds only what recognition cannot know: the
/// giver's safety checks and the clue's value.
struct ClueReading {
    compiled: Option<super::prospective::CompiledProspectiveClue>,
}

impl ClueReading {
    fn new(
        view: &PlayerView,
        profile: HGroupProfile,
        target: PlayerId,
        clue: Clue,
        touched: &[CardId],
    ) -> Self {
        Self {
            compiled: super::prospective::compiled_prospective_clue(
                view, profile, target, clue, touched,
            ),
        }
    }

    /// The full prospective analysis, for checks beyond a signal's kind.
    const fn compiled(&self) -> Option<&super::prospective::CompiledProspectiveClue> {
        self.compiled.as_ref()
    }

    /// True when `reader` records a signal of `kind` for this clue.
    fn reads(&self, reader: PlayerId, kind: HGroupMoveKind) -> bool {
        self.compiled
            .as_ref()
            .and_then(|compiled| compiled.signal_kinds(reader))
            .is_some_and(|kinds| kinds.contains(&kind))
    }

    /// Every signal `reader` records for this clue.
    fn kinds(&self, reader: PlayerId) -> Vec<HGroupMoveKind> {
        self.compiled
            .as_ref()
            .and_then(|compiled| compiled.signal_kinds(reader))
            .unwrap_or_default()
    }

    /// Every signal any player records for this clue, without repeats.
    fn team_kinds(&self, view: &PlayerView) -> Vec<HGroupMoveKind> {
        let mut kinds = Vec::new();
        for player in 0..view.hands.len() {
            let reader = PlayerId::from_index(player);
            for kind in self.kinds(reader) {
                if !kinds.contains(&kind) {
                    kinds.push(kind);
                }
            }
        }
        kinds
    }

    /// The giver's own Tempo Clue reading of this clue.
    fn tempo(&self, view: &PlayerView) -> Option<super::facts::TempoRecord> {
        self.compiled
            .as_ref()?
            .projection(view.current_player)?
            .replay
            .cards
            .facts
            .tempo_reading(view.turn)
    }

    /// True when any player records a signal of `kind` for this clue.
    fn anyone_reads(&self, view: &PlayerView, kind: HGroupMoveKind) -> bool {
        (0..view.hands.len()).any(|player| self.reads(PlayerId::from_index(player), kind))
    }
}

#[allow(clippy::too_many_lines)]
pub(super) fn advanced_clue_candidates(
    view: &PlayerView,
    replay: &HGroupState,
    gotten: &CardSet,
    giver_has_playable_now: bool,
    convention_cards: &[HGroupCardInference],
    profile: HGroupProfile,
) -> Vec<ClueProposal> {
    if view.clue_tokens == 0 {
        return Vec::new();
    }
    let actor_locked = replay.hands[view.observer.index()]
        .iter()
        .all(|card| gotten.contains(card) || replay.cards.chop_moved.contains(card));
    let secured_finish = super::decision::secured_finish_without_discard(view, replay);
    let endgame_stalling = view.deck_size <= view.hands.len() || secured_finish;
    // Severity 2: a Double Discard situation permits the same stalls.
    let double_discard =
        super::double_discard_identity(view, chop(&replay.hands[view.observer.index()], gotten))
            .is_some();
    let stalling = replay.early_game
        || double_discard
        || actor_locked
        || view.clue_tokens == MAX_CLUE_TOKENS
        || endgame_stalling;
    let promptable = replay.promptable();
    let previously_fixed = replay.cards.facts.fixed_cards();
    let mut candidates = Vec::new();
    for action in view.legal_actions() {
        let Action::Clue { target, clue } = action else {
            continue;
        };
        let hand = &view.hands[target.index()];
        let layout = &replay.hands[target.index()];
        let touched = hand
            .iter()
            .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
            .map(|card| card.id)
            .collect::<Vec<_>>();
        if touched.is_empty() {
            continue;
        }
        let reading = ClueReading::new(view, profile, target, clue, &touched);
        let newly_touched = touched
            .iter()
            .copied()
            .filter(|card| !gotten.contains(card) && !replay.cards.chop_moved.contains(card))
            .collect::<Vec<_>>();
        let newly_informed = touched
            .iter()
            .copied()
            .filter(|card| !promptable.contains(card))
            .collect::<Vec<_>>();
        let only_confirms_existing_connections =
            only_confirms_existing_connections(replay, target, clue, &touched);
        if only_confirms_existing_connections {
            // Every touched card already has the same identity promise, and
            // at least one is the active connection step. Naming that due
            // card directly neither creates a play nor repairs a
            // contradiction, so the clue cannot acquire a second life as
            // Out-of-Order Play, Tempo, or another advanced label. A clue
            // that touches only a later layer is different: it can be a
            // continuation that tells the recipient to demonstrate the
            // active connector now.
            // Source: https://hanabi.github.io/level-1/#minimum-clue-value-principle
            continue;
        }
        let identities = touched
            .iter()
            .filter_map(|card| identity_of(view, *card))
            .collect::<Vec<_>>();
        let all_trash = touched.iter().copied().all(|card| {
            hand.iter()
                .find(|candidate| candidate.id == card)
                .is_some_and(|card| {
                    let mut facts = card.clues;
                    facts.add_positive_clue(clue);
                    IdentitySet::from_mask(facts.identity_mask())
                        .iter()
                        .all(|identity| card_is_trash(view, identity))
                })
        });
        let playable = touched
            .iter()
            .filter(|card| !previously_fixed.contains(card))
            .filter(|card| {
                super::sight_of(view, **card).is_seen_as(|identity| is_playable_now(view, identity))
            })
            .count();
        let off_chop_five = clue == Clue::Rank(Rank::Five)
            && identities
                .iter()
                .any(|identity| identity.rank == Rank::Five)
            && chop(layout, gotten).is_none_or(|card| !touched.contains(&card));
        let five_chop_moved = (rule_enabled(profile, HGroupRuleId::ChopMoves)
            && clue == Clue::Rank(Rank::Five))
        .then(|| five_chop_moved_card(layout, &touched, gotten))
        .flatten();
        let five_chop_move = five_chop_moved.is_some()
            && !stalling
            && reading.anyone_reads(view, HGroupMoveKind::FiveChopMove);
        let five_chop_move_has_value = five_chop_moved
            .and_then(|moved| identity_of(view, moved).map(|identity| (moved, identity)))
            .is_some_and(|(moved, identity)| {
                is_eventually_useful(view, identity)
                    && !view.hands.iter().flatten().any(|card| {
                        card.id != moved
                            && promptable.contains(&card.id)
                            && (card.identity == Some(identity)
                                || convention_cards.iter().any(|note| {
                                    note.card == card.id && note.identities.contains(identity)
                                }))
                    })
            });
        let five_pulled = off_chop_five
            .then(|| five_pulled_card(layout, &touched, gotten))
            .flatten();
        // Recognition decides which 5 technique an off-chop 5 clue is; the
        // generator only nominates the clue and scores it.
        // https://hanabi.github.io/level-19/
        let five_tech_kind = five_pulled.and_then(|_| {
            [
                HGroupMoveKind::FiveNumberDischarge,
                HGroupMoveKind::FivePull,
                HGroupMoveKind::FiveNumberEjection,
            ]
            .into_iter()
            .find(|kind| reading.anyone_reads(view, *kind))
        });
        let clue_focus = focus(layout, &touched, chop(layout, gotten), gotten);
        let recipient_known_playable = subjective_convention_cards(view, profile, target)
            .map_or_else(CardSet::default, |cards| {
                cards
                    .into_iter()
                    .filter(|card| {
                        !card.identities.is_empty()
                            && card
                                .identities
                                .iter()
                                .all(|identity| is_playable_now(view, identity))
                    })
                    .map(|card| card.card)
                    .collect()
            });
        let mut recipient_playing = subjective_playable_cards(view, profile, target).map_or_else(
            || replay.cards.already_playing.materialized().clone(),
            |cards| cards.into_iter().collect::<CardSet>(),
        );
        recipient_playing.extend(replay.clues.iter().filter_map(|prior| {
            (prior.target == target
                && matches!(
                    prior.kind,
                    HGroupClueKind::Play | HGroupClueKind::PlayOrSave
                )
                && prior.focus_identities.len() == 1
                && layout.contains(&prior.focus))
            .then_some(prior.focus)
        }));
        // A first clue on a Chop-Moved card is a normal Play Clue, not
        // Tempo. Protection alone does not establish a future play.
        // https://hanabi.github.io/level-6/#chop-moves--tempo-clues
        let tempo = newly_informed.is_empty()
            && touched.iter().any(|card| {
                !previously_fixed.contains(card)
                    && !recipient_playing.contains(card)
                    && !recipient_known_playable.contains(card)
                    && !replay.cards.forced_playable.contains(card)
                    && !replay.pending_connections.iter().any(|connection| {
                        connection.actor == target && connection.cards.contains(card)
                    })
                    && super::sight_of(view, *card)
                        .is_seen_as(|identity| is_playable_now(view, identity))
            });
        // Cheap pre-filter only; recognition decides whether this is a Tempo
        // Clue and what it means.
        let tempo_reading = (rule_enabled(profile, HGroupRuleId::TempoCluesAndClarity) && tempo)
            .then(|| reading.tempo(view))
            .flatten();
        let fills_in = touched.iter().copied().any(|card| {
            hand.iter()
                .find(|candidate| candidate.id == card)
                .is_some_and(|card| !card.clues.has_positive_clue(clue))
        });
        let false_two_save_on_five =
            false_two_save_on_five(view, replay, gotten, target, clue, &touched);
        if false_two_save_on_five {
            // A repeated 5 transfers the identity of a previously lost saved
            // 2 onto the recipient's chop. The giver sees that chop and must
            // not use the clue as a generic stall when the promise is false.
            continue;
        }
        let stops_bad_existing_play = stops_bad_existing_play(
            view,
            replay,
            gotten,
            convention_cards,
            target,
            clue,
            &touched,
        );
        let duplicate_touch = identities.len() != identity_set(identities.iter().copied()).len();
        let ejection_actor = next_player(view.current_player, view.hands.len());
        let unresolved_same_clue_connector = target == ejection_actor
            && clue_focus
                .and_then(|focus| identity_of(view, focus).map(|identity| (focus, identity)))
                .is_some_and(|(focus, identity)| {
                    let height = view.play_stacks[identity.suit.index()].len();
                    usize::from(identity.rank.number()) > height + 1
                        && touched.iter().copied().any(|card| {
                            card != focus
                                && !promptable.contains(&card)
                                && super::sight_of(view, card).is_seen_as(|connector| {
                                    connector.suit == identity.suit
                                        && usize::from(connector.rank.number()) > height
                                        && connector.rank.number() < identity.rank.number()
                                })
                        })
                });
        if unresolved_same_clue_connector {
            // A connector introduced by this clue is not Promptable yet. If
            // the recipient acts next, nobody can give the Out-of-Order Fix
            // needed to distinguish it from the delayed focus.
            continue;
        }
        let no_information_one_fix = clue == Clue::Rank(Rank::One)
            && newly_touched.is_empty()
            && !fills_in
            && touched
                .iter()
                .all(|card| replay.cards.explicitly_clued.contains(card));
        if no_information_one_fix
            && clue_focus
                .and_then(|focus| identity_of(view, focus))
                .is_some_and(|identity| !card_is_trash(view, identity))
        {
            // Re-cluing remaining 1s tells the recipient to skip the next
            // one as a no-information Fix. The giver can see that card and
            // must not send this signal when it is still useful.
            continue;
        }
        let fix = newly_touched.is_empty()
            && touched
                .iter()
                .all(|card| replay.cards.explicitly_clued.contains(card))
            && ((fills_in && (duplicate_touch || stops_bad_existing_play))
                || no_information_one_fix);
        // The reactor, not the giver, counts their own assigned blind steps.
        // Use the same owner projection as execution rather than counting
        // missing ranks across the team a second time here.
        // https://hanabi.github.io/level-16/#the-5-color-ejection-5ce
        let five_ejection = matches!(clue, Clue::Suit(_))
            && reading.reads(ejection_actor, HGroupMoveKind::FiveColorEjection);
        let ejection_playable = finesse_position(
            &view.hands[ejection_actor.index()],
            &replay.cards.explicitly_clued,
            1,
        )
        .and_then(|card| card.identity)
        .is_some_and(|identity| is_playable_now(view, identity));
        if rule_enabled(profile, HGroupRuleId::EjectionsAndDischarges)
            && five_ejection
            && !ejection_playable
        {
            // The clue still means Ejection to its recipient even when the
            // intended second-position blind play would strike. It cannot be
            // rescued by classifying the same clue as an 8 Clue Save or Stall.
            continue;
        }
        // Touching multiple *known* trash cards is not an Unknown Trash
        // Discharge. Its blind response must be established by the reactor's
        // interpretation, not invented by candidate admission from touch count.
        // https://hanabi.github.io/level-16/#the-unknown-trash-discharge-1-for-1-form-utd
        let unknown_discharge = reading
            .reads(ejection_actor, HGroupMoveKind::UnknownTrashDischarge)
            || reading.reads(ejection_actor, HGroupMoveKind::UnknownDupeDischarge);
        let all_touched_trash = identities.len() == touched.len()
            && identities
                .iter()
                .all(|identity| card_is_trash(view, *identity));
        let trash_ignition = !newly_touched.is_empty()
            && all_touched_trash
            && view.deck_size <= view.hands.len()
            && layout
                .iter()
                .copied()
                .find(|card| !gotten.contains(card) && !touched.contains(card))
                .is_none_or(|card| {
                    super::sight_of(view, card).is_seen_as(|identity| {
                        card_is_trash(view, identity) || is_playable_now(view, identity)
                    })
                });
        let double_ignition_available = (1..view.hands.len())
            .filter_map(|distance| {
                let player = (view.current_player.index() + distance) % view.hands.len();
                finesse_position(&view.hands[player], gotten, 0)
                    .and_then(|card| card.identity)
                    .filter(|identity| is_playable_now(view, *identity))
            })
            .count()
            >= 2;
        let unnecessary_ignition = rule_enabled(profile, HGroupRuleId::UnnecessaryMoves)
            && !identities.is_empty()
            && identities
                .iter()
                .all(|identity| !is_eventually_useful(view, *identity))
            && reading.reads(view.observer, HGroupMoveKind::UnnecessaryIgnition);
        if unnecessary_ignition
            && reading
                .compiled()
                .is_some_and(|compiled| compiled.unnecessary_ignition_duplicates_play(view))
        {
            // Recognition still describes what an illegal clue would promise.
            // Admission must not use a forced duplicate as the efficiency
            // benchmark against which safe clues are penalized.
            continue;
        }
        let discharge_playable = finesse_position(
            &view.hands[ejection_actor.index()],
            &replay.cards.explicitly_clued,
            2,
        )
        .and_then(|card| card.identity)
        .is_some_and(|identity| is_playable_now(view, identity));
        if rule_enabled(profile, HGroupRuleId::EjectionsAndDischarges)
            && unknown_discharge
            && !discharge_playable
            && !unnecessary_ignition
            && !(rule_enabled(profile, HGroupRuleId::Ignition)
                && trash_ignition
                && double_ignition_available)
        {
            // A Discharge is a promise that the next player's Third Finesse
            // Position will play. The clue giver can see that card and must
            // not create a forced misplay.
            continue;
        }
        let has_elimination_notes = replay.cards.facts.identity_claims().iter().any(|claim| {
            claim.source == HGroupMoveKind::Elimination && claim.target == Some(target)
        });
        let safe_generic_play = generic_play_is_safe(
            view,
            replay,
            convention_cards,
            profile,
            target,
            clue,
            &touched,
            clue_focus,
        );
        let elimination = has_elimination_notes
            && touched.len() == 1
            && replay.cards.explicitly_clued.contains(&touched[0])
            && fills_in
            && !replay
                .pending_connections
                .iter()
                .any(|connection| connection.focus == touched[0])
            && safe_generic_play;
        let delayed = identities.iter().find(|identity| {
            usize::from(identity.rank.number()) > view.play_stacks[identity.suit.index()].len() + 1
        });
        let respects_good_touch = good_touch(GoodTouchContext {
            view,
            newly_touched: &newly_informed,
            clue: None,
            explicitly_clued: &promptable,
            fixed_cards: previously_fixed,
            convention_cards,
        });
        let out_of_order = out_of_order_shape(
            view,
            replay,
            gotten,
            target,
            clue,
            &touched,
            clue_focus,
            safe_generic_play && respects_good_touch,
        );
        let bluff_kind = generator_bluff_kind(
            view,
            replay,
            gotten,
            convention_cards,
            target,
            clue,
            clue_focus,
        );
        let distinct_touched_identities = identity_set(identities.iter().copied());
        let every_touched_card_is_playable = identities.len() == touched.len()
            && playable == identities.len()
            && distinct_touched_identities.len() == identities.len();
        let charm = four_charm_shape(
            view,
            replay,
            gotten,
            profile,
            target,
            clue_focus,
            &newly_touched,
            safe_generic_play,
        );
        let eight_clue_save = eight_clue_save(
            view,
            replay,
            gotten,
            convention_cards,
            profile,
            target,
            clue_focus,
        );
        let trash_chop_move = rule_enabled(profile, HGroupRuleId::ChopMoves)
            && reading.reads(target, HGroupMoveKind::TrashChopMove);
        let max_signal = named_extra_signal(view, profile, &reading, target);

        if max_signal == Some(HGroupMoveKind::TrashPushDischarge) {
            // Recognition from the blind player's perspective is not proof
            // that the giver can safely discharge that card. In a forecast,
            // the root observer's hidden hand must stay hidden to planning;
            // a receiver's hypothetical y3 cannot supply its own evidence.
            // https://hanabi.github.io/extras/discharges/#the-trash-push-discharge-tpd
            let actor = next_player(view.observer, view.hands.len());
            let safe = reading
                .compiled()
                .and_then(|compiled| compiled.projection(actor))
                .is_some_and(|projection| {
                    projection.replay.signals.iter().any(|signal| {
                        signal.turn == view.turn
                            && signal.kind == HGroupMoveKind::TrashPushDischarge
                            && signal.target == Some(actor)
                            && signal
                                .cards
                                .first()
                                .and_then(|card| identity_of(view, *card))
                                .is_some_and(|identity| is_playable_now(view, identity))
                    })
                });
            if !safe {
                continue;
            }
        }

        if max_signal == Some(HGroupMoveKind::LieComponentFinesse)
            && clue_focus
                .and_then(|focus| identity_of(view, focus))
                .is_none_or(|identity| !is_eventually_useful(view, identity))
        {
            // Recipient-side uncertainty cannot make a lie-component line
            // legal when the giver can see that its promised focus is already
            // trash. Reject the whole clue rather than falling through to a
            // lower-precedence advanced meaning.
            // Source: https://hanabi.github.io/extras/special-finesses/#finesses-with-a-lie-component
            continue;
        }

        let all_previously_touched = newly_touched.is_empty();
        // The shape tests below only nominate; a Double Ignition is one only
        // when a player reads it.
        let replay_ignition = all_previously_touched
            && every_touched_card_is_playable
            && !stalling
            && reading.anyone_reads(view, HGroupMoveKind::ReplayDoubleIgnition);
        let poke_ignition = all_previously_touched
            && all_touched_trash
            && !stalling
            && reading.anyone_reads(view, HGroupMoveKind::PokeDoubleIgnition);
        let distribution = rule_enabled(profile, HGroupRuleId::EndGame)
            && view.deck_size <= view.hands.len()
            && reading.reads(view.observer, HGroupMoveKind::DistributionClue);
        let double_bluff = double_bluff_is_safe(view, replay, profile, &reading);
        // A Chop Move Ignition is read by the giver's next player, who sees
        // that the Chop Moved card was playable and could have been Play
        // Clued directly. It replaces the apparent Bluff on that player.
        // It promises that player an immediate blind-play, so (as in its
        // recognizer) it has no value when they already owe a play.
        // Source: https://hanabi.github.io/level-21/#the-chop-move-ignition-cmi-with-1-card-chop-moved
        let ignited = next_player(view.current_player, view.hands.len());
        let ignited_is_occupied = replay.pending_connections.iter().any(|connection| {
            connection.actor == ignited && replay.pending_connections.is_active(connection)
        }) || replay.hands[ignited.index()]
            .iter()
            .any(|card| replay.cards.owes_play(*card));
        let chop_move_ignition = !ignited_is_occupied
            && rule_enabled(profile, HGroupRuleId::Ignition)
            && reading.reads(ignited, HGroupMoveKind::ChopMoveIgnition);
        let classification = if double_bluff {
            Some((HGroupMoveKind::DoubleBluff, 336))
        } else if chop_move_ignition {
            Some((HGroupMoveKind::ChopMoveIgnition, 360))
        } else if unnecessary_ignition {
            Some((HGroupMoveKind::UnnecessaryIgnition, 360))
        } else if rule_enabled(profile, HGroupRuleId::Ignition)
            && (replay_ignition
                || poke_ignition
                || (trash_ignition
                    && reading.anyone_reads(view, HGroupMoveKind::TrashDoubleIgnition)))
            && double_ignition_available
        {
            Some((
                if replay_ignition {
                    HGroupMoveKind::ReplayDoubleIgnition
                } else if poke_ignition {
                    HGroupMoveKind::PokeDoubleIgnition
                } else {
                    HGroupMoveKind::TrashDoubleIgnition
                },
                360,
            ))
        } else if distribution {
            Some((HGroupMoveKind::DistributionClue, 350))
        } else if max_signal == Some(HGroupMoveKind::JustInTimeFix) {
            Some((HGroupMoveKind::JustInTimeFix, 500))
        } else if max_signal == Some(HGroupMoveKind::FakeSave) {
            Some((HGroupMoveKind::FakeSave, 450))
        } else if max_signal == Some(HGroupMoveKind::LieComponentFinesse) {
            // This line is intentionally below every equally efficient
            // truthful Finesse. Whole-line action coverage can still make it
            // beat an unrelated one-for-one play.
            // Source: https://hanabi.github.io/extras/special-finesses/#finesses-with-a-lie-component
            Some((HGroupMoveKind::LieComponentFinesse, 300))
        } else if rule_enabled(profile, HGroupRuleId::BasicStrategy) && fix {
            Some((HGroupMoveKind::FixClue, 500))
        } else if rule_enabled(profile, HGroupRuleId::EjectionsAndDischarges) && five_ejection {
            Some((HGroupMoveKind::Ejection, 290))
        } else if rule_enabled(profile, HGroupRuleId::EjectionsAndDischarges) && unknown_discharge {
            Some((HGroupMoveKind::Discharge, 285))
        } else if rule_enabled(profile, HGroupRuleId::Elimination) && elimination {
            Some((HGroupMoveKind::Elimination, 230))
        } else if rule_enabled(profile, HGroupRuleId::OutOfOrderPlay)
            && out_of_order
            && reading.anyone_reads(view, HGroupMoveKind::OccupiedPlay)
        {
            // The structural shape is not enough: an Out-of-Order Play Clue
            // must add a physical clue fact to the wrongly focused card. A
            // literal repeat creates no new play or protection and therefore
            // fails Minimum Clue Value. Keep this as an explicit terminal
            // classification so the same clue cannot fall through to a
            // lower-precedence advanced label.
            // Sources:
            // - https://hanabi.github.io/level-1/#minimum-clue-value-principle
            // - https://hanabi.github.io/level-20/#the-out-of-order-play-clue-triple-o--ooo
            fills_in.then_some((HGroupMoveKind::OccupiedPlay, 220))
        } else if let Some(kind) = max_signal {
            let score = named_extra_score(kind);
            Some((kind, score))
        } else if let Some(reading) = tempo_reading {
            // The giver's own recognition decides valuable, Stall or Chop
            // Move; this branch only names it. It precedes Trash Chop Move:
            // Level 6 gives a clue with both appearances the Tempo meaning.
            // - https://hanabi.github.io/level-6/#the-valuable-tempo-clue
            // - https://hanabi.github.io/level-6/#the-tempo-clue-stall-a-non-valuable-tempo-clue
            // - https://hanabi.github.io/level-6/#the-tempo-clue-chop-move-tccm
            Some(match reading.reading {
                super::facts::TempoReading::Valuable => (HGroupMoveKind::TempoClue, 205),
                super::facts::TempoReading::Stall => (HGroupMoveKind::TempoClue, 90),
                super::facts::TempoReading::ChopMove { .. } => {
                    (HGroupMoveKind::TempoClueChopMove, 180)
                }
            })
        } else if trash_chop_move
            && !trash_chop_move_saves_a_needed_card(
                view,
                layout,
                &touched,
                gotten,
                convention_cards,
            )
        {
            // A TCM that pseudo-saves nothing has no Minimum Clue Value
            // (user ruling, p4v0s415 reviewed branch #32).
            None
        } else if trash_chop_move {
            // https://hanabi.github.io/level-4/#the-trash-chop-move-tcm
            // A TCM both protects the cards to the right of its trash focus
            // and gives the recipient a demonstrated safe discard. Spending
            // the token is urgent when it moves a still-useful chop, but not
            // when the nominal chop has already become trash.
            Some((
                HGroupMoveKind::TrashChopMove,
                trash_chop_move_score(view, replay, gotten, convention_cards, target),
            ))
        } else if five_chop_move {
            // A Chop Move on an identity already secured elsewhere protects
            // only convention trash and has no Minimum Clue Value. Do not let
            // the same physical clue fall through to 5 Pull or Play meaning.
            five_chop_move_has_value.then_some((HGroupMoveKind::FiveChopMove, 210))
        } else if let Some(kind) =
            five_tech_kind.filter(|_| rule_enabled(profile, HGroupRuleId::FiveTech))
        {
            Some((kind, 150))
        } else if rule_enabled(profile, HGroupRuleId::Extras)
            && respects_good_touch
            && !newly_touched.is_empty()
            && touched.len() > newly_touched.len()
            && delayed.is_none()
            && reading.anyone_reads(view, HGroupMoveKind::Extra)
        {
            Some((HGroupMoveKind::Extra, 145))
        } else if off_chop_five
            && stalling
            && playable == 0
            && !newly_touched.is_empty()
            && reading.anyone_reads(view, HGroupMoveKind::FiveStall)
        {
            Some((HGroupMoveKind::FiveStall, 80))
        } else if charm {
            // A 4 Charm is still a Play Clue on the focused 4, while also
            // producing the next player's Fourth-Finesse-Position play.
            // Value it like an ordinary Play Clue; its named two-action line
            // supplies the efficiency comparison.
            // Source: https://hanabi.github.io/level-23/#the-4-charm
            Some((HGroupMoveKind::Charm, 400))
        } else if eight_clue_save {
            Some((HGroupMoveKind::SaveClue, 50))
        } else if rule_enabled(profile, HGroupRuleId::Stalling)
            && newly_touched.is_empty()
            && (actor_locked
                || double_discard
                || view.clue_tokens == MAX_CLUE_TOKENS
                || endgame_stalling)
        {
            if reading.anyone_reads(view, HGroupMoveKind::FillInClue)
                && super::prospective::fill_in_narrows_superposition(
                    view, profile, target, clue, &touched,
                )
            {
                Some((HGroupMoveKind::FillInClue, 40))
            } else {
                // Level 8 recommends re-cluing already playable cards when
                // Burning. This is clearer than re-cluing a delayed promise.
                // https://hanabi.github.io/level-8/#burning-end-game-stalling
                Some((
                    HGroupMoveKind::Burn,
                    burn_clue_score(view, target, clue, playable > 0),
                ))
            }
        } else {
            None
        };
        let mut classifications = Vec::new();
        if !chop_move_ignition
            && bluff_kind.is_some_and(|kind| {
                rule_enabled(profile, HGroupRuleId::Bluffs)
                    && (kind == BluffTargetKind::Ordinary
                        || rule_enabled(profile, HGroupRuleId::IntermediateBluffs))
            })
        {
            classifications.push((
                HGroupMoveKind::Bluff,
                330 + 2 * u16::try_from(newly_touched.len().saturating_add(1)).unwrap_or(u16::MAX),
            ));
        }
        classifications.extend(classification);
        let inputs = AdvancedProposalInputs {
            view,
            replay,
            gotten,
            profile,
            reading: &reading,
            target,
            clue,
            action,
            touched: &touched,
            newly_touched: &newly_touched,
            clue_focus,
            max_signal,
            giver_has_playable_now,
            all_trash,
            safe_generic_play,
            playable,
            five_pulled,
        };
        candidates.extend(
            classifications
                .into_iter()
                .filter_map(|(kind, score)| advanced_proposal(&inputs, kind, score)),
        );
    }
    candidates
}

/// Every touched card already carries this clue's identity promise, and at
/// least one is the active connection step.
fn only_confirms_existing_connections(
    replay: &HGroupState,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> bool {
    !touched.is_empty()
        && touched.iter().all(|card| {
            replay.pending_connections.iter().any(|connection| {
                connection.actor == target
                    && connection.cards.contains(card)
                    && clue.matches(connection.expected)
            })
        })
        && touched.iter().any(|card| {
            replay.pending_connections.iter().any(|connection| {
                connection.actor == target
                    && connection.cards.contains(card)
                    && clue.matches(connection.expected)
                    && replay.pending_connections.is_active(connection)
            })
        })
}

/// A repeated 5 clue would move a previously lost 2 Save's identity onto a
/// chop the giver can see is something else.
fn false_two_save_on_five(
    view: &PlayerView,
    replay: &HGroupState,
    gotten: &CardSet,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> bool {
    let layout = &replay.hands[target.index()];
    clue == Clue::Rank(Rank::Five)
        && touched
            .iter()
            .all(|card| replay.cards.explicitly_clued.contains(card))
        && chop(layout, gotten).is_some_and(|target_chop| {
            let saved_twos = replay.clues.iter().rev().find_map(|interpretation| {
                let twos = interpretation
                    .save_identities
                    .iter()
                    .filter(|identity| {
                        identity.rank == Rank::Two && is_eventually_useful(view, *identity)
                    })
                    .collect::<IdentitySet>();
                (!twos.is_empty() && !layout.contains(&interpretation.focus)).then_some(twos)
            });
            saved_twos.is_some_and(|twos| {
                super::sight_of(view, target_chop).may_be(|actual| !twos.contains(actual))
            })
        })
}

/// The clue touches a card the recipient was going to play that the giver
/// sees is not playable, without confirming its existing promise.
fn stops_bad_existing_play(
    view: &PlayerView,
    replay: &HGroupState,
    gotten: &CardSet,
    convention_cards: &[HGroupCardInference],
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> bool {
    touched.iter().copied().any(|card| {
        let has_existing_play = replay.cards.owes_play(card)
            || replay
                .pending_connections
                .iter()
                .any(|connection| connection.actor == target && connection.cards.contains(&card));
        let confirms_existing_promise = convention_cards
            .iter()
            .find(|knowledge| knowledge.card == card)
            .is_some_and(|knowledge| {
                knowledge
                    .identities
                    .iter()
                    .any(|identity| clue.matches(identity))
            })
            || replay.pending_connections.iter().any(|connection| {
                connection.actor == target
                    && connection.cards.contains(&card)
                    && clue.matches(connection.expected)
                    && replay.pending_connections.is_active(connection)
            });
        has_existing_play
            && !confirms_existing_promise
            && super::sight_of(view, card).is_seen_as(|identity| {
                !is_playable_now(view, identity)
                    && !convention_playable(view, gotten, card, identity)
                    && !replay.pending_connections.iter().any(|connection| {
                        connection.focus == card && replay.pending_connections.is_active(connection)
                    })
            })
    })
}

/// Which Bluff a clue on this focus would be for the next player, judged
/// from the cards the giver sees.
fn generator_bluff_kind(
    view: &PlayerView,
    replay: &HGroupState,
    gotten: &CardSet,
    convention_cards: &[HGroupCardInference],
    target: PlayerId,
    clue: Clue,
    clue_focus: Option<CardId>,
) -> Option<BluffTargetKind> {
    clue_focus
        .and_then(|focus| identity_of(view, focus))
        .and_then(|focus| {
            let actor = next_player(view.current_player, view.hands.len());
            if !bluff_target_order_is_legal(clue, actor, target) {
                return None;
            }
            if super::bluff::bluff_is_queued(&replay.pending_connections, actor, None) {
                return None;
            }
            let height = view.play_stacks[focus.suit.index()].len();
            let connector = Card::new(focus.suit, *Rank::ALL.get(height)?);
            if super::bluff::bluff_connector_is_promised(
                view,
                &replay.hands,
                &replay.cards.already_playing,
                &replay.pending_connections,
                connector,
                None,
            ) {
                return None;
            }
            let kind = if bluff_focus_is_one_away(view, focus, gotten, convention_cards) {
                BluffTargetKind::Ordinary
            } else if clue == Clue::Rank(Rank::Three)
                && focus.rank == Rank::Three
                && is_eventually_useful(view, focus)
                && !is_playable_now(view, focus)
            {
                BluffTargetKind::Three
            } else {
                return None;
            };
            let blind = view.hands[actor.index()]
                .iter()
                .rev()
                .find(|candidate| !gotten.contains(&candidate.id))?;
            let actual = blind.identity?;
            if !is_playable_now(view, actual) || bluff_play_connects(clue, actual) {
                return None;
            }
            Some(kind)
        })
}

/// At 8 clues, a clue on an unprotected card off chop saves it when it is
/// still useful and not already gotten elsewhere.
/// <https://hanabi.github.io/level-9/#the-8-clue-save-8cs>
fn eight_clue_save(
    view: &PlayerView,
    replay: &HGroupState,
    gotten: &CardSet,
    convention_cards: &[HGroupCardInference],
    profile: HGroupProfile,
    target: PlayerId,
    clue_focus: Option<CardId>,
) -> bool {
    let layout = &replay.hands[target.index()];
    rule_enabled(profile, HGroupRuleId::Stalling)
        && !replay.early_game
        && view.clue_tokens == MAX_CLUE_TOKENS
        && clue_focus.is_some_and(|focus| !gotten.contains(&focus))
        && clue_focus.is_some_and(|focus| layout.last() != Some(&focus))
        && clue_focus
            .and_then(|focus| identity_of(view, focus))
            .is_some_and(|identity| {
                is_eventually_useful(view, identity)
                    && !view.hands.iter().flatten().any(|other| {
                        gotten.contains(&other.id)
                            && Some(other.id) != clue_focus
                            && (other.identity == Some(identity)
                                || convention_cards.iter().any(|note| {
                                    note.card == other.id
                                        && note.identities == IdentitySet::singleton(identity)
                                }))
                    })
            })
}

/// The clue has the shape of an Out-of-Order Play Clue: a delayed focus
/// whose same-suit connector is touched by the same clue, with a Fix still
/// available.
/// <https://hanabi.github.io/level-20/#the-out-of-order-play-clue-triple-o--ooo>
#[allow(clippy::too_many_arguments)]
fn out_of_order_shape(
    view: &PlayerView,
    replay: &HGroupState,
    gotten: &CardSet,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
    clue_focus: Option<CardId>,
    safe_and_good_touch: bool,
) -> bool {
    let hand = &view.hands[target.index()];
    clue_focus
        .and_then(|focus| identity_of(view, focus).map(|identity| (focus, identity)))
        .is_some_and(|(focus, identity)| {
            let height = view.play_stacks[identity.suit.index()].len();
            let fix_is_available = hand
                .iter()
                .find(|card| card.id == focus)
                .is_some_and(|card| {
                    let mut prospective = card.clues;
                    prospective.add_positive_clue(clue);
                    !prospective.has_positive_clue(Clue::Suit(identity.suit))
                        || !prospective.has_positive_clue(Clue::Rank(identity.rank))
                });
            safe_and_good_touch
                && fix_is_available
                && target != next_player(view.current_player, view.hands.len())
                && usize::from(identity.rank.number()) > height + 1
                && touched.iter().copied().any(|card| {
                    card != focus
                        && super::sight_of(view, card).is_seen_as(|candidate| {
                            candidate.suit == identity.suit
                                && candidate.rank.number() > u8::try_from(height).unwrap_or(0)
                                && candidate.rank.number() < identity.rank.number()
                        })
                })
                && out_of_order_connections_accounted(
                    view,
                    target,
                    focus,
                    identity,
                    touched,
                    gotten,
                    &replay.cards.already_playing,
                )
        })
}

/// The Extras convention some player reads into this clue, if any. A
/// Just-in-Time Fix or lie-component Finesse must be the recipient's own
/// reading, and a Discharge does not replace a Play Clue the recipient reads.
fn named_extra_signal(
    view: &PlayerView,
    profile: HGroupProfile,
    reading: &ClueReading,
    target: PlayerId,
) -> Option<HGroupMoveKind> {
    rule_enabled(profile, HGroupRuleId::Extras)
        .then(|| {
            let recipient_signals = reading.kinds(target);
            reading.team_kinds(view).into_iter().find(|kind| {
                matches!(
                    kind,
                    HGroupMoveKind::JustInTimeFix
                        | HGroupMoveKind::FakeSave
                        | HGroupMoveKind::SelfColorBluff
                        | HGroupMoveKind::SelfColorDoubleBluff
                        | HGroupMoveKind::UnknownTrashCharm
                        | HGroupMoveKind::JunkCharm
                        | HGroupMoveKind::TrashPull
                        | HGroupMoveKind::OutOfPositionEjection
                        | HGroupMoveKind::OutOfPositionDischarge
                        | HGroupMoveKind::StackedEjection
                        | HGroupMoveKind::StackedDischarge
                        | HGroupMoveKind::TrashPushDischarge
                        | HGroupMoveKind::TrashPushEjection
                        | HGroupMoveKind::BadChopMoveEjection
                        | HGroupMoveKind::BadTrashFinesseEjection
                        | HGroupMoveKind::TrashFinessePushEjection
                        | HGroupMoveKind::RankChoiceEjection
                        | HGroupMoveKind::LieComponentFinesse
                        | HGroupMoveKind::TrashEjection
                        | HGroupMoveKind::ReplayEjection
                        | HGroupMoveKind::PokeEjection
                ) && (!matches!(
                    kind,
                    HGroupMoveKind::JustInTimeFix | HGroupMoveKind::LieComponentFinesse
                ) || recipient_signals.contains(kind))
                    && !(recipient_signals.contains(&HGroupMoveKind::PlayClue)
                        && matches!(
                            kind,
                            HGroupMoveKind::UnknownTrashDischarge
                                | HGroupMoveKind::UnknownDupeDischarge
                                | HGroupMoveKind::OutOfPositionDischarge
                                | HGroupMoveKind::StackedDischarge
                        ))
            })
        })
        .flatten()
}

/// The next player reads a Double Bluff, and both immediate blind plays work
/// from the cards the giver sees.
/// <https://hanabi.github.io/level-15/#the-double-bluff>
fn double_bluff_is_safe(
    view: &PlayerView,
    replay: &HGroupState,
    profile: HGroupProfile,
    reading: &ClueReading,
) -> bool {
    rule_enabled(profile, HGroupRuleId::DoubleBluffs)
        && reading.compiled().is_some_and(|compiled| {
            // Receiver recognition alone is not giver-side safety:
            // the first reactor cannot see their own finesse card.
            // Both immediate blind plays must work in the giver's
            // view, not merely be imaginable by the receiver.
            // https://hanabi.github.io/level-15/#the-double-bluff
            let first = next_player(view.current_player, view.hands.len());
            let second = next_player(first, view.hands.len());
            let mut heights = core::array::from_fn(|index| {
                u8::try_from(view.play_stacks[index].len()).expect("stack fits in u8")
            });
            [first, second].into_iter().all(|player| {
                let Some(identity) = finesse_position(
                    &view.hands[player.index()],
                    &replay.cards.explicitly_clued,
                    0,
                )
                .and_then(|card| card.identity) else {
                    return false;
                };
                if !is_playable_at(heights, identity) {
                    return false;
                }
                heights[identity.suit.index()] = identity.rank.number();
                true
            }) && compiled
                .signal_kinds(first)
                .is_some_and(|kinds| kinds.contains(&HGroupMoveKind::DoubleBluff))
        })
}

/// The clue has the shape of a 4 Charm: an unplayable focused 4 of an
/// unstarted suit, given past the next player, whose Fourth Finesse Position
/// plays.
/// <https://hanabi.github.io/level-23/#the-4-charm>
#[allow(clippy::too_many_arguments)]
fn four_charm_shape(
    view: &PlayerView,
    replay: &HGroupState,
    gotten: &CardSet,
    profile: HGroupProfile,
    target: PlayerId,
    clue_focus: Option<CardId>,
    newly_touched: &[CardId],
    safe_generic_play: bool,
) -> bool {
    let charm_actor = next_player(view.current_player, view.hands.len());
    let charm_double_bluff_actor = next_player(charm_actor, view.hands.len());
    let charm_double_bluff_available =
        finesse_position(&view.hands[charm_double_bluff_actor.index()], gotten, 0)
            .and_then(|card| card.identity)
            .is_some_and(|identity| is_playable_now(view, identity));
    rule_enabled(profile, HGroupRuleId::Charms)
        && !safe_generic_play
        && !charm_double_bluff_available
        && target != next_player(view.current_player, view.hands.len())
        && clue_focus.is_some_and(|focus| {
            newly_touched.contains(&focus)
                && !gotten.contains(&focus)
                && !was_clued_before(view, view.turn, focus)
                && super::sight_of(view, focus).is_seen_as(|identity| {
                    identity.rank == Rank::Four
                        && view.play_stacks[identity.suit.index()].is_empty()
                        && super::recognition::unassigned_finesse_ranks(
                            view,
                            view.current_player,
                            charm_actor,
                            identity,
                            std::array::from_fn(|suit| {
                                u8::try_from(view.play_stacks[suit].len())
                                    .expect("standard stack height")
                            }),
                            &replay.cards.explicitly_clued,
                            view.turn,
                        ) >= 3
                })
                && finesse_position(&view.hands[charm_actor.index()], gotten, 3)
                    .and_then(|card| card.identity)
                    .is_some_and(|identity| is_playable_now(view, identity))
        })
}

/// The player holds a card they are already due to play (an explicit play,
/// a forced play, or an active connection step) that the giver sees is
/// playable now.
fn has_visible_due_play(view: &PlayerView, replay: &HGroupState, player: PlayerId) -> bool {
    replay.hands[player.index()].iter().any(|card| {
        (replay.cards.owes_play(*card)
            || replay.pending_connections.iter().any(|connection| {
                connection.actor == player
                    && connection.cards.contains(card)
                    && replay.pending_connections.is_active(connection)
            }))
            && super::sight_of(view, *card).is_seen_as(|identity| is_playable_now(view, identity))
    })
}

/// Base value of an Extras convention: Self Color Bluffs like a Bluff,
/// blind-play conventions like an Ejection, the rest like an Extra.
const fn named_extra_score(kind: HGroupMoveKind) -> u16 {
    if matches!(
        kind,
        HGroupMoveKind::SelfColorBluff | HGroupMoveKind::SelfColorDoubleBluff
    ) {
        330
    } else if matches!(
        kind,
        HGroupMoveKind::OutOfPositionEjection
            | HGroupMoveKind::OutOfPositionDischarge
            | HGroupMoveKind::StackedEjection
            | HGroupMoveKind::StackedDischarge
            | HGroupMoveKind::UnknownTrashCharm
            | HGroupMoveKind::JunkCharm
            | HGroupMoveKind::TrashPushDischarge
            | HGroupMoveKind::TrashPushEjection
            | HGroupMoveKind::BadChopMoveEjection
            | HGroupMoveKind::BadTrashFinesseEjection
            | HGroupMoveKind::TrashFinessePushEjection
            | HGroupMoveKind::RankChoiceEjection
            | HGroupMoveKind::TrashEjection
            | HGroupMoveKind::ReplayEjection
            | HGroupMoveKind::PokeEjection
    ) {
        290
    } else {
        145
    }
}

/// A Trash Chop Move is urgent when it moves a still-useful chop, the giver
/// has no known trash of their own to discard instead, and the recipient
/// acts soon.
/// <https://hanabi.github.io/level-4/#the-trash-chop-move-tcm>
fn trash_chop_move_score(
    view: &PlayerView,
    replay: &HGroupState,
    gotten: &CardSet,
    convention_cards: &[HGroupCardInference],
    target: PlayerId,
) -> u16 {
    let layout = &replay.hands[target.index()];
    let protects_useful_chop = chop(layout, gotten)
        .and_then(|card| identity_of(view, card))
        .is_some_and(|identity| is_eventually_useful(view, identity));
    let clued_or_promised = replay.promptable();
    let actor_has_known_trash = replay.hands[view.observer.index()].iter().any(|card| {
        convention_cards
            .iter()
            .find(|note| note.card == *card)
            .is_some_and(|note| {
                !note.identities.is_empty()
                    && note.identities.iter().all(|identity| {
                        is_convention_trash(view, identity, &clued_or_promised, convention_cards)
                    })
            })
    });
    let target_distance =
        (target.index() + view.hands.len() - view.current_player.index()) % view.hands.len();
    if protects_useful_chop && !actor_has_known_trash && target_distance <= 2 {
        310
    } else {
        210
    }
}

/// The focused card is playable now, or its ordinary delayed Play reading is
/// a safe connection.
#[allow(clippy::too_many_arguments)]
fn generic_play_is_safe(
    view: &PlayerView,
    replay: &HGroupState,
    convention_cards: &[HGroupCardInference],
    profile: HGroupProfile,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
    clue_focus: Option<CardId>,
) -> bool {
    let previously_fixed = replay.cards.facts.fixed_cards();
    clue_focus
        .and_then(|focus| identity_of(view, focus).map(|identity| (focus, identity)))
        .is_none_or(|(focus, identity)| {
            let height = view.play_stacks[identity.suit.index()].len();
            usize::from(identity.rank.number()) == height + 1
                || delayed_connection_score(
                    &ConnectionScoreContext {
                        view,
                        profile,
                        fixed_cards: previously_fixed,
                        explicitly_clued: &replay.cards.explicitly_clued,
                        already_playing: &replay.cards.already_playing,
                        pending_connections: &replay.pending_connections,
                        convention_facts: &replay.cards.facts,
                        chop_moved: &replay.cards.chop_moved,
                        convention_cards,
                    },
                    target,
                    focus,
                    identity,
                    previously_fixed.contains(&focus)
                        || replay.cards.invalidated_focuses.contains(&focus),
                )
                .is_some()
                    && !prospective_clue_has_unsafe_connection(
                        view, profile, target, focus, clue, touched, false,
                    )
        })
}

/// What one classified clue needs to become a proposal.
#[derive(Clone, Copy)]
struct AdvancedProposalInputs<'a> {
    view: &'a PlayerView,
    replay: &'a HGroupState,
    gotten: &'a CardSet,
    profile: HGroupProfile,
    reading: &'a ClueReading,
    target: PlayerId,
    clue: Clue,
    action: Action,
    touched: &'a [CardId],
    newly_touched: &'a [CardId],
    clue_focus: Option<CardId>,
    max_signal: Option<HGroupMoveKind>,
    giver_has_playable_now: bool,
    all_trash: bool,
    safe_generic_play: bool,
    playable: usize,
    five_pulled: Option<CardId>,
}

/// Applies the giver-side safety checks to one classified clue and builds its
/// proposal: value, purpose, urgency and the response it requires.
#[allow(clippy::too_many_lines)]
fn advanced_proposal(
    inputs: &AdvancedProposalInputs<'_>,
    kind: HGroupMoveKind,
    mut score: u16,
) -> Option<ClueProposal> {
    let AdvancedProposalInputs {
        view,
        replay,
        gotten,
        profile,
        reading,
        target,
        clue,
        action,
        touched,
        newly_touched,
        clue_focus,
        max_signal,
        giver_has_playable_now,
        all_trash,
        safe_generic_play,
        playable,
        five_pulled,
    } = *inputs;
    let layout = &replay.hands[target.index()];
    let ejection_actor = next_player(view.current_player, view.hands.len());
    let replaces_ordinary_play = named_interpretation_replaces_ordinary(kind);
    if matches!(
        kind,
        HGroupMoveKind::OutOfPositionEjection | HGroupMoveKind::StackedEjection
    ) && !reading
        .compiled()
        .is_some_and(|compiled| compiled.ejection_is_demonstrable(view, target, kind))
    {
        return None;
    }
    // A reactor may infer a blind play because they cannot see its face.
    // That is not evidence the giver can safely initiate the move. Named
    // replacement meanings must still respect visible, completed stacks.
    if replaces_ordinary_play
        && reading
            .compiled()
            .is_some_and(|compiled| compiled.forces_visible_trash(view))
    {
        return None;
    }
    let recognized_stacked_ejection = matches!(
        max_signal,
        Some(HGroupMoveKind::StackedEjection | HGroupMoveKind::StackedDischarge)
    );
    let stacked_ejection_card = recognized_stacked_ejection
        .then(|| reading.compiled()?.stacked_ejection_card(view))
        .flatten();
    let protects_critical_chop = clue_focus == chop(layout, gotten)
        && clue_focus
            .and_then(|focus| identity_of(view, focus))
            .is_some_and(|identity| {
                identity.rank == Rank::Five || is_critical_save_identity(view, identity)
            });
    let target_already_has_a_play = subjective_playable_cards(view, profile, target)
        .is_some_and(|cards| !cards.is_empty())
        || has_visible_due_play(view, replay, target);
    let ejection_actor_already_has_a_play = has_visible_due_play(view, replay, ejection_actor);
    let urgently_protects_critical_chop = protects_critical_chop && !target_already_has_a_play;
    let stacked_ejection_adds_an_action = stacked_ejection_card.is_none_or(|ejected| {
        replay
            .pending_connections
            .iter()
            .find_map(|connection| {
                let position = connection.cards.iter().position(|card| *card == ejected)?;
                if position == 0 {
                    return Some(false);
                }
                Some(
                    connection
                        .cards
                        .first()
                        .and_then(|card| identity_of(view, *card))
                        == Some(connection.expected),
                )
            })
            .unwrap_or(true)
    });
    let ejection_adds_an_action = if recognized_stacked_ejection {
        // If the loaded connection's first candidate is the promised
        // identity, that candidate would resolve the connection and the
        // second card would never be played. Ejecting the second card
        // therefore adds a real play. If the first candidate is merely a
        // different playable card, ordinary connection continuation was
        // already going to reach the second card, so the Ejection only
        // reorders an existing line.
        stacked_ejection_adds_an_action
    } else {
        !ejection_actor_already_has_a_play
    };
    if replaces_ordinary_play
        && urgently_protects_critical_chop
        && ejection_adds_an_action
        && giver_has_playable_now
    {
        // Ejections and Discharges replace the clue's apparent Play
        // connection. When that move also protects a critical chop from
        // the recipient's next action, it has the urgency of a Save while
        // retaining its advanced meaning. A generic Ejection does not add
        // an action when its blind player was already scheduled to make
        // that same play; in that case Clarity prefers the ordinary
        // Save. A Stacked Ejection is the exception because it explicitly
        // changes which loaded card is due first. This special boost is
        // needed only when the clue must beat the giver's otherwise-due
        // play; without that conflict, Clarity prefers an available
        // ordinary Save over the more complicated Ejection line.
        score = score.max(450);
    }
    let score_is_low = view.play_stacks.iter().map(Vec::len).sum::<usize>() < 10;
    let unsafe_unsuppressed_play = (kind == HGroupMoveKind::ChopMove && !all_trash)
        || matches!(
            kind,
            HGroupMoveKind::FixClue
                | HGroupMoveKind::Elimination
                | HGroupMoveKind::OccupiedPlay
                | HGroupMoveKind::TempoClue
                | HGroupMoveKind::TempoClueChopMove
                | HGroupMoveKind::Extra
                | HGroupMoveKind::Stall
                | HGroupMoveKind::FillInClue
                | HGroupMoveKind::Burn
        )
        || (kind == HGroupMoveKind::FiveStall && !replay.early_game && !score_is_low);
    // A Locked giver's stall that every player reads as a stall, and nobody
    // as a play, promises nothing: its focus need not be a valid Play Clue
    // target. https://hanabi.github.io/level-9/#stalling-situations
    let giver_locked = replay.hands[view.observer.index()]
        .iter()
        .all(|card| gotten.contains(card));
    let read_only_as_stall = giver_locked
        && matches!(
            kind,
            HGroupMoveKind::Stall | HGroupMoveKind::FillInClue | HGroupMoveKind::Burn
        )
        && {
            let kinds = reading.team_kinds(view);
            kinds.contains(&HGroupMoveKind::Stall)
                && !kinds.iter().any(|kind| {
                    matches!(
                        kind,
                        HGroupMoveKind::PlayClue
                            | HGroupMoveKind::Prompt
                            | HGroupMoveKind::Finesse
                            | HGroupMoveKind::ReverseFinesse
                            | HGroupMoveKind::SelfFinesse
                            | HGroupMoveKind::LayeredFinesse
                            | HGroupMoveKind::Bluff
                    )
                })
        };
    if !safe_generic_play && unsafe_unsuppressed_play && !read_only_as_stall {
        // These moves do not replace a delayed Play interpretation. If
        // the focused card can be read as a Play clue, its ordinary
        // Prompt/Finesse chain must also be valid. Otherwise an advanced
        // stall or chop move can manufacture a false layered finesse.
        return None;
    }
    if !read_only_as_stall
        && (!replaces_ordinary_play || target == next_player(view.current_player, view.hands.len()))
        && clue_focus.is_some_and(|focus| {
            prospective_clue_has_unsafe_connection(
                view, profile, target, focus, clue, touched, false,
            )
        })
    {
        // Advanced classifications can create indirect effects (for
        // example, a same-clue chop move followed by a 2 Save on 5) that
        // are not represented by the focused card's generic safety test.
        // Validate the recipient's complete post-clue inference as well.
        // Named blind-play lines can repair a recipient's provisional
        // reading on an intervening turn. When the recipient acts next,
        // no such intervening resolution exists: Ejection recognition by
        // someone else cannot excuse the recipient's immediate misplay.
        return None;
    }
    let efficiency = if matches!(
        kind,
        HGroupMoveKind::ReplayDoubleIgnition
            | HGroupMoveKind::UnnecessaryIgnition
            | HGroupMoveKind::TrashDoubleIgnition
            | HGroupMoveKind::PokeDoubleIgnition
            | HGroupMoveKind::ChopMoveIgnition
            | HGroupMoveKind::BombDoubleIgnition
            | HGroupMoveKind::BombTripleIgnition
    ) {
        2 * u16::try_from(newly_touched.len()).unwrap_or(0)
    } else {
        0
    };
    let mut proposal = ClueProposal::new(
        action,
        Some(kind),
        ClueValue::new(
            score
                + efficiency
                + u16::from(kind != HGroupMoveKind::Burn && matches!(clue, Clue::Suit(_))),
        ),
        if matches!(kind, HGroupMoveKind::SaveClue | HGroupMoveKind::FakeSave) {
            CluePurpose::Save
        } else if kind == HGroupMoveKind::LieComponentFinesse {
            CluePurpose::Play
        } else {
            CluePurpose::Advanced
        },
        ClueSchedule::new(
            kind == HGroupMoveKind::FakeSave || urgently_protects_critical_chop,
            // A Fill-In Stall may touch a playable card, but it does not
            // acquire that play. Do not grant it scheduling credit.
            playable > 0
                && !matches!(
                    kind,
                    HGroupMoveKind::Stall | HGroupMoveKind::FillInClue | HGroupMoveKind::Burn
                ),
        ),
        if kind == HGroupMoveKind::LieComponentFinesse {
            clue_focus
                .and_then(|focus| identity_of(view, focus))
                .map_or(0, |identity| {
                    u8::try_from(
                        usize::from(identity.rank.number())
                            .saturating_sub(view.play_stacks[identity.suit.index()].len() + 1),
                    )
                    .expect("a standard connection has at most four steps")
                })
        } else {
            0
        },
    );
    if kind == HGroupMoveKind::Bluff {
        let actor = next_player(view.current_player, view.hands.len());
        proposal.required_response = view.hands[actor.index()]
            .iter()
            .rev()
            .find(|card| !gotten.contains(&card.id))
            .map(|card| (actor, card.id));
    }
    if kind == HGroupMoveKind::FivePull {
        // The pull is a behavioral promise, not merely a label on a
        // saved 5. Send its first response through the same owner-view
        // safety check as other blind plays. A connecting pull must
        // first demonstrate the forward Finesse.
        // https://hanabi.github.io/level-19/#the-5-pull-prompt--the-5-pull-finesse
        proposal.required_response = five_pulled.and_then(|pulled| {
            let identity = identity_of(view, pulled)?;
            if is_playable_now(view, identity) {
                Some((target, pulled))
            } else {
                let actor = next_player(view.current_player, view.hands.len());
                finesse_position(&view.hands[actor.index()], gotten, 0).map(|card| (actor, card.id))
            }
        });
    }
    Some(proposal)
}

/// Level 4: a Trash Chop Move "pseudo-saves" useful cards that cannot be
/// clued directly, or saves several critical cards in a row on chop. It is
/// not for a card the team can simply clue directly: a playable card (Play
/// Clue) or a 2, 5 or critical card (Save Clue). Per the user's p4v0s415
/// branch #32 ruling, chop moving two playable purple 2s is nonsensical: let
/// one be discarded and clue the other directly. A card whose identity is
/// already gotten elsewhere needs no save either (Good Touch).
/// <https://hanabi.github.io/level-4/#the-trash-chop-move-tcm>
fn trash_chop_move_saves_a_needed_card(
    view: &PlayerView,
    layout: &[CardId],
    touched: &[CardId],
    gotten: &CardSet,
    convention_cards: &[HGroupCardInference],
) -> bool {
    let Some(focus) = layout.iter().position(|card| touched.contains(card)) else {
        return true;
    };
    let moved = layout[..focus]
        .iter()
        .filter(|card| !gotten.contains(card))
        .map(|card| (*card, identity_of(view, *card)))
        .collect::<Vec<_>>();
    let needed = |card: CardId, identity: Card| {
        is_eventually_useful(view, identity)
            && !view.hands.iter().flatten().any(|other| {
                other.id != card
                    && gotten.contains(&other.id)
                    && (other.identity == Some(identity)
                        || convention_cards.iter().any(|note| {
                            note.card == other.id
                                && note.identities == IdentitySet::singleton(identity)
                        }))
            })
    };
    let critical =
        |identity: Card| identity.rank == Rank::Five || is_critical_save_identity(view, identity);
    let pseudo_save = moved.iter().any(|(card, identity)| {
        identity.is_none_or(|identity| {
            needed(*card, identity)
                && !is_playable_now(view, identity)
                && identity.rank != Rank::Two
                && !critical(identity)
        })
    });
    let critical_row = moved
        .iter()
        .filter(|(card, identity)| {
            identity.is_some_and(|identity| needed(*card, identity) && critical(identity))
        })
        .count()
        >= 2;
    pseudo_save || critical_row
}

pub(super) fn bluff_focus_is_one_away(
    view: &PlayerView,
    focus: Card,
    gotten: &CardSet,
    convention_cards: &[HGroupCardInference],
) -> bool {
    let height = view.play_stacks[focus.suit.index()].len();
    super::bluff::bluff_through_clued_cards(height, focus, |needed| {
        view.hands.iter().flatten().any(|card| {
            gotten.contains(&card.id)
                && (card.identity == Some(needed)
                    || (card.identity.is_none()
                        && convention_cards.iter().any(|note| {
                            note.card == card.id
                                && note.identities == IdentitySet::singleton(needed)
                        })))
        })
    })
}

pub(super) fn out_of_order_connections_accounted(
    view: &PlayerView,
    target: PlayerId,
    focus: CardId,
    identity: Card,
    touched: &[CardId],
    gotten: &CardSet,
    already_playing: &CardSet,
) -> bool {
    let height = view.play_stacks[identity.suit.index()].len();
    ((height + 1)..usize::from(identity.rank.number())).all(|rank| {
        let needed = Card::new(identity.suit, Rank::ALL[rank - 1]);
        touched
            .iter()
            .copied()
            .any(|card| card != focus && identity_of(view, card) == Some(needed))
            || view.hands.iter().flatten().any(|card| {
                card.id != focus
                    && (gotten.contains(&card.id) || already_playing.contains(&card.id))
                    && card.identity == Some(needed)
            })
            || view
                .hands
                .iter()
                .enumerate()
                .filter(|(player, _)| *player != view.observer.index() && *player != target.index())
                .any(|(_, hand)| {
                    hand.iter()
                        .rev()
                        .filter(|card| !gotten.contains(&card.id))
                        .take_while(|card| {
                            card.identity
                                .is_some_and(|candidate| is_playable_now(view, candidate))
                        })
                        .any(|card| card.identity == Some(needed))
                })
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn save_clue_score(
    view: &PlayerView,
    target_hand: &[hanabi_core::ObservedCard],
    focus: CardId,
    identity: Card,
    clue: Clue,
    immediate_deadline: bool,
    layouts: &[Vec<CardId>],
    gotten: &CardSet,
) -> Option<u16> {
    let rank_save_can_be_unplayable = match (clue, identity.rank) {
        (Clue::Rank(Rank::Two), Rank::Two) => true,
        (Clue::Rank(Rank::Five), Rank::Five) => target_hand
            .iter()
            .find(|card| card.id == focus)
            .is_some_and(|card| {
                hanabi_core::Suit::ALL.into_iter().any(|suit| {
                    let possible = Card::new(suit, Rank::Five);
                    card.clues.allows(possible)
                        && !card_is_trash(view, possible)
                        && !is_playable_now(view, possible)
                })
            }),
        _ => false,
    };
    if is_playable_now(view, identity) && !rank_save_can_be_unplayable {
        // Number-2 and number-5 chop clues retain Save possibilities even
        // when the giver sees a playable identity. The recipient does not
        // know that identity and must retain the unplayable Save alternatives.
        // https://hanabi.github.io/beginner/clue-interpretation/#clue-interpretation-algorithm
        // For other clues, Play interpretation takes precedence. If
        // that interpretation is unsafe (for example, because it creates a
        // false Prompt), the same clue cannot be rescued by calling it a Save.
        return None;
    }
    let chops = layouts
        .iter()
        .map(|hand| chop(hand, gotten))
        .collect::<Vec<_>>();
    let valid = match (clue, identity.rank) {
        (Clue::Rank(Rank::Five), Rank::Five) => true,
        (Clue::Rank(Rank::Two), Rank::Two) => {
            !card_is_trash(view, identity) && two_save_allowed(view, focus, identity, &chops)
        }
        (_, Rank::Five) => false,
        _ => is_critical_save_identity(view, identity),
    };
    if !valid || !target_hand.iter().any(|card| card.id == focus) {
        return None;
    }
    // Save Principle: the next-player bonus belongs to an actual deadline,
    // not merely a seat. An occupied player can safely wait for their Save.
    // Whether the Save may preempt an existing play obligation is represented
    // separately on `ClueProposal`.
    Some(if immediate_deadline { 450 } else { 400 })
}

/// The pre-clue promises a Play Clue's connection is scored against.
#[derive(Clone, Copy)]
pub(super) struct ConnectionScoreContext<'a> {
    pub(super) view: &'a PlayerView,
    pub(super) profile: HGroupProfile,
    pub(super) fixed_cards: &'a CardSet,
    /// The cards a Prompt may land on.
    pub(super) explicitly_clued: &'a CardSet,
    pub(super) already_playing: &'a CardSet,
    pub(super) pending_connections: &'a ConnectionManager,
    pub(super) convention_facts: &'a ConventionFacts,
    pub(super) chop_moved: &'a CardSet,
    pub(super) convention_cards: &'a [HGroupCardInference],
}

#[allow(clippy::too_many_arguments)]
pub(super) fn play_clue_score(
    cx: &ConnectionScoreContext<'_>,
    target: PlayerId,
    focus: CardId,
    focus_identity: Card,
    clue: Clue,
    newly_touched: &[CardId],
    clue_touched: &[CardId],
    invalidated_focuses: &CardSet,
) -> Option<u16> {
    let ConnectionScoreContext {
        view,
        profile,
        explicitly_clued,
        fixed_cards,
        already_playing,
        ..
    } = *cx;
    let trash_collateral = known_trash_collateral(view, focus, focus_identity, clue, newly_touched);
    // A fill-in on an existing play creates no new Play Clue. Let the
    // advanced classifier handle lawful Stall/Fill-In meanings instead.
    // https://hanabi.github.io/level-6/#the-tempo-clue
    if newly_touched.is_empty()
        && clue_touched
            .iter()
            .all(|card| already_playing.contains(card))
    {
        return None;
    }
    // Good Touch is validated over compiled effects at the common boundary.
    let height = view.play_stacks[focus_identity.suit.index()].len();
    let rank = usize::from(focus_identity.rank.number());
    if rank <= height {
        return None;
    }
    if target == next_player(view.current_player, view.hands.len()) && rank > height + 1 {
        let lower_touches = newly_touched
            .iter()
            .copied()
            .filter(|card| {
                super::sight_of(view, *card).is_seen_as(|connector| {
                    connector.suit == focus_identity.suit
                        && usize::from(connector.rank.number()) > height
                        && connector.rank.number() < focus_identity.rank.number()
                })
            })
            .collect::<Vec<_>>();
        if !lower_touches.is_empty() {
            let compiled = super::prospective::compiled_prospective_clue(
                view,
                profile,
                target,
                clue,
                clue_touched,
            );
            // A genuinely new connector still needs an Out-of-Order Fix.
            // Recipient-known trash is not a connector: use the same compiled
            // owner knowledge as common Good Touch validation, not its face.
            if !compiled
                .as_ref()
                .and_then(|c| c.projection(target))
                .is_some_and(|after| {
                    lower_touches
                        .iter()
                        .all(|card| after.knows_trash(*card, explicitly_clued))
                })
            {
                return None;
            }
        }
    }
    let base = if rank == height + 1 {
        330
    } else {
        delayed_connection_score(
            cx,
            target,
            focus,
            focus_identity,
            fixed_cards.contains(&focus) || invalidated_focuses.contains(&focus),
        )?
    };
    // Good Touch: a newly touched card that duplicates a card someone else
    // already has clued is a card the team must not play. It counts against
    // the clue instead of for it, so the clean clue on the same focus wins.
    // https://hanabi.github.io/level-1/#good-touch-principle
    let duplicated = newly_touched
        .iter()
        .filter(|card| {
            **card != focus
                && identity_of(view, **card).is_some_and(|identity| {
                    is_eventually_useful(view, identity)
                        && view.hands.iter().flatten().any(|other| {
                            other.id != **card
                                && explicitly_clued.contains(&other.id)
                                && !fixed_cards.contains(&other.id)
                                && identity_of(view, other.id) == Some(identity)
                        })
                })
        })
        .count();
    let duplicated = u16::try_from(duplicated).unwrap_or(0);
    let clean = u16::try_from(newly_touched.len())
        .unwrap_or(0)
        .saturating_sub(duplicated);
    Some(
        (base + 2 * clean).saturating_sub(2 * duplicated)
            + u16::from(matches!(clue, Clue::Suit(_)))
            + KNOWN_TRASH_COLLATERAL_BONUS
                .saturating_mul(u16::try_from(trash_collateral.len()).unwrap_or(u16::MAX)),
    )
}

pub(super) fn known_trash_collateral(
    view: &PlayerView,
    focus: CardId,
    focus_identity: Card,
    clue: Clue,
    newly_touched: &[CardId],
) -> Vec<CardId> {
    if clue != Clue::Suit(focus_identity.suit)
        || focus_identity.rank != Rank::Five
        || !is_playable_now(view, focus_identity)
    {
        return Vec::new();
    }
    newly_touched
        .iter()
        .copied()
        .filter(|card| *card != focus)
        .filter(|card| {
            super::sight_of(view, *card)
                .is_seen_as(|identity| !is_eventually_useful(view, identity))
        })
        .collect()
}

/// Selects the oldest eligible Elimination-noted card before considering its face.
/// All note sources materialize as Elimination claims; later draws are absent
/// from those claims. Skip Chop-Moved cards unless every candidate is moved.
/// Source: <https://hanabi.github.io/level-18/#the-elimination-finesse>
pub(super) fn elimination_finesse_card(
    actor: PlayerId,
    hand: &[CardId],
    focus: CardId,
    expected: Card,
    convention_facts: &ConventionFacts,
    chop_moved: &CardSet,
    allows: impl Fn(CardId) -> bool,
) -> Option<CardId> {
    let eligible = |card: CardId| {
        card != focus
            && allows(card)
            && convention_facts.identity_claims().iter().any(|claim| {
                claim.source == HGroupMoveKind::Elimination
                    && claim.target == Some(actor)
                    && claim.identity == expected
                    && claim.cards.contains(&card)
            })
    };
    hand.iter()
        .copied()
        .find(|card| eligible(*card) && !chop_moved.contains(card))
        .or_else(|| hand.iter().copied().find(|card| eligible(*card)))
}

/// Finds a visible or owner-relative Elimination connector for `expected`.
///
/// Elimination notes are disjunctive: the noted identity is somewhere among
/// the cards recorded by the original signal. A Finesse on the next card in
/// that suit promises the oldest still-possible noted card, skipping
/// Chop-Moved cards unless every remaining candidate is Chop-Moved.
#[allow(clippy::too_many_arguments)]
pub(super) fn elimination_finesse_connection(
    view: &PlayerView,
    hands: &[Vec<CardId>],
    clue_facts: Option<&[ClueFacts]>,
    historical: Option<HistoricalView<'_>>,
    convention_facts: &ConventionFacts,
    chop_moved: &CardSet,
    focus: CardId,
    expected: Card,
) -> Option<(PlayerId, CardId, Card)> {
    let direct_facts = |card: CardId| {
        clue_facts.map_or_else(
            || {
                view.hands
                    .iter()
                    .flatten()
                    .find(|candidate| candidate.id == card)
                    .map_or_else(ClueFacts::default, |candidate| candidate.clues)
            },
            |facts| facts[card.index()],
        )
    };
    let visible_identity = |card: CardId| {
        historical.map_or_else(|| identity_of(view, card), |history| history.identity(card))
    };

    convention_facts
        .identity_claims()
        .iter()
        .rev()
        .find_map(|claim| {
            if claim.source != HGroupMoveKind::Elimination || claim.identity != expected {
                return None;
            }
            let player = claim.target?;
            let hand = hands.get(player.index())?;
            let promised = elimination_finesse_card(
                player,
                hand,
                focus,
                expected,
                convention_facts,
                chop_moved,
                |card| direct_facts(card).allows(expected),
            )?;
            (player == view.observer || visible_identity(promised) == Some(expected))
                .then_some((player, promised, expected))
        })
}

/// Whether an already-queued connector plays before `target` acts, counting
/// seats after the current giver up to and including the target. The giver's
/// own queued cards play only after this clue, so they do not count.
fn identity_plays_before_target(
    view: &PlayerView,
    target: PlayerId,
    already_playing: &CardSet,
    pending: &ConnectionManager,
    identity: Card,
) -> bool {
    let player_count = view.hands.len();
    let giver = view.current_player;
    let distance =
        |player: PlayerId| (player.index() + player_count - giver.index()) % player_count;
    let target_distance = distance(target);
    let acts_before_target = |player: PlayerId| {
        let distance = distance(player);
        distance != 0 && distance <= target_distance
    };
    let owner = |card: CardId| {
        view.hands
            .iter()
            .position(|hand| hand.iter().any(|candidate| candidate.id == card))
            .map(PlayerId::from_index)
    };
    pending
        .iter()
        .any(|connection| connection.expected == identity && acts_before_target(connection.actor))
        || already_playing.iter().any(|card| {
            identity_of(view, *card) == Some(identity)
                && owner(*card).is_some_and(acts_before_target)
        })
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(super) fn delayed_connection_score(
    cx: &ConnectionScoreContext<'_>,
    target: PlayerId,
    focus: CardId,
    focus_identity: Card,
    focus_was_fixed: bool,
) -> Option<u16> {
    let ConnectionScoreContext {
        view,
        profile,
        fixed_cards,
        explicitly_clued,
        already_playing,
        pending_connections,
        convention_facts,
        chop_moved,
        convention_cards,
        ..
    } = *cx;
    let stack_height = view.play_stacks[focus_identity.suit.index()].len();
    if usize::from(focus_identity.rank.number()) <= stack_height + 1
        || stack_height >= Rank::ALL.len()
    {
        return None;
    }
    let pending_wholly_queued = ((stack_height + 1)..usize::from(focus_identity.rank.number()))
        .all(|needed_rank| {
            pending_connections
                .identity_is_queued(Card::new(focus_identity.suit, Rank::ALL[needed_rank - 1]))
        });
    let queued_score = || {
        // A queued predecessor that plays only after the recipient's next
        // turn still admits the delayed clue (Reverse Finesse timing), but
        // the recipient must wait a rotation: the clue then creates a single
        // later play and must not outrank an immediately playable Play Clue.
        // https://hanabi.github.io/beginner/delayed-play-clues
        let all_before_target = ((stack_height + 1)..usize::from(focus_identity.rank.number()))
            .all(|needed_rank| {
                identity_plays_before_target(
                    view,
                    target,
                    already_playing,
                    pending_connections,
                    Card::new(focus_identity.suit, Rank::ALL[needed_rank - 1]),
                )
            });
        if all_before_target { 390 } else { 330 }
    };
    if pending_wholly_queued {
        if explicitly_clued.contains(&focus) && !focus_was_fixed {
            // Every predecessor was already promised, so Good Touch would
            // make this already-gotten focus play without the fill-in. The
            // clue creates no action and fails Minimum Clue Value.
            // Source: https://hanabi.github.io/level-1/#minimum-clue-value-principle
            return None;
        }
        return Some(queued_score());
    }
    // Existing commitments remain part of the line even when the clue
    // touches several cards. Focus and collateral-touch validity are checked
    // separately; neither can erase an already-scheduled predecessor.
    // A delayed/Reverse Finesse may take more than one rotation. Existing
    // promises after the recipient's next turn still supply predecessors;
    // the recipient compiler, not candidate discovery, schedules the wait.
    // https://hanabi.github.io/level-2/#the-reverse-finesse
    let already_queued = |needed| {
        pending_connections.identity_is_queued(needed)
            || view
                .hands
                .iter()
                .flatten()
                .any(|card| already_playing.contains(&card.id) && card.identity == Some(needed))
            || view.hands[view.observer.index()].iter().any(|card| {
                explicitly_clued.contains(&card.id)
                    && convention_cards.iter().any(|note| {
                        note.card == card.id
                            && note.identity_status == super::HGroupIdentityStatus::Settled
                            && note.identities == IdentitySet::singleton(needed)
                    })
            })
    };
    let first_unqueued_rank =
        ((stack_height + 1)..usize::from(focus_identity.rank.number())).find(|needed_rank| {
            let needed = Card::new(focus_identity.suit, Rank::ALL[*needed_rank - 1]);
            !already_queued(needed)
        });
    let Some(first_unqueued_rank) = first_unqueued_rank else {
        if explicitly_clued.contains(&focus) && !focus_was_fixed {
            // `already_playing` can account for every predecessor without a
            // pending connection record. As above, identifying an
            // already-gotten successor does not create a Prompt or any other
            // new play commitment.
            return None;
        }
        // A newly touched successor still creates a future play commitment
        // when its predecessor was already scheduled. Only an already-gotten
        // focus is a no-value fill-in, and that case returned above. This is
        // the distinction between a legal rank-2 clue that gets a fresh Red 2
        // behind a known Red 1 and an illegal reclue of an existing Red 3.
        return Some(queued_score());
    };
    // Already-promised plays advance the delayed line. Search for the first
    // genuinely missing connector instead of trying to create a duplicate
    // Prompt/Finesse for an identity the team is already committed to play.
    let connector = Card::new(focus_identity.suit, Rank::ALL[first_unqueued_rank - 1]);
    if rule_enabled(profile, HGroupRuleId::Extras)
        && loaded_connection_plan(
            view,
            None,
            None,
            None,
            view.current_player,
            target,
            focus,
            focus_identity,
            explicitly_clued,
            already_playing,
            pending_connections,
            std::array::from_fn(|suit| {
                u8::try_from(view.play_stacks[suit].len())
                    .expect("a standard stack has at most five cards")
            }),
        )
        .is_some()
    {
        return Some(365);
    }
    let first = (view.current_player.index() + 1) % view.hands.len();
    let ordinary_search_len = if rule_enabled(profile, HGroupRuleId::BasicMoves) {
        (target.index() + view.hands.len() - first) % view.hands.len() + 1
    } else {
        1
    };
    let prompt_allows = |card: &ObservedCard, identity: Card| {
        !fixed_cards.contains(&card.id)
            && convention_facts
                .known_identity(card.id)
                .map_or_else(|| card.clues.allows(identity), |known| known == identity)
    };
    let finesse_connects = |player: usize, needed: Card| {
        let actor = PlayerId::from_index(player);
        let hand = &view.hands[player];
        let layout = hand.iter().map(|card| card.id).collect::<Vec<_>>();
        if rule_enabled(profile, HGroupRuleId::Elimination) {
            if let Some(card) = elimination_finesse_card(
                actor,
                &layout,
                focus,
                needed,
                convention_facts,
                chop_moved,
                |id| {
                    hand.iter()
                        .any(|card| card.id == id && card.clues.allows(needed))
                },
            ) {
                return !already_playing.contains(&card) && identity_of(view, card) == Some(needed);
            }
        }
        visible_finesse_connects(
            view,
            hand,
            needed,
            focus,
            explicitly_clued,
            already_playing,
            rule_enabled(profile, HGroupRuleId::SpecialFinesses),
        )
    };
    let direct_reverse_connection = rule_enabled(profile, HGroupRuleId::BasicMoves)
        && (ordinary_search_len..view.hands.len()).any(|distance| {
            let player = (first + distance) % view.hands.len();
            if player == target.index() {
                return false;
            }
            let prompt = view.hands[player].iter().rev().any(|card| {
                card.id != focus
                    && explicitly_clued.contains(&card.id)
                    && !already_playing.contains(&card.id)
                    && prompt_allows(card, connector)
                    && card.identity == Some(connector)
            });
            let finesse = finesse_connects(player, connector);
            prompt || finesse
        });
    let search_len = if explicitly_clued.contains(&focus) || direct_reverse_connection {
        // A fill-in clue on an already gotten delayed card cannot make its
        // recipient play immediately. Its connection may therefore wrap
        // beyond that recipient, as in a Green-4 reclue that finesses the
        // following player's Green 2 and Green 3. A newly clued card also
        // wraps when the recipient can see the exact connector either on a
        // later player's visible Finesse Position (including playable layers
        // before the connector) or as an already-clued Prompt. This prevents
        // hidden layers from manufacturing a reverse line while preserving
        // recipient-visible Reverse and Layered Finesses.
        view.hands.len()
    } else {
        ordinary_search_len
    };
    let player_order = (0..search_len)
        .map(|distance| (first + distance) % view.hands.len())
        .collect::<Vec<_>>();
    let has_prompt = player_order.iter().copied().any(|player| {
        let candidates = view.hands[player]
            .iter()
            .rev()
            .filter(|card| {
                card.id != focus
                    && explicitly_clued.contains(&card.id)
                    && !already_playing.contains(&card.id)
                    && prompt_allows(card, connector)
            })
            .collect::<Vec<_>>();
        candidates
            .iter()
            .position(|card| card.identity == Some(connector))
            .is_some_and(|correct| {
                candidates[..correct].iter().all(|card| {
                    card.identity
                        .is_some_and(|identity| is_playable_now(view, identity))
                })
            })
    });
    let has_finesse = !has_prompt
        && player_order
            .iter()
            .copied()
            .any(|player| player != target.index() && finesse_connects(player, connector));
    if !has_prompt && !has_finesse {
        return None;
    }

    for needed_rank in (first_unqueued_rank + 1)..usize::from(focus_identity.rank.number()) {
        let needed = Card::new(focus_identity.suit, Rank::ALL[needed_rank - 1]);
        if already_queued(needed) {
            // A later connector can already be convention-bound even when an
            // earlier connector is the first missing step. Do not demand a
            // second Prompt/Finesse for an identity the team will already
            // play before the delayed focus.
            continue;
        }
        // A player assumes a Prompt on their own clued card only when they do
        // not see the connector elsewhere. A visible Finesse Position
        // connector in another player's hand (other than the giver's, which
        // the giver cannot promise) answers the clue for them. User ruling,
        // p4v0s1 #18: Cathy's clued 4 is not Prompted as purple 4 while she
        // sees it in Donald's Finesse Position behind his purple 2. A visibly
        // clued copy elsewhere likewise answers it (Good Touch).
        // https://hanabi.github.io/beginner/finesse
        let seen_elsewhere = |owner: usize| {
            player_order.iter().copied().any(|player| {
                player != owner && player != target.index() && finesse_connects(player, needed)
            }) || view.hands.iter().enumerate().any(|(player, hand)| {
                // Good Touch: a visibly clued copy elsewhere excludes it.
                player != owner
                    && hand.iter().any(|card| {
                        explicitly_clued.contains(&card.id) && card.identity == Some(needed)
                    })
            })
        };
        let false_prompt = view.hands.iter().enumerate().any(|(owner, hand)| {
            !seen_elsewhere(owner)
                && hand
                    .iter()
                    .rev()
                    .filter(|card| {
                        card.id != focus
                            && explicitly_clued.contains(&card.id)
                            && !already_playing.contains(&card.id)
                            && prompt_allows(card, needed)
                    })
                    .take_while(|card| card.identity != Some(needed))
                    .any(|card| {
                        card.identity
                            .is_some_and(|actual| !is_playable_now(view, actual))
                    })
        });
        if false_prompt {
            // Only cards before the correct connector in the hand's Prompt
            // order can obstruct it. An older matching card is not played
            // instead of an earlier correct Prompt.
            // https://hanabi.github.io/level-2/#the-double-prompt--triple-prompt--quadruple-prompt
            return None;
        }
        let explicitly_available = view
            .hands
            .iter()
            .flatten()
            .any(|card| explicitly_clued.contains(&card.id) && card.identity == Some(needed));
        let layered_finesse_available = player_order
            .iter()
            .copied()
            .any(|player| player != target.index() && finesse_connects(player, needed));
        if !explicitly_available && !layered_finesse_available {
            return None;
        }
    }
    Some(if has_prompt { 380 } else { 370 })
}

/// Validates a delayed line through a player who is already occupied. Max
/// permits one repairable lie inside the finesse layer when the next player
/// can fill in that bad card before its owner acts.
#[allow(
    clippy::option_option,
    clippy::too_many_arguments,
    clippy::too_many_lines
)]
pub(super) fn loaded_connection_plan(
    view: &PlayerView,
    historical_hands: Option<&[Vec<CardId>]>,
    historical_facts: Option<&[ClueFacts]>,
    historical_view: Option<HistoricalView<'_>>,
    giver: PlayerId,
    target: PlayerId,
    focus: CardId,
    focus_identity: Card,
    gotten: &CardSet,
    already_playing: &CardSet,
    pending: &ConnectionManager,
    mut stack_heights: [u8; 5],
) -> Option<Option<RequiredFix>> {
    let visible_identity = |card| {
        historical_view.map_or_else(|| identity_of(view, card), |history| history.identity(card))
    };
    let current_hands;
    let hands = if let Some(hands) = historical_hands {
        hands
    } else {
        current_hands = view
            .hands
            .iter()
            .map(|hand| hand.iter().map(|card| card.id).collect::<Vec<_>>())
            .collect::<Vec<_>>();
        &current_hands
    };
    let target_loaded = pending
        .iter()
        .any(|connection| connection.actor == target && pending.is_active(connection))
        || (gotten.contains(&focus)
            && historical_facts.is_some_and(|facts| {
                IdentitySet::from_mask(facts[focus.index()].identity_mask())
                    == IdentitySet::singleton(focus_identity)
            }));
    if !target_loaded {
        return None;
    }

    let fixer = next_player(giver, hands.len());
    let mut scheduled = CardSet::default();
    let mut required_fix = None;
    let height = stack_heights[focus_identity.suit.index()];
    for rank in (height + 1)..focus_identity.rank.number() {
        let expected = Card::new(focus_identity.suit, Rank::ALL[usize::from(rank - 1)]);
        if pending.identity_is_queued(expected)
            || already_playing
                .iter()
                .any(|card| visible_identity(*card) == Some(expected))
        {
            stack_heights[expected.suit.index()] = expected.rank.number();
            continue;
        }

        let prompted = hands.iter().flatten().any(|card| {
            *card != focus
                && gotten.contains(card)
                && !already_playing.contains(card)
                && visible_identity(*card) == Some(expected)
        });
        if prompted {
            stack_heights[expected.suit.index()] = expected.rank.number();
            continue;
        }

        let mut found = false;
        let mut observer_fallback = None;
        for (actor_index, hand) in hands.iter().enumerate() {
            // The giver cannot see their own unclued cards, so they cannot
            // promise a blind play from them; their known cards connect as
            // Prompts above.
            if actor_index == target.index() || actor_index == giver.index() {
                continue;
            }
            let actor = PlayerId::from_index(actor_index);
            let candidates = hand
                .iter()
                .rev()
                .filter(|card| {
                    **card != focus
                        && !gotten.contains(*card)
                        && !already_playing.contains(*card)
                        && !scheduled.contains(*card)
                })
                .collect::<Vec<_>>();
            if actor == view.observer && giver != view.observer {
                observer_fallback = observer_fallback.or_else(|| candidates.first().copied());
                continue;
            }
            let Some(position) = candidates
                .iter()
                .position(|card| visible_identity(**card) == Some(expected))
            else {
                continue;
            };
            let mut simulated = stack_heights;
            let mut candidate_fix = required_fix;
            let mut valid = true;
            for card in &candidates[..position] {
                let Some(identity) = visible_identity(**card) else {
                    valid = false;
                    break;
                };
                if is_playable_at(simulated, identity) {
                    simulated[identity.suit.index()] = identity.rank.number();
                    continue;
                }
                let actor_distance = (actor.index() + hands.len() - giver.index()) % hands.len();
                let clues = historical_facts.map_or_else(
                    || {
                        view.hands
                            .iter()
                            .flatten()
                            .find(|candidate| candidate.id == **card)
                            .map_or_else(ClueFacts::default, |candidate| candidate.clues)
                    },
                    |facts| facts[card.index()],
                );
                let repair_clue_available = [Clue::Suit(identity.suit), Clue::Rank(identity.rank)]
                    .into_iter()
                    .any(|clue| !clues.has_positive_clue(clue));
                if candidate_fix.is_some()
                    || fixer == actor
                    || actor_distance <= 1
                    || !repair_clue_available
                {
                    valid = false;
                    break;
                }
                candidate_fix = Some(RequiredFix {
                    actor: fixer,
                    target: actor,
                    focus: **card,
                    identity,
                });
            }
            if valid {
                scheduled.extend(candidates[..=position].iter().map(|card| **card));
                required_fix = candidate_fix;
                stack_heights = simulated;
                stack_heights[expected.suit.index()] = expected.rank.number();
                found = true;
                break;
            }
        }
        if !found {
            if let Some(card) = observer_fallback {
                scheduled.insert(*card);
                stack_heights[expected.suit.index()] = expected.rank.number();
                found = true;
            }
        }
        if !found {
            return None;
        }
    }
    Some(required_fix)
}

/// Whether one visible hand supplies a valid Finesse or Layered Finesse up to
/// `expected`. Cards before the connector must themselves play successfully in
/// finesse order; otherwise the clue would create a known misplay.
#[allow(clippy::too_many_arguments)]
pub(super) fn visible_finesse_connects(
    view: &PlayerView,
    hand: &[ObservedCard],
    expected: Card,
    focus: CardId,
    gotten: &CardSet,
    already_playing: &CardSet,
    special_finesses: bool,
) -> bool {
    let stack_heights = std::array::from_fn(|suit| {
        u8::try_from(view.play_stacks[suit].len()).expect("a Hanabi stack has at most five cards")
    });
    visible_finesse_connects_at(
        hand,
        expected,
        Some(focus),
        gotten,
        already_playing,
        special_finesses,
        stack_heights,
    )
}

/// Historical-stack variant shared by convention precedence checks.
pub(super) fn visible_finesse_connects_at(
    hand: &[ObservedCard],
    expected: Card,
    focus: Option<CardId>,
    gotten: &CardSet,
    already_playing: &CardSet,
    special_finesses: bool,
    mut stack_heights: [u8; 5],
) -> bool {
    for (position, card) in hand
        .iter()
        .rev()
        .filter(|card| {
            Some(card.id) != focus
                && !gotten.contains(&card.id)
                && !already_playing.contains(&card.id)
        })
        .enumerate()
    {
        let Some(identity) = card.identity else {
            return false;
        };
        if identity == expected {
            return position == 0 || special_finesses;
        }
        if position > 0 && !special_finesses {
            return false;
        }
        if !is_playable_at(stack_heights, identity) {
            return false;
        }
        stack_heights[identity.suit.index()] = identity.rank.number();
    }
    false
}

pub(super) fn tempo_clue_candidates(
    view: &PlayerView,
    replay: &HGroupState,
    gotten: &CardSet,
    profile: HGroupProfile,
) -> Vec<ClueProposal> {
    let mut candidates = Vec::new();
    let promptable = replay.promptable();
    for action in view.legal_actions() {
        let Action::Clue { target, clue } = action else {
            continue;
        };
        let hand = &view.hands[target.index()];
        let touched = hand
            .iter()
            .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
            .map(|card| card.id)
            .collect::<Vec<_>>();
        if touched.iter().all(|card| {
            hand.iter()
                .find(|candidate| candidate.id == *card)
                .is_some_and(|card| card.clues.has_positive_clue(clue))
        }) {
            continue;
        }
        // Chop movement protects a card but does not make its first clue
        // Tempo. Match the primary classifier rather than reviving a rejected
        // normal Play Clue through this fallback.
        // https://hanabi.github.io/level-6/#chop-moves--tempo-clues
        if touched.iter().any(|card| !promptable.contains(card)) {
            continue;
        }
        let target_chop = chop(&replay.hands[target.index()], gotten);
        let Some(focus) = focus(&replay.hands[target.index()], &touched, target_chop, gotten)
        else {
            continue;
        };
        let Some(identity) = hand
            .iter()
            .find(|card| card.id == focus)
            .and_then(|card| card.identity)
        else {
            continue;
        };
        let recipient_already_knows_playable = subjective_playable_cards(view, profile, target)
            .is_none_or(|playing| playing.contains(&focus));
        if is_playable_now(view, identity) && !recipient_already_knows_playable {
            // https://hanabi.github.io/level-6/#the-tempo-clue
            // A Tempo Clue accelerates an already-clued card that was not
            // already known to be playable. Re-cluing a card already bound to
            // play is a Burn Clue and is not admitted by this fallback. The
            // giver's own recognition names its kind.
            let Some(reading) = super::prospective::prospective_tempo_reading(
                view, profile, target, clue, &touched,
            ) else {
                continue;
            };
            let (kind, purpose) = match reading.reading {
                super::facts::TempoReading::Valuable | super::facts::TempoReading::Stall => {
                    (HGroupMoveKind::TempoClue, CluePurpose::Tempo)
                }
                super::facts::TempoReading::ChopMove { .. } => {
                    (HGroupMoveKind::TempoClueChopMove, CluePurpose::Advanced)
                }
            };
            candidates.push(ClueProposal::new(
                action,
                Some(kind),
                ClueValue::new(100 + u16::from(matches!(clue, Clue::Suit(_)))),
                purpose,
                ClueSchedule::new(false, true),
                0,
            ));
        }
    }
    candidates
}

pub(super) fn has_out_of_order_prompt(view: &PlayerView, gotten: &CardSet) -> bool {
    for action in view.legal_actions() {
        let Action::Clue { target, clue } = action else {
            continue;
        };
        let hand = &view.hands[target.index()];
        let touched = hand
            .iter()
            .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
            .map(|card| card.id)
            .collect::<Vec<_>>();
        let Some(focus) = hand
            .iter()
            .rev()
            .find(|card| touched.contains(&card.id))
            .map(|card| card.id)
        else {
            continue;
        };
        let Some(focus_identity) = identity_of(view, focus) else {
            continue;
        };
        let height = view.play_stacks[focus_identity.suit.index()].len();
        if usize::from(focus_identity.rank.number()) != height + 2 {
            continue;
        }
        let expected = Card::new(focus_identity.suit, Rank::ALL[height]);
        let next = (view.current_player.index() + 1) % view.hands.len();
        let prompt_candidates = view.hands[next]
            .iter()
            .rev()
            .filter(|card| gotten.contains(&card.id) && card.clues.allows(expected))
            .collect::<Vec<_>>();
        if let Some(correct) = prompt_candidates
            .iter()
            .position(|card| card.identity == Some(expected))
        {
            if prompt_candidates[..correct].iter().any(|card| {
                card.identity
                    .is_some_and(|identity| !is_playable_now(view, identity))
            }) {
                return true;
            }
        }
    }
    false
}

#[allow(clippy::too_many_lines)]
pub(super) fn infer_clue_to_self(
    deductions: &LogicalDeductions,
    clue: &HGroupClueInterpretation,
    explicitly_clued: &CardSet,
    inferred: &mut HGroupInferences,
) {
    if inferred.signals.iter().any(|signal| {
        signal.turn == clue.turn
            && matches!(
                signal.kind,
                HGroupMoveKind::Ejection
                    | HGroupMoveKind::Discharge
                    | HGroupMoveKind::FiveColorEjection
                    | HGroupMoveKind::UnknownTrashDischarge
                    | HGroupMoveKind::UnknownDupeDischarge
            )
    }) {
        // These moves use the clue only as an instruction to another reacting
        // player. They do not also promise that the clue focus should play.
        return;
    }
    if let Some(bluff_card) = inferred.signals.iter().find_map(|signal| {
        (signal.kind == HGroupMoveKind::Bluff
            && signal.cards.len() >= 2
            && signal.cards.last() == Some(&clue.focus)
            && signal.turn >= clue.turn)
            .then(|| signal.cards.first().copied())
            .flatten()
    }) {
        if deductions.view().hands[deductions.view().observer.index()]
            .iter()
            .any(|card| card.id == bluff_card)
            && !inferred.playable_now.contains(&bluff_card)
        {
            inferred.playable_now.push(bluff_card);
        }
        // Once the immediately following blind play disconnects from the
        // clue, the target knows the focus is merely one-away-from-playable.
        // It must be held rather than played as the imagined connector.
        return;
    }
    let view = deductions.view();
    let demonstrated_ejection = matches!(clue.clue, Clue::Suit(_))
        && !clue.new_non_focus.is_empty()
        && deductions
            .possible_identities(clue.focus)
            .is_some_and(|identities| {
                identities
                    .iter()
                    .any(|identity| identity.rank == Rank::Five)
            })
        && view.history.iter().any(|entry| {
            entry.turn == clue.turn + 1
                && matches!(
                    entry.event,
                    ObservedEvent::Played {
                        player,
                        card,
                        successful: true,
                        ..
                    } if player == next_player(clue.giver, view.hands.len())
                        && !was_clued_before(view, entry.turn, card)
                )
        });
    if demonstrated_ejection {
        // The target cannot see that its own focus is a 5. The intervening
        // player's immediate blind play is the public proof that the clue was
        // a 5 Color Ejection, not a direct Play clue on the focus.
        return;
    }
    let allow_direct_play = match clue.kind {
        HGroupClueKind::Save(_) => return,
        HGroupClueKind::PlayOrSave if inferred.is_saved(clue.focus) => return,
        HGroupClueKind::Play | HGroupClueKind::PlayOrSave => true,
        HGroupClueKind::Unrecognized => false,
    };

    let Some(logical_possibilities) = deductions.possible_identities(clue.focus) else {
        return;
    };
    let convention_possibilities = inferred
        .cards
        .iter()
        .find(|card| card.card == clue.focus)
        .map_or(clue.focus_identities, |card| card.identities)
        .intersection(clue.focus_identities);
    let focus_possibilities = logical_possibilities.intersection(convention_possibilities);
    if focus_possibilities.is_empty() {
        return;
    }
    let direct = identities_at_distance_at(focus_possibilities, clue.stack_heights, 0);
    let delayed = delayed_focus_identities(
        focus_possibilities,
        clue.stack_heights,
        view,
        explicitly_clued,
        clue.focus,
    );
    let live_direct = direct
        .iter()
        .filter(|identity| is_playable_now(view, *identity))
        .collect::<IdentitySet>();
    let prompt_identities = IdentitySet::from_mask(delayed.iter().fold(0, |mask, identity| {
        let connector = Card::new(
            identity.suit,
            Rank::ALL[usize::from(clue.stack_heights[identity.suit.index()])],
        );
        if is_playable_now(view, connector) {
            mask | (1 << connector.index())
        } else {
            mask
        }
    }));
    // Once connecting plays made after this clue have brought any promised
    // focus identity into the playable position, the focus is due. This must
    // use the current stack rather than only identities that were immediately
    // playable when the clue was given: an existing multi-card line can move
    // a delayed focus several ranks while the clue waits.
    let demonstrated_focus = focus_possibilities
        .iter()
        .filter(|identity| is_playable_now(view, *identity))
        .collect::<IdentitySet>();
    let all_possibilities_completed = demonstrated_focus == focus_possibilities
        && demonstrated_focus.iter().all(|identity| {
            let Some(previous_rank) = identity.rank.index().checked_sub(1) else {
                return false;
            };
            let connector = Card::new(identity.suit, Rank::ALL[previous_rank]);
            view.history.iter().any(|entry| {
                entry.turn > clue.turn
                    && matches!(
                        entry.event,
                        ObservedEvent::Played {
                            identity: played,
                            successful: true,
                            ..
                        } if played == connector
                    )
            })
        });
    let completed_good_touch_chain = matches!(clue.clue, Clue::Suit(_))
        && focus_possibilities.iter().next().is_some_and(|first| {
            focus_possibilities
                .iter()
                .all(|identity| identity.suit == first.suit)
        })
        && clue.touched.iter().copied().any(|card| {
            card != clue.focus
                && explicitly_clued.contains(&card)
                && inferred
                    .cards
                    .iter()
                    .any(|note| note.card == card && note.identities == focus_possibilities)
        })
        && demonstrated_focus.iter().any(|identity| {
            identity.rank.index()
                == focus_possibilities
                    .iter()
                    .map(|candidate| candidate.rank.index())
                    .min()
                    .expect("focus possibilities are non-empty")
                && identity
                    .rank
                    .index()
                    .checked_sub(1)
                    .is_some_and(|previous| {
                        let connector = Card::new(identity.suit, Rank::ALL[previous]);
                        view.history.iter().any(|entry| {
                            entry.turn > clue.turn
                                && matches!(
                                    entry.event,
                                    ObservedEvent::Played {
                                        identity: played,
                                        successful: true,
                                        ..
                                    } if played == connector
                                )
                        })
                    })
        });
    // https://hanabi.github.io/level-1/#good-touch-principle
    // A same-suit clue can correlate two previously gotten cards as the next
    // two ranks. Once the predecessor of the lower identity plays, the focus
    // is that lower identity and the matching non-focus card is its successor.
    // This exception does not apply to a rank clue whose alternatives span
    // suits; one demonstrated connector cannot resolve those alternatives.
    let completed_connection = all_possibilities_completed || completed_good_touch_chain;
    if allow_direct_play
        && completed_connection
        && !demonstrated_focus.is_empty()
        && !inferred.playable_now.contains(&clue.focus)
    {
        inferred.playable_now.push(clue.focus);
        return;
    }

    let direct_identities_claimed = !live_direct.is_empty()
        && live_direct.iter().all(|identity| {
            view.hands.iter().flatten().any(|card| {
                card.id != clue.focus
                    && explicitly_clued.contains(&card.id)
                    && (card.identity == Some(identity)
                        || inferred
                            .cards
                            .iter()
                            .any(|note| note.card == card.id && note.identities.contains(identity)))
            })
        });
    // A Self-Prompt only exists when no unclaimed identity allowed for the
    // focus can be played immediately. Good Touch may eliminate the direct
    // identities when matching cards are already promised elsewhere.
    if allow_direct_play
        && !live_direct.is_empty()
        && focus_possibilities.without(live_direct).is_empty()
        && !direct_identities_claimed
        && !inferred.playable_now.contains(&clue.focus)
    {
        inferred.playable_now.push(clue.focus);
    } else if allow_direct_play && live_direct.is_empty() {
        if let Some(connection) = find_prompt(
            deductions,
            explicitly_clued,
            &inferred.cards,
            true,
            clue.focus,
            prompt_identities,
            clue.focus,
        ) {
            inferred.connection = Some(connection);
        }
    }
}
