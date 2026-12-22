//! Hard convention requirements, urgent protection, and the predictable
//! action that planning must respect.

use hanabi_core::{Action, PlayerId, PlayerView, Rank};

use super::{
    CompiledHGroupAction, HGroupActionKind,
    action_priority::completed_connection_focus_is_due,
    connection_response::{
        connection_response_allowed, hard_clue_obligation, legal_connection_actions,
    },
    discard::{convention_known_trash_discard, gentlemans_discard_candidate},
    inference::logically_playable,
    ordering::required_first_five_stall_actions,
};
use crate::{
    HGroupProfile, IdentitySet, LogicalDeductions,
    h_group::{
        candidate::CluePurpose,
        candidate_pipeline::CompiledClueAction,
        constraints::{ConventionRequirementKind, ConventionRequirements},
        identity::{is_critical_save_identity, is_eventually_useful, is_playable_now},
        model::{HGroupClueKind, HGroupInferences, HGroupState},
        move_kind::HGroupMoveKind,
        perspective::ProspectiveTransition,
        prospective::{
            projected_h_group_replay, prospective_clue_primary_kind,
            prospective_play_has_unsafe_inference, prospective_team_clue_signal_kinds,
        },
        rules::{HGroupRuleId, rule_enabled},
    },
};

pub(super) fn derive_preferred_action(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    clues: &[CompiledClueAction],
    analyzed: &[CompiledHGroupAction],
    constraints: &ConventionRequirements,
) -> (Option<Action>, Option<ConventionRequirementKind>) {
    let mut candidates = analyzed
        .iter()
        .filter(|candidate| constraints.allows(candidate.action))
        .collect::<Vec<_>>();
    candidates.sort_by_key(|candidate| core::cmp::Reverse(candidate.preference));
    let preferred = candidates
        .into_iter()
        .find(|analysis| {
            analysis.kind == HGroupActionKind::Connection
                || h_group_planning_action_safe(deductions, profile, analysis.action)
        })
        .map(|analysis| analysis.action)
        .or_else(|| clues.first().map(|candidate| candidate.action));
    (preferred, constraints.kind())
}

pub(super) fn derive_convention_constraints(
    view: &PlayerView,
    inferred: &HGroupInferences,
    replay: &HGroupState,
    profile: HGroupProfile,
    clues: &[CompiledClueAction],
    analyzed: &[CompiledHGroupAction],
) -> ConventionRequirements {
    if emergency_discard_is_required(view, inferred, replay, profile) {
        return ConventionRequirements::require(
            ConventionRequirementKind::UrgentProtection,
            analyzed.iter().filter_map(|candidate| {
                matches!(candidate.action, Action::Discard(_)).then_some(candidate.action)
            }),
        );
    }
    let has_forced_play = inferred.has_forced_play();
    if let Some(urgent) = (!has_forced_play)
        .then(|| {
            clues
                .iter()
                .find(|candidate| hard_clue_obligation(view, replay, inferred, profile, candidate))
        })
        .flatten()
    {
        return ConventionRequirements::require(
            ConventionRequirementKind::UrgentProtection,
            clues
                .iter()
                .filter(|candidate| {
                    satisfies_hard_protection(view, replay, profile, inferred, urgent, candidate)
                })
                .map(|candidate| candidate.action),
        );
    }
    // A queued connection can coexist with an obligation to clue (for
    // example while its connector is not yet playable). Match the ordering
    // used by ordered_h_group_actions_from_analysis: do not remove every
    // required clue merely because there is also a pending connection.
    if inferred.must_clue.contains(&view.observer) && !clues.is_empty() {
        return ConventionRequirements::require(
            ConventionRequirementKind::MustClue,
            clues.iter().map(|candidate| candidate.action),
        );
    }
    if inferred.connection.is_some() {
        return ConventionRequirements::require(
            ConventionRequirementKind::ConnectionResponse,
            analyzed
                .iter()
                .filter(|candidate| {
                    candidate.kind == HGroupActionKind::Connection
                        || connection_response_allowed(view, inferred, clues, candidate.action)
                })
                .map(|candidate| candidate.action),
        );
    }
    if let Some(required) =
        required_first_five_stall_actions(view, inferred, replay, profile, clues)
    {
        return ConventionRequirements::require(
            ConventionRequirementKind::EarlyFiveStall,
            required,
        );
    }
    if !inferred.discard_now.is_empty() {
        return ConventionRequirements::require(
            ConventionRequirementKind::RequiredDiscard,
            inferred.discard_now.iter().copied().map(Action::Discard),
        );
    }
    if inferred.must_clue.contains(&view.observer) {
        return ConventionRequirements::require(
            ConventionRequirementKind::MustClue,
            clues.iter().map(|candidate| candidate.action),
        );
    }
    ConventionRequirements::default()
}

