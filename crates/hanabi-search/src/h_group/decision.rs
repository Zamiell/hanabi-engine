use std::sync::OnceLock;

use hanabi_core::{Action, MAX_CLUE_TOKENS, PlayerId};

use self::{
    action_priority::{raw_h_group_action_priority, scheduled_play_preference},
    connection_response::pass_back_analysis,
    constraints::{
        derive_convention_constraints, derive_predictable_action, derive_preferred_action,
        h_group_planning_action_safe,
    },
    endgame::{EndgameCompletionPlan, endgame_progress},
    inference::logically_playable,
    ordering::{deferred_early_saves, ordered_h_group_actions_from_analysis},
};
use super::{
    action_preference::{ActionPreference, TerminalPlanProgress},
    candidate_pipeline::CompiledClueAction,
    constraint_graph::convention_belief_constraints,
    interpretation::h_group_rejected_clues_from_replay,
    model::{HGroupInferences, HGroupState},
    play_order::ordered_playable_cards,
    replay_h_group,
};
use crate::{ConventionActionReason, ConventionPolicyTier, HGroupProfile, LogicalDeductions};

mod action_priority;
mod connection_response;
mod constraints;
mod discard;
mod endgame;
mod inference;
mod ordering;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(super) use action_priority::can_park_surplus_five;
#[cfg(test)]
pub(super) use action_priority::semantic_play_order;
pub(super) use connection_response::{preferred_due_play_card, response_requires_pass_back};
pub(super) use constraints::emergency_discard_is_required;
pub(super) use discard::{convention_known_trash_discard, fresh_trash_chop_move_focus};
pub(super) use endgame::secured_finish_without_discard;
pub(super) use inference::{infer_h_group, infer_h_group_from_replay};
pub(super) use ordering::guided_blind_play;
#[cfg(test)]
pub(crate) use ordering::ordered_h_group_actions;

/// Semantic role assigned to an action before policy ordering is applied.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HGroupActionKind {
    Connection,
    RequiredDiscard,
    PromisedPlay,
    Clue {
        target: PlayerId,
        save: bool,
        immediate_play: bool,
    },
    Discard,
    Fallback,
}

/// One canonical H-Group analysis consumed by planning and action selection.
#[derive(Clone, Copy, Debug)]
pub(super) struct CompiledHGroupAction {
    pub(super) action: Action,
    pub(super) kind: HGroupActionKind,
    pub(super) preference: ActionPreference,
}

/// Complete convention decision for one observer-relative position.
#[derive(Clone, Debug, Default)]
pub(super) struct HGroupActionSet {
    pub(super) actions: Vec<CompiledHGroupAction>,
    pub(super) preferred: Option<Action>,
    pub(super) predictable: Option<Action>,
}

#[derive(Clone, Debug)]
pub(crate) struct HGroupAnalysis {
    replay: HGroupState,
    inferences: HGroupInferences,
    clue_candidates: OnceLock<super::candidate_pipeline::ClueCompilation>,
    /// The admitted clues, highest score first; ties keep admission order.
    ranked_clues: OnceLock<Vec<CompiledClueAction>>,
    endgame_completion: OnceLock<Option<EndgameCompletionPlan>>,
    action_set: OnceLock<HGroupActionSet>,
}

impl HGroupAnalysis {
    /// The observer's inferences from this analysis's replay.
    pub(super) const fn inferences(&self) -> &HGroupInferences {
        &self.inferences
    }
}

pub(super) fn build_h_group_analysis(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
) -> HGroupAnalysis {
    let replay = replay_h_group(deductions, profile);
    let inferences = infer_h_group_from_replay(deductions, replay.clone(), profile);
    HGroupAnalysis {
        replay,
        inferences,
        clue_candidates: OnceLock::new(),
        ranked_clues: OnceLock::new(),
        endgame_completion: OnceLock::new(),
        action_set: OnceLock::new(),
    }
}

