//! H-Group convention inference.
//!
//! This module deliberately contains interpretations, not game rules or
//! logical clue facts. H-Group profiles are cumulative: a level-N profile
//! enables every interpretation through level N, while `max` also enables the
//! rare moves in the extras chapters of the pinned ruleset.

use std::cell::RefCell;
use std::sync::{Arc, OnceLock};

use hanabi_core::{
    Action, Card, CardId, Clue, ClueFacts, GameStatus, MAX_CLUE_TOKENS, ObservedCard,
    ObservedEvent, ObservedHistoryEntry, PlayerId, PlayerView, Rank, Suit,
};

use crate::{
    BeliefConstraints, ConventionActionReason, ConventionRejectionReason, HGroupProfile,
    IdentitySet, LogicalDeductions, RejectedConventionAction,
};

mod action_analysis;
mod action_preference;
mod action_schedule;
mod admission;
mod bluff;
mod candidate;
mod candidate_pipeline;
mod chop_safety;
mod claims;
mod clue_outcome;
mod compiled_line;
mod connection;
mod connection_planning;
mod constraint_graph;
mod constraints;
#[cfg(test)]
mod coverage;
mod decision;
mod distribution;
mod draw_distribution;
mod duplicate_touch;
mod effects;
mod efficiency;
mod epistemic;
mod event_reducer;
mod facts;
mod frontier_value;
mod hand;
mod history_reducer;
mod hypothesis;
mod identity;
mod information_value;
mod inspect;
mod interpretation;
mod interpretation_resolution;
mod inverse_planning;
mod knowledge_effects;
mod ledger;
mod levels;
mod line_state;
mod model;
mod move_kind;
mod outcome;
mod perspective;
mod plan;
mod play_order;
mod positional_value;
mod primary;
mod principle_validation;
mod private_policy;
mod projection_requirements;
mod prospective;
mod public_layers;
mod recognition;
mod replay_memo;
mod rule_engine;
mod rules;
mod same_move;
mod strategic_value;
mod symbolic_line;
mod transition;
mod turn_context;

