//! Numeric action priorities and the play order within one category.

use hanabi_core::{Action, CardId, Clue, MAX_CLUE_TOKENS, PlayerView, Rank};

use super::{
    HGroupAnalysis, analysis_clue_candidates,
    connection_response::{
        clue_can_defer_connection, clue_preempts_play_obligation, hard_clue_obligation,
        paused_priority_play,
    },
    constraints::{
        candidate_can_preempt_current_play, candidate_is_lie_component_finesse,
        satisfies_hard_protection,
    },
    discard::{convention_known_trash_discard, double_discard_chop, scored_discard_candidate},
    endgame::{direct_play_completes_without_extra_token, endgame_progress},
    inference::infer_h_group_from_replay,
};
use crate::{
    HGroupProfile, LogicalDeductions,
    h_group::{
        action_preference::{ActionPreference, TerminalPlanProgress, priority},
        candidate::CluePurpose,
        candidate_pipeline::CompiledClueAction,
        identity::{is_eventually_useful, is_playable_now},
        interpretation::h_group_clue_candidates_from_replay,
        model::{HGroupInferences, PerspectiveDepth},
        perspective::{PerspectiveProjector, ProspectiveTransition},
        rules::{HGroupRuleId, rule_enabled},
    },
};

/// Priority of discarding `card` when it is the actor's chosen discard.
pub(super) fn selected_discard_priority(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    analysis: &HGroupAnalysis,
    card: CardId,
) -> Option<i32> {
    let inferred = &analysis.inferences;
    let (candidate, score) = scored_discard_candidate(deductions.view(), inferred, profile)?;
    if candidate != card {
        return None;
    }
    if double_discard_chop(deductions.view(), inferred, card) {
        return Some(priority::DOUBLE_DISCARD);
    }
    if direct_play_completes_without_extra_token(deductions, profile, analysis, card) {
        // A valid transfer remains a candidate, but a surplus
        // token cannot outweigh the simpler funded completion.
        return Some(priority::KNOWN_PLAY - 1);
    }
    early_game_clue_handoff_priority(deductions, profile, analysis, card)
        .or_else(|| {
            crate::h_group::draw_distribution::discard_priority(
                deductions,
                inferred,
                profile,
                analysis_clue_candidates(deductions, profile, analysis),
                card,
            )
        })
        .or_else(|| deferred_teamwork_priority(deductions, profile, analysis, card))
        .or(Some(priority::CLUE_BASE + i32::from(score)))
}

pub(super) fn raw_h_group_action_priority(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    analysis: &HGroupAnalysis,
    action: Action,
) -> i32 {
    let inferred = &analysis.inferences;
    if let Action::Play(card) = action
        && inferred.is_forced_play(card)
    {
        return priority::FORCED_PLAY;
    }
    if inferred
        .connection
        .is_some_and(|connection| action == Action::Play(connection.card))
    {
        return priority::CONNECTION_PLAY;
    }
    if inferred.connection.is_some_and(|connection| {
        paused_priority_play(deductions.view(), inferred, connection)
            .is_some_and(|card| action == Action::Play(card))
    }) {
        return priority::PAUSED_PRIORITY_PLAY;
    }
    if inferred.connection.is_some_and(|connection| {
        analysis_clue_candidates(deductions, profile, analysis)
            .iter()
            .find(|candidate| candidate.action == action)
            .is_some_and(|candidate| clue_can_defer_connection(inferred, connection, candidate))
    }) {
        // Starting another valid connection is the strongest permitted
        // deferral: it creates multiple future plays while the demonstrated
        // layer remains safely parked.
        return priority::DEFERRING_CONNECTION_CLUE;
    }
    if inferred
        .discard_now
        .iter()
        .any(|card| action == Action::Discard(*card))
    {
        return priority::REQUIRED_DISCARD;
    }
    if inferred
        .playable_now
        .iter()
        .any(|card| action == Action::Play(*card))
    {
        return priority::KNOWN_PLAY;
    }
    if let Action::Discard(card) = action
        && let Some(priority) = selected_discard_priority(deductions, profile, analysis, card)
    {
        return priority;
    }
    let clue_candidate = analysis_clue_candidates(deductions, profile, analysis)
        .iter()
        .find(|candidate| candidate.action == action);
    let clue_priority = clue_candidate.map_or(priority::UNADMITTED_CLUE, |candidate| {
        endgame_progress(deductions, profile, analysis, candidate).map_or_else(
            || priority::CLUE_BASE + i32::from(candidate.score()),
            TerminalPlanProgress::encoded_priority,
        )
    });
    adjust_clue_priority(
        deductions,
        profile,
        analysis,
        action,
        clue_candidate,
        clue_priority,
    )
}