pub(super) fn analysis_clue_candidates<'a>(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    analysis: &'a HGroupAnalysis,
) -> &'a [CompiledClueAction] {
    analysis
        .clue_candidates
        .get_or_init(|| {
            super::with_prospective_analysis_cache(deductions.view(), profile, || {
                super::candidate_pipeline::compile(deductions, profile, &analysis.replay)
            })
        })
        .admitted
        .as_slice()
}

/// The admitted clues, highest score first. The sort is stable, so equal
/// scores keep admission order.
fn ranked_clue_candidates<'a>(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    analysis: &'a HGroupAnalysis,
) -> &'a [CompiledClueAction] {
    analysis.ranked_clues.get_or_init(|| {
        let mut ranked = analysis_clue_candidates(deductions, profile, analysis).to_vec();
        ranked.sort_by_key(|candidate| core::cmp::Reverse(candidate.score()));
        ranked
    })
}

/// Builds the single action analysis consumed by convention decisions and planning.
/// Semantic admissibility, ordering, priorities, and predictability must be derived
/// here instead of being independently reconstructed by each consumer.
fn analyze_h_group_actions_from_analysis<'a>(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    analysis: &'a HGroupAnalysis,
) -> &'a HGroupActionSet {
    if let Some(cached) = analysis.action_set.get() {
        return cached;
    }
    let action_cache = &analysis.action_set;
    let pass_back = pass_back_analysis(deductions, profile, analysis);
    let analysis = pass_back.as_ref().unwrap_or(analysis);
    let inferred = &analysis.inferences;
    let clue_candidates = ranked_clue_candidates(deductions, profile, analysis);

    let ordered = ordered_h_group_actions_from_analysis(deductions, profile, analysis);
    let play_order = ordered_playable_cards(deductions.view(), inferred, profile);
    let analyzed = ordered
        .iter()
        .copied()
        .map(|action| {
            let clue = clue_candidates
                .iter()
                .find(|candidate| candidate.action == action);
            let priority = raw_h_group_action_priority(deductions, profile, analysis, action);
            let terminal_progress = clue
                .and_then(|candidate| endgame_progress(deductions, profile, analysis, candidate));
            CompiledHGroupAction {
                action,
                kind: classify_h_group_action(action, inferred, clue),
                preference: scheduled_play_preference(
                    ActionPreference::new(
                        terminal_progress.map_or(priority, TerminalPlanProgress::within_category),
                        terminal_progress.is_some(),
                    ),
                    deductions.view(),
                    inferred,
                    profile,
                    action,
                    &play_order,
                ),
            }
        })
        .collect::<Vec<_>>();

    let constraints = derive_convention_constraints(
        deductions.view(),
        inferred,
        &analysis.replay,
        profile,
        clue_candidates,
        &analyzed,
    );
    let predictable = derive_predictable_action(
        deductions,
        inferred,
        &analysis.replay,
        profile,
        clue_candidates,
    )
    .filter(|action| constraints.allows(*action))
    .or_else(|| constraints.single_required());
    let mut analyzed = analyzed
        .into_iter()
        .filter(|candidate| constraints.allows(candidate.action))
        .collect::<Vec<_>>();
    let early_saves = deferred_early_saves(deductions.view(), analysis, clue_candidates);
    for candidate in &mut analyzed {
        let policy_tier = if constraints.kind().is_some() {
            ConventionPolicyTier::Required
        } else if candidate.kind == HGroupActionKind::Fallback {
            ConventionPolicyTier::Fallback
        } else if early_saves.contains(&candidate.action) {
            ConventionPolicyTier::Deferred
        } else {
            ConventionPolicyTier::Admitted
        };
        candidate.preference = candidate.preference.with_policy_tier(policy_tier);
    }
    let (ranked_preferred, _constraint_reason) = derive_preferred_action(
        deductions,
        profile,
        clue_candidates,
        &analyzed,
        &constraints,
    );
    // Keep the fast continuation policy consistent with its prediction.
    // Root search separately distinguishes a policy prediction from a hard
    // convention requirement in analyze_h_group_convention.
    let preferred = predictable.or(ranked_preferred);

    debug_assert!(analyzed.iter().all(|analysis| match analysis.kind {
        HGroupActionKind::RequiredDiscard | HGroupActionKind::Discard => {
            matches!(analysis.action, Action::Discard(_))
        }
        HGroupActionKind::PromisedPlay | HGroupActionKind::Connection => {
            matches!(analysis.action, Action::Play(_))
        }
        HGroupActionKind::Clue { target, .. } =>
            matches!(analysis.action, Action::Clue { target: actual, .. } if actual == target),
        HGroupActionKind::Fallback => true,
    }));
    let decision = HGroupActionSet {
        actions: analyzed,
        preferred,
        predictable,
    };
    action_cache.get_or_init(|| decision)
}