/// Every clue that meets the hard protection obligation `urgent`, including
/// advanced moves such as a 5 Color Ejection and a delayed Play Clue on the
/// endangered chop. The first matching Save is not the only valid means.
/// The requirement and the list of clues allowed before a due play must use
/// this one test, or a valid protection is admitted by one and dropped by
/// the other.
pub(super) fn satisfies_hard_protection(
    view: &PlayerView,
    replay: &HGroupState,
    profile: HGroupProfile,
    inferred: &HGroupInferences,
    urgent: &CompiledClueAction,
    candidate: &CompiledClueAction,
) -> bool {
    candidate.action == urgent.action
        || (candidate.target() == urgent.target()
            && (candidate.immediate_play()
                || hard_clue_obligation(view, replay, inferred, profile, candidate)
                || clue_protects_chop(view, profile, inferred, candidate)))
}

/// A convention-admitted delayed Play Clue also protects its touched chop.
/// Urgent protection requires saving the card from discard, not making it
/// playable immediately. Untouched chops still need a separate protection.
pub(super) fn clue_protects_chop(
    view: &PlayerView,
    profile: HGroupProfile,
    inferred: &HGroupInferences,
    candidate: &crate::h_group::candidate::ClueProposal,
) -> bool {
    let target = candidate.target();
    inferred.chops[target.index()].is_some_and(|chop| {
        crate::h_group::clue_outcome::scheduled_clue_outcome(view, profile, candidate).is_some_and(
            |outcome| {
                outcome.protection.iter().any(|effect| {
                    effect.owner == target && effect.card == chop && effect.deadline > view.turn
                })
            },
        )
    })
}

/// At zero clues an ordinary known play cannot be chosen over the only
/// available protection for the next player's endangered chop. Recognition
/// already understands Scream/Shout Discards; planning must also choose them.
/// <https://hanabi.github.io/level-7/#the-scream-discard-chop-move-sdcm>
pub(in crate::h_group) fn emergency_discard_is_required(
    view: &PlayerView,
    inferred: &HGroupInferences,
    replay: &HGroupState,
    profile: HGroupProfile,
) -> bool {
    if view.clue_tokens != 0
        || !rule_enabled(profile, HGroupRuleId::EmergencyDiscards)
        || !inferred
            .playable_now
            .iter()
            .any(|card| replay.cards.explicitly_clued.contains(card))
    {
        return false;
    }
    // Completing a known playable 5 generates the token without sacrificing
    // a card. A Scream Discard is a last resort, not a mandatory substitute
    // for that play. Leave both actions to ordinary planning instead of
    // restricting the candidate set to discards. Use the actor's knowledge,
    // never the hidden actual identity or an assumed successful blind play.
    // https://hanabi.github.io/level-7/#the-scream-discard-chop-move-sdcm
    if inferred.cards.iter().any(|card| {
        inferred.playable_now.contains(&card.card)
            && card.identities.all_nonempty(|identity| {
                identity.rank == Rank::Five && is_playable_now(view, identity)
            })
    }) {
        return false;
    }
    let target = view.current_player.next_player(view.hands.len());
    if emergency_chop_needs_protection(view, inferred, replay, profile, target)
        && !known_play_occupies_next_player(view, inferred, profile, target)
    {
        return true;
    }
    // Generation Discard: provide the token BEFORE the next player's turn,
    // so they can protect the player after them rather than merely discard
    // to generate a token too late. This also protects a needed 2 whose
    // predecessor would have been played by the action we are deferring.
    // https://hanabi.github.io/level-7/#the-generation-discard
    // User-reviewed p4v0s1 turn-20 projections: Alice generates for Bob to
    // clue Cathy instead of playing r1 and leaving Cathy to discard a 2.
    !replay.has_visible_due_play(view, target)
        && projected_h_group_replay(view, profile, target).is_some_and(|(d, r)| {
            crate::h_group::decision::infer_h_group_from_replay(&d, r, profile)
                .playable_now
                .is_empty()
        })
        && emergency_chop_needs_protection(
            view,
            inferred,
            replay,
            profile,
            target.next_player(view.hands.len()),
        )
}

/// A Scream, or a Save, is not required when playing the known or promised
/// predecessor gives the endangered next player their own promised play. Evaluate the actual public
/// transition, including knowledge updates, without filling an unknown draw.
pub(super) fn known_play_occupies_next_player(
    view: &PlayerView,
    inferred: &HGroupInferences,
    profile: HGroupProfile,
    target: PlayerId,
) -> bool {
    inferred.cards.iter().any(|note| {
        // A card due as a connection is played as the identity promised.
        let promised = inferred
            .connection
            .filter(|connection| connection.card == note.card)
            .map(|connection| connection.identity);
        let exact = note.identities.single();
        let Some(identity) = promised.or(exact) else {
            return false;
        };
        if promised.is_none() && !inferred.playable_now.contains(&note.card) {
            return false;
        }
        if !is_playable_now(view, identity) {
            return false;
        }
        let after = ProspectiveTransition::play(view, view.observer, note.card, identity, true);
        projected_h_group_replay(&after, profile, target).is_some_and(|(d, r)| {
            let notes = crate::h_group::decision::infer_h_group_from_replay(&d, r, profile);
            !notes.playable_now.is_empty() && !notes.must_clue.contains(&target)
        })
    })
}