/// Applies play-obligation precedence after the candidate's within-tier clue
/// value has been computed. Keeping this phase separate prevents base clue
/// scoring from silently overriding a forced or already-promised action.
pub(super) fn adjust_clue_priority(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    analysis: &HGroupAnalysis,
    action: Action,
    clue_candidate: Option<&CompiledClueAction>,
    clue_priority: i32,
) -> i32 {
    let inferred = &analysis.inferences;
    let has_forced_play = inferred.has_forced_play();
    if has_forced_play
        && clue_candidate.is_some_and(|candidate| {
            !hard_clue_obligation(
                deductions.view(),
                &analysis.replay,
                inferred,
                profile,
                candidate,
            )
        })
    {
        // A Bluff/Ejection play is a demonstrated convention obligation, not
        // an ordinary exact play that may be parked for a more efficient clue.
        // Only a genuinely hard Fix or endangered Save can interrupt it.
        clue_priority.min(priority::YIELDING_CLUE_CAP)
    } else if !inferred.playable_now.is_empty()
        && clue_candidate.is_some_and(|candidate| {
            (candidate_can_preempt_current_play(candidate, inferred, &analysis.replay)
                || (candidate.expiring_multi_card_opportunity()
                    && can_park_surplus_five(deductions.view(), inferred)))
                && (!completed_connection_focus_is_due(inferred)
                    || candidate_is_lie_component_finesse(deductions.view(), profile, candidate))
        })
    {
        if clue_candidate.is_some_and(|candidate| {
            play_preserves_clue_for_free_teammate(deductions, profile, analysis, candidate)
        }) {
            return clue_priority.min(priority::KNOWN_PLAY - 1);
        }
        // A semantically strong setup clue can occupy several teammates while
        // the giver's exact play remains safely parked. Treating every known
        // play as forced made this multi-play line disappear from planning.
        let preemption_value =
            if clue_candidate.is_some_and(|candidate| candidate.preserves_visible_continuation()) {
                let Action::Clue { target, clue } = action else {
                    unreachable!("only clues have convention candidates")
                };
                i32::try_from(
                    deductions.view().hands[target.index()]
                        .iter()
                        .filter_map(|card| card.identity)
                        .filter(|identity| clue.matches(*identity))
                        .filter(|identity| is_eventually_useful(deductions.view(), *identity))
                        .count(),
                )
                .unwrap_or(i32::MAX - priority::PREEMPTING_CLUE_FLOOR)
            } else {
                i32::from(matches!(
                    action,
                    Action::Clue {
                        clue: Clue::Suit(_),
                        ..
                    }
                ))
            };
        clue_priority.max(priority::PREEMPTING_CLUE_FLOOR + preemption_value)
    } else if !inferred.playable_now.is_empty()
        && clue_candidate.is_some_and(|candidate| {
            let view = deductions.view();
            let replay = &analysis.replay;
            // Any clue meeting a hard protection obligation preempts the play,
            // not only the first Save that raised it.
            let protects = analysis_clue_candidates(deductions, profile, analysis)
                .iter()
                .find(|urgent| hard_clue_obligation(view, replay, inferred, profile, urgent))
                .is_some_and(|urgent| {
                    satisfies_hard_protection(view, replay, profile, inferred, urgent, candidate)
                });
            !protects && !clue_preempts_play_obligation(view, replay, inferred, profile, candidate)
        })
    {
        // An Occupied player normally takes their promised play. This applies
        // to a valuable ordinary 2 Save for the next player as well as to an
        // off-turn clue; only a genuinely urgent Save or immediate occupancy
        // clue may preempt the obligation.
        clue_priority.min(priority::YIELDING_CLUE_CAP)
    } else {
        clue_priority
    }
}