/// Constructs every convention-facing result from one history replay and one
/// inference pass.
pub(crate) fn analyze_h_group_convention(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
) -> crate::ConventionAnalysis {
    let analysis = build_h_group_analysis(deductions, profile);
    let actions = analyze_h_group_actions_from_analysis(deductions, profile, &analysis);
    let admitted_actions = actions
        .actions
        .iter()
        .map(|candidate| candidate.action)
        .collect::<Vec<_>>();
    let mut rejected_actions = h_group_rejected_clues_from_replay(
        deductions,
        profile,
        &analysis.replay,
        &admitted_actions,
    );
    if let Some(compiled) = analysis.clue_candidates.get() {
        for rejection in &compiled.rejected {
            if !admitted_actions.contains(&rejection.action) {
                if let Some(existing) = rejected_actions
                    .iter_mut()
                    .find(|old| old.action == rejection.action)
                {
                    *existing = *rejection;
                } else {
                    rejected_actions.push(*rejection);
                }
            }
        }
    }
    let ranked = actions
        .actions
        .iter()
        .map(|candidate| crate::ConventionAction {
            action: candidate.action,
            preference: candidate.preference,
            reason: convention_action_reason(candidate.kind),
        })
        .collect();
    let preferred = select_h_group_action_from_analysis(deductions, profile, &analysis);
    // A rollout-policy prediction is not a hard restriction on root search.
    // An ordinary known play may be deferred for a productive clue; only
    // actual convention requirements (or a single admitted action) can
    // prevent the planner from comparing the alternatives.
    let forced = actions.predictable.filter(|action| {
        if analysis_clue_candidates(deductions, profile, &analysis)
            .iter()
            .any(|candidate| candidate.action == *action && candidate.conditional())
        {
            return false;
        }
        actions.actions.len() == 1
            || matches!(action, Action::Play(card) if analysis.inferences.is_forced_play(*card))
            || actions.actions.iter().any(|candidate| {
                candidate.action == *action
                    && candidate.preference.policy_tier() == ConventionPolicyTier::Required
            })
    });
    let belief_constraints =
        convention_belief_constraints(deductions, &analysis.replay, &analysis.inferences);
    crate::ConventionAnalysis {
        clue_explanations: if crate::diagnostics::enabled() {
            analysis_clue_candidates(deductions, profile, &analysis)
                .iter()
                .map(|candidate| {
                    let mut explanation = candidate.explanation();
                    explanation.safety_continuation = crate::diagnostics::safety_continuation(
                        deductions.view(),
                        candidate.action,
                    );
                    explanation.interpretation =
                        crate::diagnostics::meaning(deductions.view(), candidate.action);
                    explanation
                })
                .collect()
        } else {
            Vec::new()
        },
        inferences: crate::ConventionInferences::HGroup(Box::new(analysis.inferences.clone())),
        actions: ranked,
        rejected_actions,
        preferred_action: preferred,
        forced_action: forced,
        belief_constraints,
        same_move_preferences: super::same_move::same_move_preferences(
            deductions, profile, &analysis,
        ),
        bottom_deck_chop_moves: super::same_move::bottom_deck_chop_moves(
            deductions, profile, &analysis,
        ),
    }
}

