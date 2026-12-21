//! Policy order of the admitted actions, including the Early Game 5 Stall
//! and first-turn fallbacks.

use hanabi_core::{Action, MAX_CLUE_TOKENS, ObservedEvent, PlayerId, PlayerView, Rank};

#[cfg(test)]
use super::build_h_group_analysis;
use super::{
    HGroupAnalysis,
    action_priority::raw_h_group_action_priority,
    connection_response::legal_connection_actions,
    discard::{
        convention_known_trash_discard, fresh_trash_chop_move_focus, gentlemans_discard_candidate,
        positional_discard_is_valid, scored_discard_candidate,
    },
    inference::infer_h_group_from_replay,
    ranked_clue_candidates,
};
use crate::{
    HGroupProfile, LogicalDeductions,
    h_group::{
        action_schedule::ActionSchedule,
        candidate::CluePurpose,
        candidate_pipeline::CompiledClueAction,
        hand::is_critical_save_identity,
        identity::{is_convention_trash, is_playable_now},
        model::{CardSet, HGroupInferences, HGroupPhase, HGroupState},
        move_kind::HGroupMoveKind,
        play_order::ordered_playable_cards,
        prospective::{projected_h_group_replay, prospective_clue_view},
        rules::{HGroupRuleId, rule_enabled},
        was_clued_before,
    },
};

/// Actions permitted by the implemented Level 1 principles, in policy order.
#[must_use]
#[allow(clippy::too_many_lines)]
#[cfg(test)]
pub(crate) fn ordered_h_group_actions(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
) -> Vec<Action> {
    let analysis = build_h_group_analysis(deductions, profile);
    ordered_h_group_actions_from_analysis(deductions, profile, &analysis)
}