/// Divide work before parking a known play for a setup clue. Moving the clue
/// one seat later is safe only when its recipient-relative consequences are
/// preserved and the next player has neither an obligation nor a better clue.
/// This checks a symbolic successful play; the new draw stays unknown.
/// <https://hanabi.github.io/beginner/other-general-strategy/#check-team-chops>
pub(super) fn play_preserves_clue_for_free_teammate(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    analysis: &HGroupAnalysis,
    candidate: &CompiledClueAction,
) -> bool {
    let source = deductions.view();
    let next = source.observer.next_player(source.hands.len());
    if candidate.purpose() != CluePurpose::Play
        || candidate.target() == next
        || hard_clue_obligation(
            source,
            &analysis.replay,
            &analysis.inferences,
            profile,
            candidate,
        )
    {
        return false;
    }
    let Some(outcome) =
        crate::h_group::clue_outcome::scheduled_clue_outcome(source, profile, candidate)
    else {
        return false;
    };
    if outcome.public_actions.is_empty()
        || outcome
            .public_actions
            .iter()
            .any(|action| action.owner == next)
    {
        return false;
    }
    analysis.inferences.cards.iter().any(|card| {
        if !analysis.inferences.playable_now.contains(&card.card) {
            return false;
        }
        let Some(identity) = card.identities.single() else {
            return false;
        };
        if !is_playable_now(source, identity) {
            return false;
        }
        let after =
            ProspectiveTransition::successful_play(source, source.observer, card.card, identity);
        let Some((future_deductions, future_replay)) = PerspectiveProjector::new(&after, profile)
            .project(next, PerspectiveDepth::NestedRecipients)
        else {
            return false;
        };
        let future_inferred =
            infer_h_group_from_replay(&future_deductions, future_replay.clone(), profile);
        if !crate::h_group::action_schedule::ActionWindow::from_inferences(
            future_deductions.view(),
            &future_inferred,
        )
        .is_free()
        {
            return false;
        }
        let future =
            h_group_clue_candidates_from_replay(&future_deductions, profile, &future_replay);
        let Some(same) = future.iter().find(|later| later.action == candidate.action) else {
            return false;
        };
        if future.iter().any(|other| {
            hard_clue_obligation(
                future_deductions.view(),
                &future_replay,
                &future_inferred,
                profile,
                other,
            ) || other.action_coverage() > same.action_coverage()
        }) {
            return false;
        }
        let Some(later) = crate::h_group::clue_outcome::scheduled_clue_outcome(
            future_deductions.view(),
            profile,
            same,
        ) else {
            return false;
        };
        same_consequences(&later, &outcome)
    })
}

/// Whether two outcomes of the same clue lead to the same public and owner
/// actions, protect the same cards, and start the same connections.
pub(super) fn same_consequences(
    later: &crate::h_group::outcome::LineOutcome,
    earlier: &crate::h_group::outcome::LineOutcome,
) -> bool {
    later.public_actions == earlier.public_actions
        && later.owner_actions == earlier.owner_actions
        && later.protected_cards == earlier.protected_cards
        && later.new_connections == earlier.new_connections
}

/// A token-refunding play can wait for an expiring efficient clue when the
/// existing token supply already covers that clue and visible urgent needs.
/// This is scheduling, not a change to level 25's order among actual plays.
/// No hidden identity or future draw is used to declare a refund unnecessary.
/// <https://hanabi.github.io/level-25/#the-priority-prompt--the-priority-finesse>
pub(in crate::h_group) fn can_park_surplus_five(
    source: &PlayerView,
    inferred: &HGroupInferences,
) -> bool {
    let critical_saves = inferred
        .chops
        .iter()
        .flatten()
        .filter(|card| {
            crate::h_group::identity::sight_of(source, **card).is_seen_as(|identity| {
                crate::h_group::identity::is_critical_save_identity(source, identity)
            })
        })
        .count();
    let reserve = crate::h_group::plan::ResourceSchedule::reserve(
        u8::try_from(critical_saves).unwrap_or(u8::MAX),
        u8::try_from(inferred.must_clue.len()).unwrap_or(u8::MAX),
        false,
        true,
    );
    source.clue_tokens >= reserve
        && !inferred.playable_now.is_empty()
        && inferred.playable_now.iter().all(|playable| {
            inferred.card(*playable).is_some_and(|card| {
                card.identities
                    .all_nonempty(|identity| identity.rank == Rank::Five)
            })
        })
}