use crate::ClueRecognition;
#[cfg(test)]
use crate::HGroupLevel;
use action_analysis::{CompiledHGroupAction, HGroupActionKind, HGroupActionSet};
pub use action_preference::ActionPreference;
use action_preference::{TerminalPlanProgress, priority};
use action_schedule::{ActionSchedule, StackTimeline};
pub use action_schedule::{ActionWindow, TurnCommitment};
use bluff::{
    BluffTargetKind, bluff_play_connects, bluff_target_kind_at, bluff_target_order_is_legal,
};
use candidate::{ClueProposal, CluePurpose, ClueSchedule, ClueValue, clue_score};
use candidate_pipeline::CompiledClueAction;
use claims::{IdentityClaims, claimed_identities_at_clue};
use connection::{
    ConnectionClueMatch, ConnectionManager, ConnectionObligation, ConnectionTransitionReason,
    PromiseId,
};
use constraint_graph::ConventionConstraintGraph;
use constraints::{ConventionConstraints, ConventionRequirementKind};
pub(crate) use decision::analyze_h_group_convention;
pub use decision::infer_h_group;
#[cfg(test)]
use decision::ordered_h_group_actions;
use decision::{infer_h_group_from_replay, preferred_due_play_card, select_h_group_action};
use effects::{ConventionJournal, ConventionReducer, EffectBatch, SignalHistory};
use epistemic::{EpistemicState, owner_knowledge_read_model};
use event_reducer::HGroupRuleEffects;
use facts::{ConventionFacts, IdentityClaimRelation};
use hand::{
    chop, double_discard_identity, finesse_position, finesse_position_id, five_chop_moved_card,
    five_pulled_card, focus, is_critical_save_identity, remove_card,
};
use hypothesis::{InterpretationHypotheses, InterpretationSource};
use identity::{
    card_is_trash, is_card_identity_accounted_trash, is_convention_trash, is_playable_at,
    is_playable_now, is_trash_at, sight_of,
};
use information_value::convention_information_value;
pub use inspect::describe_reading;
#[cfg(test)]
use interpretation::h_group_clue_candidates;
use interpretation::{
    SnapshotContext, build_convention_knowledge, convention_card_inferences,
    elimination_finesse_card, h_group_clue_candidates_from_replay,
    h_group_rejected_clues_from_replay, infer_clue_to_self, loaded_connection_plan,
    recipient_replay_assessment, snapshot_good_touch_identities, snapshot_play_identities,
    snapshot_save_identities,
};
use knowledge_effects::{CardKnowledgeEffect, ConventionKnowledge, KnowledgeSource};
use ledger::{
    ConventionCardSetSnapshot, EffectSource, ProvenancedCardSet,
    reconcile_connection_fact_lifecycles,
};
use model::{
    CardSet, ClueConnectionStep, ClueInterpretationHypothesis, CompactIdHasher,
    ConventionCardState, FixCondition, FixObligations, HGroupState, PerspectiveDepth, PlayerSet,
    RequiredFix, active_invisibly_clued, protected_cards, unique_in_order,
};
pub use model::{
    HGroupCardInference, HGroupClueInterpretation, HGroupClueKind, HGroupConnection,
    HGroupConnectionKind, HGroupConnectionPromise, HGroupIdentityStatus, HGroupInferences,
    HGroupPhase, HGroupPlayObligation, HGroupSaveKind, HGroupSignal,
};
use outcome::{
    ActionCommitment, CluedCardSuperposition, LineOutcome, RecipientCardConsequence,
    RecipientCardDisposition,
};
use perspective::{PerspectiveProjector, ProspectiveTransition};
use plan::ConditionalPlan;
pub(crate) use plan::worlds_agree;
pub use plan::{
    ClueTouchBranch, ConditionalAlternative, DiscardRevealBranch, HiddenCardCondition,
    PerspectiveAssumption, PlanFrontier, PlanStep, PrivateHandBranch, ProjectedAction,
    ProjectedConsequences, ProjectionEvidence, ResourceSchedule, SavePrincipleViolation,
    TokenTransition,
};
use play_order::ordered_playable_cards;
use primary::{ClueInterpretationPlan, PrimaryClueInputs};
pub use projection_requirements::{
    DependencyAssessment, DependencyStatus, ProjectionRequirement, ProjectionRequirementKind,
};
#[cfg(test)]
use prospective::prospective_clue_hazard;
use prospective::{
    CompiledObserverProjection, CompiledProspectiveClue, SubjectiveReplayRequest,
    TeamConventionSnapshot, compiled_baseline_team, compiled_prospective_clue,
    projected_h_group_replay, prospective_clue_has_unsafe_connection,
    prospective_clue_marks_focus_saved, prospective_clue_primary_interpretation,
    prospective_clue_primary_kind, prospective_clue_signal_kinds, prospective_clue_view,
    prospective_play_has_unsafe_inference, prospective_play_view,
    prospective_team_clue_signal_kinds, subjective_action_context_before,
    subjective_convention_cards, subjective_playable_cards, with_prospective_analysis_cache,
};
use rule_engine::{RuleExecutionContext, apply_post_event_rules};
use rules::{HGroupRuleId, RulePhase, rule_enabled};
use strategic_value::apply_strategic_clue_values;
pub(crate) use symbolic_line::project_h_group_projection;
#[cfg(test)]
pub(crate) use symbolic_line::{choose_follow_up, project_leaf_projection};
#[cfg(test)]
use transition::FactChangeKind;
use transition::{
    ConventionTransitionDelta, ConventionTransitionResult, MaterializedCardFact, MutationDomain,
    MutationSet, RuleProposal,
};
use turn_context::{
    ActorBeliefBefore, HGroupTurnContext, HGroupTurnSnapshot, HGroupTurnView, HistoricalView,
};

