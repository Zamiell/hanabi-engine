//! Responding to a pending connection: when it may be deferred, paused, or
//! passed back, and which clues preempt it.

use hanabi_core::{Action, CardId, PlayerView};

use super::{
    HGroupAnalysis,
    constraints::{known_play_occupies_next_player, satisfies_hard_protection},
};
use crate::{
    HGroupProfile, LogicalDeductions,
    h_group::{
        candidate::CluePurpose,
        candidate_pipeline::CompiledClueAction,
        identity::is_playable_now,
        model::{
            HGroupClueKind, HGroupConnection, HGroupConnectionKind, HGroupInferences, HGroupState,
        },
        play_order::ordered_playable_cards,
        rules::{HGroupRuleId, rule_enabled},
    },
};

/// Shared response policy: admission and execution must agree on whether an
/// otherwise due blind play is suspended by Ambiguous Finesse Pass Back.
pub(in crate::h_group) fn response_requires_pass_back(
    view: &PlayerView,
    profile: HGroupProfile,
    connection: HGroupConnection,
) -> bool {
    connection.kind == HGroupConnectionKind::Finesse
        && rule_enabled(profile, HGroupRuleId::SpecialFinesses)
        && crate::h_group::prospective::assumed_play_has_unsafe_inference(
            view,
            profile,
            connection.card,
            connection.identity,
        )
}

pub(super) fn pass_back_analysis(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    analysis: &HGroupAnalysis,
) -> Option<HGroupAnalysis> {
    let connection = analysis.inferences.connection?;
    if !response_requires_pass_back(deductions.view(), profile, connection) {
        return None;
    }
    // AFPB suspends an unsafe blind-play obligation, not the underlying
    // identity promise. Choose an unrelated legal action instead; merely
    // lowering the play's score cannot override ConnectionResponse.
    // https://hanabi.github.io/extras/special-finesses/#the-ambiguous-finesse-pass-back-afpb
    let mut adjusted = analysis.clone();
    adjusted.inferences.connection = None;
    adjusted
        .inferences
        .playable_now
        .retain(|card| *card != connection.card);
    Some(adjusted)
}

/// Semantic interruptions of a pending connection. Admissibility must never
/// be inferred from the magnitude of a heuristic score.
pub(super) fn connection_response_allowed(
    view: &PlayerView,
    inferred: &HGroupInferences,
    clues: &[CompiledClueAction],
    action: Action,
) -> bool {
    if let Action::Play(card) = action
        && inferred.is_forced_play(card)
    {
        return true;
    }
    inferred.connection.is_some_and(|connection| {
        paused_priority_play(view, inferred, connection)
            .is_some_and(|card| action == Action::Play(card))
            || clues.iter().any(|candidate| {
                candidate.action == action
                    && clue_can_defer_connection(inferred, connection, candidate)
            })
    })
}

pub(super) fn paused_priority_play(
    view: &PlayerView,
    inferred: &HGroupInferences,
    connection: HGroupConnection,
) -> Option<CardId> {
    if !connection_layer_demonstrated(inferred, connection) {
        return None;
    }

    // Once an unrelated card has publicly demonstrated a Layered Finesse,
    // H-Group permits the player to pause the remaining layer for a newer,
    // explicit Play/Load clue. The newest such promise controls the pause.
    inferred.clues.iter().rev().find_map(|clue| {
        (clue.target == view.observer
            && clue.focus != connection.card
            && matches!(clue.kind, HGroupClueKind::Play | HGroupClueKind::PlayOrSave)
            && inferred.playable_now.contains(&clue.focus))
        .then_some(clue.focus)
    })
}

/// Selects the play an observer is conventionally due to make before any
/// hidden identity is revealed.
///
/// Priority can temporarily park an older, demonstrated connection when a
/// newer explicit Play Clue gives the player a different playable focus. Any
/// prospective evaluator that advances an observer's line must use this same
/// ordering instead of assuming that `connection` is always the next action.
pub(in crate::h_group) fn preferred_due_play_card(
    view: &PlayerView,
    inferred: &HGroupInferences,
    profile: HGroupProfile,
) -> Option<CardId> {
    inferred
        .playable_now
        .iter()
        .copied()
        .find(|playable| inferred.is_forced_play(*playable))
        .or_else(|| {
            inferred.connection.and_then(|connection| {
                paused_priority_play(view, inferred, connection).or(Some(connection.card))
            })
        })
        .or_else(|| {
            ordered_playable_cards(view, inferred, profile)
                .first()
                .copied()
        })
}

pub(super) fn connection_layer_demonstrated(
    inferred: &HGroupInferences,
    connection: HGroupConnection,
) -> bool {
    inferred.demonstrated_connections.contains(&connection.card)
}