fn convention_action_reason(kind: HGroupActionKind) -> ConventionActionReason {
    match kind {
        HGroupActionKind::Connection => ConventionActionReason::Connection,
        HGroupActionKind::RequiredDiscard => ConventionActionReason::RequiredDiscard,
        HGroupActionKind::PromisedPlay => ConventionActionReason::PromisedPlay,
        HGroupActionKind::Clue { save: true, .. } => ConventionActionReason::SaveClue,
        HGroupActionKind::Clue {
            immediate_play: true,
            ..
        } => ConventionActionReason::PlayClue,
        HGroupActionKind::Clue { .. } => ConventionActionReason::OtherClue,
        HGroupActionKind::Discard => ConventionActionReason::Discard,
        HGroupActionKind::Fallback => ConventionActionReason::Fallback,
    }
}

fn classify_h_group_action(
    action: Action,
    inferred: &HGroupInferences,
    clue: Option<&CompiledClueAction>,
) -> HGroupActionKind {
    if inferred
        .connection
        .is_some_and(|connection| action == Action::Play(connection.card))
    {
        HGroupActionKind::Connection
    } else if inferred
        .discard_now
        .iter()
        .any(|card| action == Action::Discard(*card))
    {
        HGroupActionKind::RequiredDiscard
    } else if inferred
        .playable_now
        .iter()
        .any(|card| action == Action::Play(*card))
    {
        HGroupActionKind::PromisedPlay
    } else if let Some(candidate) = clue {
        HGroupActionKind::Clue {
            target: candidate.target(),
            save: candidate.is_save(),
            immediate_play: candidate.immediate_play(),
        }
    } else if matches!(action, Action::Discard(_)) {
        HGroupActionKind::Discard
    } else {
        HGroupActionKind::Fallback
    }
}

pub(crate) fn select_h_group_action(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
) -> Option<Action> {
    let analysis = build_h_group_analysis(deductions, profile);
    select_h_group_action_from_analysis(deductions, profile, &analysis)
}

fn select_h_group_action_from_analysis(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    analysis: &HGroupAnalysis,
) -> Option<Action> {
    let view = deductions.view();
    let decision = analyze_h_group_actions_from_analysis(deductions, profile, analysis);
    if view.strikes >= 2 {
        let inferred = &analysis.inferences;
        let safe = |action: &Action| match action {
            Action::Play(card) => {
                logically_playable(deductions, *card) || inferred.playable_now.contains(card)
            }
            Action::Discard(_) | Action::Clue { .. } => true,
        };
        if let Some(action) = decision
            .preferred
            .filter(|action| {
                h_group_planning_action_safe(deductions, profile, *action) && safe(action)
            })
            .or_else(|| {
                decision
                    .actions
                    .iter()
                    .map(|analysis| analysis.action)
                    .find(|action| {
                        h_group_planning_action_safe(deductions, profile, *action) && safe(action)
                    })
            })
        {
            return Some(action);
        }
        if view.clue_tokens < MAX_CLUE_TOKENS {
            let own_hand = &view.hands[view.observer.index()];
            let gotten = inferred.gotten();
            let known_trash = convention_known_trash_discard(view, inferred);
            if let Some(discard) = known_trash
                .or(inferred.chops[view.observer.index()])
                .filter(|card| !inferred.is_saved(*card))
                .or_else(|| {
                    own_hand
                        .iter()
                        .map(|card| card.id)
                        .find(|card| !gotten.contains(card) && !inferred.is_saved(*card))
                })
                .or_else(|| {
                    own_hand
                        .iter()
                        .map(|card| card.id)
                        .find(|card| !inferred.is_saved(*card))
                })
            {
                return Some(Action::Discard(discard));
            }
            return crate::ConventionAgnosticPolicy
                .select_action(deductions)
                .ok();
        }
        return view
            .legal_actions()
            .into_iter()
            .find(|action| matches!(action, Action::Clue { .. }));
    }
    if let Some(action) = decision.preferred {
        return Some(action);
    }

    if view.clue_tokens == MAX_CLUE_TOKENS {
        return view
            .legal_actions()
            .into_iter()
            .find(|action| matches!(action, Action::Clue { .. }));
    }
    crate::ConventionAgnosticPolicy
        .select_action(deductions)
        .ok()
}