#[allow(clippy::too_many_lines)]
pub(super) fn ordered_h_group_actions_from_analysis(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    analysis: &HGroupAnalysis,
) -> Vec<Action> {
    let view = deductions.view();
    let legal_actions = view.legal_actions();
    if legal_actions.is_empty() {
        return Vec::new();
    }
    let inferred = &analysis.inferences;
    let fresh_trash_chop_move_focus = fresh_trash_chop_move_focus(view, &analysis.replay);
    let mut clue_candidates = ranked_clue_candidates(deductions, profile, analysis).to_vec();
    // https://hanabi.github.io/level-2/#the-5-stall-cluing-off-chop-5s
    // https://hanabi.github.io/level-9/#early-game-5-stalls
    // A known-trash or special discard does not end the Early Game. Before
    // the first completely unknown chop discard, the team must collectively
    // perform one available 5 Stall. This is a semantic obligation, so its
    // low intrinsic clue value must not lose to the null discard action.
    let required_first_five_stall = required_first_five_stall_actions(
        view,
        inferred,
        &analysis.replay,
        profile,
        &clue_candidates,
    );
    let first_five_stall_is_due = required_first_five_stall.is_some();
    if let Some(required) = &required_first_five_stall {
        clue_candidates.retain(|candidate| required.contains(&candidate.action));
    }
    if inferred.must_clue.contains(&view.observer) {
        let actions = clue_candidates
            .iter()
            .map(|candidate| candidate.action)
            .collect::<Vec<_>>();
        if !actions.is_empty() {
            return actions;
        }
    }

    if let Some(actions) = inferred.connection.and_then(|connection| {
        legal_connection_actions(
            view,
            &analysis.replay,
            profile,
            inferred,
            connection,
            &clue_candidates,
            &legal_actions,
        )
    }) {
        return actions;
    }

    let permission_to_discard_target =
        permission_to_discard_target(view, &analysis.replay, profile);
    let early_game_has_extinguishing_clue = first_five_stall_is_due
        || analysis.replay.early_game
            && inferred.discard_now.is_empty()
            && inferred.playable_now.is_empty()
            && clue_candidates.iter().any(|candidate| {
                Some(candidate.target()) != permission_to_discard_target
                    && (candidate.purpose() == CluePurpose::Play || candidate.is_save())
            });

    let mut actions = inferred
        .discard_now
        .iter()
        .copied()
        .map(Action::Discard)
        .collect::<Vec<_>>();
    actions.extend(
        ordered_playable_cards(view, inferred, profile)
            .into_iter()
            .map(Action::Play),
    );
    if let Some((card, _)) = scored_discard_candidate(view, inferred, profile)
        && (!early_game_has_extinguishing_clue || fresh_trash_chop_move_focus == Some(card))
    {
        actions.push(Action::Discard(card));
    }
    actions.extend(clue_candidates.iter().map(|candidate| candidate.action));
    // https://hanabi.github.io/level-1/#the-early-game
    // A player may not end the Early Game while a genuine Play or Save Clue
    // remains. The recipient may still respond to a fresh Trash Chop Move by
    // discarding its known-trash focus; that action consumes the clue's
    // explicit safe-discard message rather than generically preferring any
    // surplus off-chop trash over forward progress.
    if early_game_has_extinguishing_clue {
        let gotten = inferred.gotten();
        let transfer =
            gentlemans_discard_candidate(view, inferred, profile, &gotten).map(|(card, _)| card);
        actions.retain(|action| match action {
            Action::Discard(card) => {
                transfer == Some(*card) || fresh_trash_chop_move_focus == Some(*card)
            }
            Action::Play(_) | Action::Clue { .. } => true,
        });
    }
    actions.dedup();
    actions.retain(|action| legal_actions.contains(action));
    if inferred.phase == HGroupPhase::EndGame {
        let ordinary_chop = inferred.chops[view.observer.index()];
        let ordinary_trash = convention_known_trash_discard(view, inferred);
        actions.retain(|action| match action {
            Action::Discard(card) => {
                // A normal known-trash discard is not a positional signal.
                ordinary_chop == Some(*card)
                    || ordinary_trash == Some(*card)
                    || positional_discard_is_valid(view, *card)
            }
            Action::Play(_) | Action::Clue { .. } => true,
        });
    }
    if !actions.is_empty() {
        // Use the same priority model exposed to planning and diagnostics.
        // A separate legacy sort used to demote even forced plays for an
        // apparent urgent Save while reporting those plays as priority 900.
        actions.sort_by_cached_key(|action| {
            core::cmp::Reverse(raw_h_group_action_priority(
                deductions, profile, analysis, *action,
            ))
        });
        return actions;
    }

    let gotten = inferred.gotten();
    let own_hand = &view.hands[view.observer.index()];
    if view.clue_tokens < MAX_CLUE_TOKENS
        && let Some(trash) =
            convention_known_trash_discard(view, inferred).filter(|card| gotten.contains(card))
    {
        return vec![Action::Discard(trash)];
    }
    if view.clue_tokens < MAX_CLUE_TOKENS
        && let Some(chop) = inferred.chops[view.observer.index()]
        && !inferred.is_saved(chop)
    {
        return vec![Action::Discard(chop)];
    }
    if view.clue_tokens < MAX_CLUE_TOKENS
        && view.deck_size <= view.hands.len()
        && let Some(forced) = own_hand.iter().find(|card| {
            !gotten.contains(&card.id)
                && !inferred.is_saved(card.id)
                && positional_discard_is_valid(view, card.id)
        })
    {
        return vec![Action::Discard(forced.id)];
    }
    // https://hanabi.github.io/extras/miscellaneous/#no-valid-first-turn-clues
    // At Max, a first player with no convention-valid clue chooses the least
    // damaging lie instead of falling through to the convention-agnostic
    // blind-play fallback.
    if profile == HGroupProfile::Max
        && view.turn == 0
        && let Some(clue) = legal_actions
            .iter()
            .copied()
            .filter(|action| matches!(action, Action::Clue { .. }))
            .min_by_key(|action| no_valid_first_turn_damage(view, profile, *action))
    {
        return vec![clue];
    }
    // Convention-inconsistent arbitrary inputs still need a total policy.
    // Retain the convention-agnostic emergency behavior selected for this
    // engine: oldest discard, or newest blind play when discarding is illegal.
    if view.clue_tokens < MAX_CLUE_TOKENS
        && let Some(oldest) = own_hand.first()
    {
        return vec![Action::Discard(oldest.id)];
    }
    own_hand
        .last()
        .map_or_else(Vec::new, |newest| vec![Action::Play(newest.id)])
}