/// Prefer swapping an interchangeable clue and discard when only the current
/// player can discard without ending Early Game. This is a scheduling
/// preference, not permission to discard unknown cards or delay a repair.
/// [Ending the Early Game](https://hanabi.github.io/level-9/#ending-the-early-game).
pub(super) fn early_game_clue_handoff_priority(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    analysis: &HGroupAnalysis,
    discard: CardId,
) -> Option<i32> {
    let source = deductions.view();
    crate::h_group::plan::ResourceSchedule::discard_then_clue(source.clue_tokens, source.turn)?;
    let inferred = &analysis.inferences;
    if !analysis.replay.early_game
        || !rule_enabled(profile, HGroupRuleId::Stalling)
        || source.clue_tokens == 0
        || source.clue_tokens == MAX_CLUE_TOKENS
        || inferred.connection.is_some()
        || !inferred.playable_now.is_empty()
        || !inferred.discard_now.is_empty()
        || inferred.must_clue.contains(&source.observer)
        || convention_known_trash_discard(source, inferred) != Some(discard)
    {
        return None;
    }
    let candidates = analysis_clue_candidates(deductions, profile, analysis);
    if candidates
        .iter()
        .any(|candidate| candidate.is_urgent_save() || candidate.purpose() == CluePurpose::Fix)
    {
        return None;
    }
    let best = candidates
        .iter()
        .max_by_key(|candidate| candidate.score())?;
    let next = source.observer.next_player(source.hands.len());
    if best.purpose() != CluePurpose::Play || best.target() == next {
        return None;
    }
    let outcome = crate::h_group::clue_outcome::scheduled_clue_outcome(source, profile, best)?;
    // No promised actor may lose a turn when the clue moves one seat later.
    if outcome.public_actions.is_empty()
        || outcome
            .public_actions
            .iter()
            .any(|action| action.owner == next)
    {
        return None;
    }
    let Action::Clue { target, clue } = best.action else {
        return None;
    };
    let touched = source.hands[target.index()]
        .iter()
        .filter_map(|card| {
            card.identity
                .filter(|identity| clue.matches(*identity))
                .map(|_| card.id)
        })
        .collect::<Vec<_>>();
    let clued = ProspectiveTransition::clue(source, target, clue, &touched);
    let (next_deductions, next_replay) = PerspectiveProjector::new(&clued, profile)
        .project(next, PerspectiveDepth::NestedRecipients)?;
    let next_inferred = infer_h_group_from_replay(&next_deductions, next_replay, profile);
    let (next_discard, _) =
        scored_discard_candidate(next_deductions.view(), &next_inferred, profile)?;
    if !crate::h_group::action_schedule::ActionWindow::from_inferences(
        next_deductions.view(),
        &next_inferred,
    )
    .is_free()
        || next_inferred.chops[next.index()] != Some(next_discard)
        || convention_known_trash_discard(next_deductions.view(), &next_inferred).is_some()
    {
        return None;
    }
    let identities = deductions.possible_identities(discard)?;
    if identities.is_empty() {
        return None;
    }
    for identity in identities.iter() {
        let after = ProspectiveTransition::discard(source, source.observer, discard, identity);
        let (next_deductions, next_replay) = PerspectiveProjector::new(&after, profile)
            .project(next, PerspectiveDepth::NestedRecipients)?;
        if !next_replay.early_game {
            return None;
        }
        let future = h_group_clue_candidates_from_replay(&next_deductions, profile, &next_replay);
        let same = future
            .iter()
            .find(|candidate| candidate.action == best.action)?;
        let later = crate::h_group::clue_outcome::scheduled_clue_outcome(
            next_deductions.view(),
            profile,
            same,
        )?;
        if !same_consequences(&later, &outcome) {
            return None;
        }
    }
    // Carry the value of the preserved clue, then apply only a one-point
    // scheduling tiebreak. Do not make safe trash intrinsically worth more.
    Some(priority::CLUE_TIEBREAK + i32::from(best.score()))
}