pub(super) fn clue_can_defer_connection(
    inferred: &HGroupInferences,
    connection: HGroupConnection,
    candidate: &CompiledClueAction,
) -> bool {
    connection_layer_demonstrated(inferred, connection) && candidate.can_defer_demonstrated_layer()
}

pub(super) fn legal_connection_actions(
    view: &PlayerView,
    replay: &HGroupState,
    profile: HGroupProfile,
    inferred: &HGroupInferences,
    connection: HGroupConnection,
    clue_candidates: &[CompiledClueAction],
    legal_actions: &[Action],
) -> Option<Vec<Action>> {
    let required_fixes = clue_candidates
        .iter()
        .filter(|candidate| candidate.purpose() == CluePurpose::Fix)
        .map(|candidate| candidate.action)
        .collect::<Vec<_>>();
    if !required_fixes.is_empty() {
        return Some(required_fixes);
    }
    let forced_plays = view.hands[view.observer.index()]
        .iter()
        .filter(|card| replay.cards.forced_playable.contains(&card.id))
        .map(|card| Action::Play(card.id))
        .filter(|action| legal_actions.contains(action))
        .collect::<Vec<_>>();
    if !forced_plays.is_empty() {
        let mut actions = clue_candidates
            .iter()
            .filter(|candidate| hard_clue_obligation(view, replay, inferred, profile, candidate))
            .map(|candidate| candidate.action)
            .chain(forced_plays)
            .collect::<Vec<_>>();
        actions.dedup();
        return Some(actions);
    }
    let layer_demonstrated = connection_layer_demonstrated(inferred, connection);
    let paused_priority = paused_priority_play(view, inferred, connection);
    let urgent = clue_candidates
        .iter()
        .find(|candidate| hard_clue_obligation(view, replay, inferred, profile, candidate));
    let mut actions = clue_candidates
        .iter()
        .filter(|candidate| {
            clue_preempts_play_obligation(view, replay, inferred, profile, candidate)
                || urgent.is_some_and(|urgent| {
                    satisfies_hard_protection(view, replay, profile, inferred, urgent, candidate)
                })
                || (layer_demonstrated && candidate.can_defer_demonstrated_layer())
        })
        .map(|candidate| candidate.action)
        .chain(paused_priority.map(Action::Play))
        .chain(core::iter::once(Action::Play(connection.card)))
        .collect::<Vec<_>>();
    actions.dedup();
    actions.retain(|action| legal_actions.contains(action));
    (!actions.is_empty()).then_some(actions)
}

pub(super) fn clue_preempts_play_obligation(
    view: &PlayerView,
    replay: &HGroupState,
    inferred: &HGroupInferences,
    profile: HGroupProfile,
    candidate: &CompiledClueAction,
) -> bool {
    hard_clue_obligation(view, replay, inferred, profile, candidate)
        || (candidate.target() == view.current_player.next_player(view.hands.len())
            && candidate.is_urgent_for_next_player()
            && (!candidate.is_urgent_save()
                || !replay.has_visible_due_play(view, candidate.target())))
}

/// Hard clue obligations are distinct from clues that are merely permitted
/// to preempt a play. A strong immediate Play Clue to the next player may be
/// considered alongside an occupied player's action, but only a Fix or an
/// at-risk critical Save excludes that action from planning altogether.
pub(super) fn hard_clue_obligation(
    view: &PlayerView,
    replay: &HGroupState,
    inferred: &HGroupInferences,
    profile: HGroupProfile,
    candidate: &CompiledClueAction,
) -> bool {
    if candidate.purpose() == CluePurpose::Fix {
        return true;
    }
    let player_count = view.hands.len();
    if replay.has_visible_due_play(view, candidate.target()) {
        // An urgent Save preempts only a discard that can actually happen on
        // the target's next turn. A player already bound to play cannot
        // discard their chop, leaving another full turn cycle to save it.
        // Source: https://hanabi.github.io/level-1/#save-principle
        return false;
    }
    let target_distance = view
        .current_player
        .seat_distance(candidate.target(), player_count);
    let every_intervening_player_is_occupied = (1..target_distance).all(|distance| {
        let player = view.current_player.seat_after(distance, player_count);
        replay.pending_connections.active().any(|connection| {
            connection.actor == player && is_playable_now(view, connection.expected)
        })
    });
    // The actor's own due play can be what gives the next player their play.
    // p4v0s2 #2, forecast of 2 to Donald: once Cathy blind-plays red 1, Donald
    // plays red 2 and does not discard blue 5, so the Save is only an option.
    candidate.is_urgent_save()
        && every_intervening_player_is_occupied
        && !(target_distance == 1
            && known_play_occupies_next_player(view, inferred, profile, candidate.target()))
}