pub(super) fn candidate_is_five_stall(candidate: &CompiledClueAction) -> bool {
    candidate.move_kind() == Some(HGroupMoveKind::FiveStall)
}

pub(in crate::h_group) fn guided_blind_play(kind: HGroupMoveKind) -> bool {
    kind.is_basic_finesse() || matches!(kind, HGroupMoveKind::Bluff | HGroupMoveKind::SelfBluff)
}

/// The current player may end the Early Game without extinguishing a clue to
/// the player who acted immediately before them. The exception is a previous
/// player who was blind-playing into a Finesse or Bluff under Guide Principle:
/// that action did not communicate that the current player's hand was safe.
///
/// Sources:
/// - <https://hanabi.github.io/level-9/#permission-to-discard-ptd>
/// - <https://hanabi.github.io/level-11/#guide-principle>
pub(super) fn permission_to_discard_target(
    view: &PlayerView,
    replay: &HGroupState,
    profile: HGroupProfile,
) -> Option<PlayerId> {
    if !replay.early_game || !rule_enabled(profile, HGroupRuleId::Stalling) {
        return None;
    }
    let previous = view.observer.previous_player(view.hands.len());
    let previous_action = hanabi_core::last_action(&view.history)?;
    match &previous_action.event {
        ObservedEvent::Discarded { player, .. } if *player == previous => Some(previous),
        ObservedEvent::Played { player, card, .. } if *player == previous => {
            let guide_exception = rule_enabled(profile, HGroupRuleId::Bluffs)
                && !was_clued_before(view, previous_action.turn, *card)
                && replay.signals.iter().any(|signal| {
                    signal.turn < previous_action.turn
                        && signal.cards.contains(card)
                        && guided_blind_play(signal.kind)
                });
            (!guide_exception).then_some(previous)
        }
        // A clue to the current player is an explicit instruction, not the
        // previous player's silent indication that no useful clue existed.
        _ => None,
    }
}

pub(super) fn required_first_five_stall_actions(
    view: &PlayerView,
    inferred: &HGroupInferences,
    replay: &HGroupState,
    profile: HGroupProfile,
    clues: &[CompiledClueAction],
) -> Option<Vec<Action>> {
    let gotten = inferred.clued_or_promised();
    let permission_to_discard_target = permission_to_discard_target(view, replay, profile);
    let actor_has_known_safe_discard = !inferred.discard_now.is_empty()
        || replay.hands[view.observer.index()].iter().any(|card| {
            inferred.card(*card).is_some_and(|note| {
                note.identities.all_nonempty(|identity| {
                    is_convention_trash(view, identity, &gotten, &inferred.cards)
                })
            })
        });
    let has_normal_play_or_save = clues
        .iter()
        .any(|candidate| candidate.purpose() == CluePurpose::Play || candidate.is_save());
    let due = replay.early_game
        && rule_enabled(profile, HGroupRuleId::BasicMoves)
        && !replay
            .signals
            .iter()
            .any(|signal| signal.kind == HGroupMoveKind::FiveStall)
        && inferred.playable_now.is_empty()
        && !actor_has_known_safe_discard
        && !has_normal_play_or_save;
    if !due {
        return None;
    }
    let closest = clues
        .iter()
        .filter(|candidate| {
            candidate_is_five_stall(candidate)
                && Some(candidate.target()) != permission_to_discard_target
        })
        .map(|candidate| five_stall_distance_from_chop(view, candidate, &gotten))
        .min()?;
    // https://hanabi.github.io/level-9/#5-stalls-closest-to-chop
    // A genuine Trash Chop Move remains an equivalent urgent alternative;
    // every other clue is excluded by policy rather than by numeric value.
    Some(
        clues
            .iter()
            .filter(|candidate| {
                candidate.move_kind() == Some(HGroupMoveKind::TrashChopMove)
                    || candidate_is_five_stall(candidate)
                        && Some(candidate.target()) != permission_to_discard_target
                        && five_stall_distance_from_chop(view, candidate, &gotten) == closest
            })
            .map(|candidate| candidate.action)
            .collect(),
    )
}

