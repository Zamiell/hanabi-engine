//! H-Group convention inference.
//!
//! This module deliberately contains interpretations, not game rules or
//! logical clue facts. H-Group profiles are cumulative: a level-N profile
//! enables every interpretation through level N, while `max` also enables the
//! rare moves in the extras chapters of the pinned ruleset.

use hanabi_core::{CardId, Clue, ObservedEvent, PlayerView};

use crate::{HGroupProfile, LogicalDeductions};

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
mod draw_distribution;
mod duplicate_touch;
mod efficiency;
mod epistemic;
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
mod journal;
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
mod recognition;
mod replay_memo;
mod rule_effects;
mod rule_engine;
mod rules;
mod same_move;
mod strategic_value;
mod symbolic_line;
mod transition;
mod turn_context;

pub use action_preference::ActionPreference;
pub use action_schedule::{ActionWindow, TurnCommitment};
pub(crate) use decision::analyze_h_group_convention;
pub(crate) use identity::is_eventually_useful;
pub use inspect::describe_reading;
pub use model::{
    HGroupCardInference, HGroupClueInterpretation, HGroupClueKind, HGroupConnection,
    HGroupConnectionKind, HGroupConnectionPromise, HGroupIdentityStatus, HGroupInferences,
    HGroupPhase, HGroupPlayObligation, HGroupSaveKind, HGroupSignal,
};
use model::{HGroupState, PerspectiveDepth};
pub use move_kind::HGroupMoveKind;
pub(crate) use plan::worlds_agree;
pub use plan::{
    ClueTouchBranch, ConditionalAlternative, DiscardRevealBranch, HiddenCardCondition,
    PerspectiveAssumption, PlanFrontier, PlanStep, PrivateHandBranch, ProjectedAction,
    ProjectedConsequences, ProjectionEvidence, ResourceSchedule, SavePrincipleViolation,
    TokenTransition,
};
pub use projection_requirements::{
    DependencyAssessment, DependencyStatus, ProjectionRequirement, ProjectionRequirementKind,
};
#[cfg(test)]
pub(crate) use replay_memo::ReplayMemoKey;
pub(crate) use replay_memo::begin_analysis_replay_memo;
use replay_memo::{replay_h_group_inner, with_replay_memo};
pub(crate) use symbolic_line::project_h_group_projection;
#[cfg(test)]
pub(crate) use symbolic_line::{choose_follow_up, project_leaf_projection};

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
        // The ordinary and Blind Reverse Empathy readings are whole-history
        // alternatives, never merged card by card. Empathy wins only when it
        // creates the acting player's otherwise-missing obligation.
        let ordinary = replay_h_group_inner(deductions, profile, depth, false);
        let current = deductions.view().current_player;
        if ordinary.pending_connections.actor_has_active(current) {
            return ordinary;
        }
        let empathetic = replay_h_group_inner(deductions, profile, depth, true);
        if empathetic.pending_connections.actor_has_active(current) {
            empathetic
        } else {
            ordinary
        }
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