/// Values passing the final clue token when the next player can use the
/// recovered token for a strictly more efficient convention line.
///
/// This is a one-action symbolic continuation, not a hidden-world rollout.
/// The current player does not know the discarded identity, so every identity
/// in its logical domain is projected. Deferral is rewarded only when the
/// next player has a convention-valid clue with greater action coverage in
/// every branch.
pub(super) fn deferred_teamwork_priority(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    analysis: &HGroupAnalysis,
    discard: CardId,
) -> Option<i32> {
    let source = deductions.view();
    crate::h_group::plan::ResourceSchedule::discard_then_clue(source.clue_tokens, source.turn)?;
    if source.clue_tokens != 1 || !rule_enabled(profile, HGroupRuleId::SpecialFinesses) {
        return None;
    }
    let current_candidates = analysis_clue_candidates(deductions, profile, analysis);
    let current_coverage = current_candidates
        .iter()
        .map(deferred_teamwork_action_count)
        .max()
        .unwrap_or(0);
    if current_coverage < 2 {
        return None;
    }
    let identities = deductions.possible_identities(discard)?;
    if identities.is_empty() {
        return None;
    }
    let mut guaranteed_future_coverage = u8::MAX;
    for identity in identities.iter() {
        let after = ProspectiveTransition::discard(source, source.observer, discard, identity);
        let next = after.current_player;
        let (next_deductions, next_replay) = PerspectiveProjector::new(&after, profile)
            .project(next, PerspectiveDepth::NestedRecipients)?;
        let best_future_coverage =
            h_group_clue_candidates_from_replay(&next_deductions, profile, &next_replay)
                .iter()
                .map(deferred_teamwork_action_count)
                .max()
                .unwrap_or(0);
        guaranteed_future_coverage = guaranteed_future_coverage.min(best_future_coverage);
    }
    let extra_actions = guaranteed_future_coverage.checked_sub(current_coverage)?;
    if extra_actions == 0 {
        return None;
    }
    let best_immediate_clue = current_candidates
        .iter()
        .map(|candidate| priority::CLUE_BASE + i32::from(candidate.score()))
        .max()
        .unwrap_or(0);
    Some(best_immediate_clue + priority::DEFERRED_TEAMWORK_PER_ACTION * i32::from(extra_actions))
}

/// Counts only a convention-established multi-action line when deciding
/// whether to spend a turn manufacturing a clue token. Projection closure can
/// expose incidental future actions, but an ordinary one-for-one Play Clue is still a
/// one-action comparison for Teamwork deferral.
pub(super) fn deferred_teamwork_action_count(candidate: &CompiledClueAction) -> u8 {
    if candidate.connection_steps() > 0 {
        candidate.action_coverage()
    } else {
        u8::from(candidate.action_coverage() > 0)
    }
}

/// Once teammates have demonstrated a connection for a clue, its focus is a
/// due convention response rather than an ordinary exact play that can be
/// parked for a new setup.
pub(super) fn completed_connection_focus_is_due(inferred: &HGroupInferences) -> bool {
    !inferred.completed_connection_focuses.is_empty()
}

pub(super) fn scheduled_play_preference(
    preference: ActionPreference,
    view: &PlayerView,
    inferred: &HGroupInferences,
    profile: HGroupProfile,
    action: Action,
    ordered: &[CardId],
) -> ActionPreference {
    let Action::Play(card) = action else {
        return preference;
    };
    preference
        .with_teammate_play_priority(crate::h_group::play_order::has_teammate_play_priority(
            view, inferred, profile, card,
        ))
        .with_play_order(semantic_play_order(view, inferred, profile, card, ordered))
}

/// A permitted pause of a demonstrated layer is a strategic alternative, not
/// a violation of the generic blind-play-first priority table.
/// <https://hanabi.github.io/level-25/#the-paused-priority-finesse>
pub(in crate::h_group) fn semantic_play_order(
    view: &PlayerView,
    inferred: &HGroupInferences,
    profile: HGroupProfile,
    card: CardId,
    ordered: &[CardId],
) -> Option<usize> {
    if !rule_enabled(profile, HGroupRuleId::Priority) {
        return None;
    }
    if inferred.connection.is_some_and(|connection| {
        paused_priority_play(view, inferred, connection)
            .is_some_and(|paused| card == paused || card == connection.card)
    }) {
        return None;
    }
    ordered.iter().position(|candidate| *candidate == card)
}