pub(super) fn five_stall_distance_from_chop(
    view: &PlayerView,
    candidate: &CompiledClueAction,
    gotten: &CardSet,
) -> usize {
    let Action::Clue { target, clue } = candidate.action else {
        return usize::MAX;
    };
    view.hands[target.index()]
        .iter()
        .enumerate()
        .filter(|(_, card)| {
            card.identity
                .is_some_and(|identity| clue.matches(identity) && identity.rank == Rank::Five)
        })
        .map(|(position, _)| {
            view.hands[target.index()][position + 1..]
                .iter()
                .filter(|card| !gotten.contains(&card.id))
                .count()
        })
        .min()
        .unwrap_or(usize::MAX)
}

pub(super) fn no_valid_first_turn_damage(
    view: &PlayerView,
    profile: HGroupProfile,
    action: Action,
) -> (usize, core::cmp::Reverse<usize>, core::cmp::Reverse<usize>) {
    let Action::Clue { target, clue } = action else {
        return (usize::MAX, core::cmp::Reverse(0), core::cmp::Reverse(0));
    };
    let touched = crate::h_group::hand::touched_cards(view, target, clue);
    let after = prospective_clue_view(view, target, clue, &touched);
    let inferred = projected_h_group_replay(&after, profile, target)
        .map(|(deductions, replay)| infer_h_group_from_replay(&deductions, replay, profile));
    let false_plays = inferred.as_ref().map_or(usize::MAX / 2, |inferred| {
        inferred
            .playable_now
            .iter()
            .filter(|card| {
                crate::h_group::sight_of(view, **card)
                    .is_seen_as(|identity| !is_playable_now(view, identity))
            })
            .count()
    });
    let protected = touched
        .iter()
        .filter(|card| {
            crate::h_group::sight_of(view, **card).is_seen_as(|identity| {
                identity.rank == Rank::Five || is_critical_save_identity(view, identity)
            })
        })
        .count();
    (
        false_plays,
        core::cmp::Reverse(protected),
        core::cmp::Reverse(touched.len()),
    )
}

/// Make a known play or queue a productive Play Clue before a single-card Save on
/// someone already occupied by a promised play.
/// The Save remains legal and projected, but has no immediate deadline.
/// Human-reviewed p4v0s2 turns 3 and 5. The play need not be on chop, nor
/// must its recipient be idle: queuing a continuation is productive too.
/// <https://hanabi.github.io/beginner/other-general-strategy/#give-play-clues-over-save-clues>
pub(super) fn deferred_early_saves(
    view: &PlayerView,
    analysis: &HGroupAnalysis,
    clues: &[CompiledClueAction],
) -> Vec<Action> {
    let schedule = ActionSchedule::from_replay(view, &analysis.replay);
    let productive_play = !analysis.inferences.playable_now.is_empty()
        || clues
            .iter()
            .any(|candidate| candidate.purpose() == CluePurpose::Play);
    if !productive_play {
        return Vec::new();
    }
    clues
        .iter()
        .filter(|candidate| {
            candidate.is_save()
                && !candidate.is_urgent_save()
                && schedule.occupied_after_clue(view, candidate.target())
                && matches!(candidate.action, Action::Clue { target, clue }
                if crate::h_group::hand::touched_cards(view, target, clue).len() == 1)
        })
        .map(|candidate| candidate.action)
        .collect()
}