pub(super) fn emergency_chop_needs_protection(
    view: &PlayerView,
    inferred: &HGroupInferences,
    replay: &HGroupState,
    profile: HGroupProfile,
    target: PlayerId,
) -> bool {
    if replay.has_visible_due_play(view, target) {
        return false;
    }
    if projected_h_group_replay(view, profile, target).is_some_and(|(d, r)| {
        let target_notes = crate::h_group::decision::infer_h_group_from_replay(&d, r, profile);
        !target_notes.playable_now.is_empty()
            || convention_known_trash_discard(d.view(), &target_notes).is_some()
    }) {
        return false;
    }
    let Some(card) = inferred.chops[target.index()] else {
        return false;
    };
    let Some(identity) = view.identity(card) else {
        return false;
    };
    if !is_eventually_useful(view, identity) {
        return false;
    }
    let another_copy = view.hands.iter().flatten().any(|other| {
        other.id != card
            && (other.identity == Some(identity)
                || inferred
                    .card(other.id)
                    .is_some_and(|note| note.identities == IdentitySet::singleton(identity)))
    });
    identity.rank == Rank::Five
        || is_critical_save_identity(view, identity)
        || (!another_copy && (identity.rank == Rank::Two || is_playable_now(view, identity)))
}

pub(super) fn h_group_planning_action_safe(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    action: Action,
) -> bool {
    match action {
        Action::Play(card) => !prospective_play_has_unsafe_inference(deductions, profile, card),
        Action::Discard(_) | Action::Clue { .. } => true,
    }
}

pub(super) fn candidate_can_preempt_current_play(
    candidate: &CompiledClueAction,
    inferred: &HGroupInferences,
    replay: &HGroupState,
) -> bool {
    candidate.can_preempt_ordinary_play()
        || (candidate.purpose() == CluePurpose::Play
            && candidate.immediate_play()
            && candidate.action_coverage() >= 2
            && inferred.playable_now.iter().any(|playable| {
                inferred
                    .card(*playable)
                    .and_then(|card| card.promised_identity.or_else(|| card.identities.single()))
                    .is_some_and(|identity| replay.is_exact_transfer(*playable, identity))
            }))
}

pub(super) fn candidate_is_lie_component_finesse(
    view: &PlayerView,
    profile: HGroupProfile,
    candidate: &CompiledClueAction,
) -> bool {
    let Action::Clue { target, clue } = candidate.action else {
        return false;
    };
    let touched = crate::h_group::hand::touched_cards(view, target, clue);
    prospective_clue_primary_kind(view, profile, target, clue, &touched)
        == Some(HGroupClueKind::Unrecognized)
        && prospective_team_clue_signal_kinds(view, profile, target, clue, &touched)
            .contains(&HGroupMoveKind::LieComponentFinesse)
}

pub(super) fn derive_predictable_action(
    deductions: &LogicalDeductions,
    inferred: &HGroupInferences,
    replay: &HGroupState,
    profile: HGroupProfile,
    clues: &[CompiledClueAction],
) -> Option<Action> {
    let view = deductions.view();
    let has_forced_play = inferred.has_forced_play();
    let safe_at_last_strike = |action: Action| {
        if view.strikes < 2 {
            return Some(action);
        }
        match action {
            Action::Play(card) => logically_playable(deductions, card),
            Action::Discard(_) | Action::Clue { .. } => true,
        }
        .then_some(action)
    };

    if let Some(connection) = inferred.connection {
        legal_connection_actions(
            view,
            replay,
            profile,
            inferred,
            connection,
            clues,
            &view.legal_actions(),
        )
        .filter(|actions| actions.len() == 1)
        .and_then(|actions| safe_at_last_strike(actions[0]))
    } else if let [card] = inferred.discard_now.as_slice() {
        safe_at_last_strike(Action::Discard(*card))
    } else if gentlemans_discard_candidate(view, inferred, profile, &inferred.gotten())
        .is_none_or(|(_, identity)| identity.rank == Rank::One)
        && !clues.iter().any(|candidate| {
            (candidate.is_urgent_save()
                && hard_clue_obligation(view, replay, inferred, profile, candidate))
                || (!has_forced_play
                    && candidate_can_preempt_current_play(candidate, inferred, replay)
                    && (!completed_connection_focus_is_due(inferred)
                        || candidate_is_lie_component_finesse(view, profile, candidate)))
        })
        && inferred.playable_now.len() == 1
    {
        safe_at_last_strike(Action::Play(inferred.playable_now[0]))
    } else if inferred.must_clue.contains(&view.observer) && clues.len() == 1 {
        safe_at_last_strike(clues[0].action)
    } else {
        None
    }
}