use connection_planning::{
    ConnectionPlanningContext, CurrentClueTouches, PromptableBeforeClue,
    blind_reverse_finesse_is_eligible, pending_card_allows_identity, replay_identity_is_queued,
};
pub(crate) use identity::is_eventually_useful;
pub use levels::{H_GROUP_LEVELS, HGroupLevelDescriptor};
pub use move_kind::HGroupMoveKind;
use play_order::has_higher_basic_priority;
pub(crate) use replay_memo::{ReplayMemoKey, begin_analysis_replay_memo};
use replay_memo::{replay_h_group_inner, replay_memo_active, with_replay_memo};

const KNOWN_TRASH_COLLATERAL_BONUS: u16 = 80;

/// Replays the observer's history under `profile`, reading nested recipients'
/// perspectives, and resolves the interpretation hypotheses for the player
/// to act.
fn replay_h_group(deductions: &LogicalDeductions, profile: HGroupProfile) -> HGroupState {
    replay_h_group_at_depth(deductions, profile, PerspectiveDepth::NestedRecipients)
}

fn replay_h_group_at_depth(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    depth: PerspectiveDepth,
) -> HGroupState {
    with_replay_memo(|| {
        let ordinary = replay_h_group_inner(deductions, profile, depth, false);
        let current = deductions.view().current_player;
        let mut hypotheses = InterpretationHypotheses::ordinary(ordinary);
        if hypotheses.ordinary_gives_actor_a_live_connection(current) {
            return hypotheses.resolve_for_actor(current);
        }
        let empathetic = replay_h_group_inner(deductions, profile, depth, true);
        hypotheses.add(InterpretationSource::BlindReverseEmpathy, empathetic);
        hypotheses.resolve_for_actor(current)
    })
}

fn h_group_phase(view: &PlayerView, early_game: bool) -> HGroupPhase {
    h_group_phase_at(
        view.hands.len(),
        early_game,
        view.deck_size,
        view.stack_heights(),
    )
}

fn h_group_phase_at(
    player_count: usize,
    early_game: bool,
    deck_size: usize,
    stack_heights: [u8; 5],
) -> HGroupPhase {
    let score = stack_heights
        .iter()
        .map(|height| usize::from(*height))
        .sum::<usize>();
    let remaining_plays = usize::from(hanabi_core::MAX_SCORE).saturating_sub(score);
    let remaining_turns = deck_size.saturating_add(player_count);
    let pace = isize::try_from(remaining_turns).unwrap_or(isize::MAX)
        - isize::try_from(remaining_plays).unwrap_or(isize::MAX);
    if pace < isize::try_from(player_count).unwrap_or(isize::MAX) {
        HGroupPhase::EndGame
    } else if early_game {
        HGroupPhase::EarlyGame
    } else if score < 5 {
        HGroupPhase::LowScore
    } else {
        HGroupPhase::Normal
    }
}

fn push_signal(
    signals: &mut ConventionJournal,
    entry: &ObservedHistoryEntry,
    actor: PlayerId,
    target: Option<PlayerId>,
    kind: HGroupMoveKind,
    cards: Vec<CardId>,
    identity: Option<Card>,
) {
    ConventionReducer::apply(
        EffectBatch::recognized(HGroupSignal {
            turn: entry.turn,
            actor,
            target,
            kind,
            cards,
            identity,
        }),
        signals,
    );
}

fn was_clued_before(view: &PlayerView, turn: u32, card: CardId) -> bool {
    view.history.iter().take_while(|entry| entry.turn < turn).any(
        |entry| matches!(&entry.event, ObservedEvent::Clued { touched, .. } if touched.contains(&card)),
    )
}

fn was_clued_before_with(view: &PlayerView, turn: u32, card: CardId, clue: Clue) -> bool {
    view.history.iter().take_while(|entry| entry.turn < turn).any(
        |entry| matches!(&entry.event, ObservedEvent::Clued { clue: prior, touched, .. } if *prior == clue && touched.contains(&card)),
    )
}

#[cfg(test)]
mod tests;
