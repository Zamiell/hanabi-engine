//! Deterministic belief-state planning: candidate admission, symbolic
//! forecasts, and the exact endgame search, from one player's observation.
mod compare;
mod discard_assignment;
mod exact;
mod follow_up;
mod majority;
mod position_value;
mod risk;
mod types;

use std::borrow::Cow;

use hanabi_core::{Action, Clue, FullState, MAX_SCORE, PlayerView};

use crate::{
    ConventionAction, ConventionAnalysis, ConventionPolicyTier, InformationSet, LogicalDeductions,
    SupportedConvention, WorldCount, assess_card,
};

#[cfg(test)]
pub(crate) use follow_up::choose_projected_follow_up;
pub(crate) use follow_up::{choose_projected_follow_up_excluding, choose_projected_follow_up_from};
pub use position_value::ProjectedPositionValue;
pub use types::{
    CandidateComparison, ComparisonAuthority, ComparisonBasis, ComparisonReason, ComparisonStage,
    EndpointComparison, ExactActionValue, ExactSearchStatus, ExposedChopCards,
    ParsePlanningObjectiveError, PlannerActionEvaluation, PlannerConfig, PlannerError,
    PlannerPhase, PlannerResult, PlanningObjective, RotationCheckpoint, SymbolicLineOutcome,
    SymbolicStopReason,
};

use compare::{
    compare_symbolic_candidates_in_view, has_unconditional_perfect_finish, retain_comparison_basis,
};
use exact::{
    exact_preflight, exact_skip_status, prove_unanimous_terminal_perfect, run_exact_search,
};

fn has_conditional_clues(analysis: &ConventionAnalysis) -> bool {
    analysis.clue_explanations.iter().any(|clue| {
        clue.validation
            .is_some_and(|checks| checks.any_unresolved())
    })
}

/// Plans from known information without random world construction.
///
/// Early and midgame positions remain symbolic: hidden cards are identity
/// domains constrained by clues, convention inferences, and remaining copy
/// counts. When world and estimated node counts fit their limits, exact
/// search enumerates identity permutations within the move-time budget. Exact
/// recursion groups worlds by the acting player's observation before choosing an action, so it
/// never conditions a decision on simulator truth that the player cannot see.
///
/// # Errors
///
/// Returns [`PlannerError`] for invalid observations, convention failures,
/// illegal transitions, or an unactionable position.
pub fn plan_move(
    information_set: &InformationSet,
    convention: SupportedConvention,
    config: PlannerConfig,
) -> Result<PlannerResult, PlannerError> {
    let control = crate::AnalysisControl::default();
    let _budget = crate::budget::Scope::enter(config.move_time_limit, &control);
    let _memo = crate::h_group::begin_analysis_replay_memo();
    crate::budget::run(|| {
        crate::budget::checkpoint();
        let analysis = convention.analyze(information_set.deductions());
        plan_move_in_scope(information_set, convention, &analysis, config, &control)
    })
    .map_err(|stop| PlannerError::Stopped(stop.reason()))?
}

/// Plans from an already compiled convention analysis. The caller has
/// entered the request's move budget ([`crate::budget::Scope`]) and replay
/// memo, which also cover the inference that produced `analysis`.
pub(crate) fn plan_move_in_scope(
    information_set: &InformationSet,
    convention: SupportedConvention,
    analysis: &ConventionAnalysis,
    config: PlannerConfig,
    control: &crate::AnalysisControl,
) -> Result<PlannerResult, PlannerError> {
    #[cfg(test)]
    let _profile = crate::test_profile::span("planner");
    let candidates = planning_candidates(analysis);
    if candidates.is_empty() {
        return Err(PlannerError::NoCandidateActions);
    }
    let mut progress = PlanningProgress {
        evaluations: candidates
            .iter()
            .copied()
            .map(|action| {
                with_same_move_preferences(
                    symbolic_evaluation(information_set.deductions(), action),
                    analysis,
                )
            })
            .collect(),
        count: None,
        exact_nodes: 0,
        exact_status: ExactSearchStatus::TimeLimit,
    };
    let request = PlanningRequest {
        information_set,
        convention,
        analysis,
        config,
        control,
        candidates: candidates.len(),
        conditional_clues: has_conditional_clues(analysis),
    };
    match crate::budget::run(|| plan_move_inner(&request, &mut progress)) {
        Ok(result) => result,
        Err(crate::budget::Stop::MoveDeadline) => {
            #[cfg(test)]
            crate::budget::assert_explicit_test_limit(config.move_time_limit);
            progress.fallback(analysis.preferred_action, information_set.view())
        }
        Err(stop) => Err(PlannerError::Stopped(stop.reason())),
    }
}

/// One root planning request, with the facts every phase shares.
struct PlanningRequest<'a> {
    information_set: &'a InformationSet,
    convention: SupportedConvention,
    analysis: &'a ConventionAnalysis,
    config: PlannerConfig,
    control: &'a crate::AnalysisControl,
    /// The number of [`planning_candidates`].
    candidates: usize,
    /// See [`has_conditional_clues`].
    conditional_clues: bool,
}

struct PlanningProgress {
    evaluations: Vec<PlannerActionEvaluation>,
    count: Option<WorldCount>,
    exact_nodes: u64,
    exact_status: ExactSearchStatus,
}
impl PlanningProgress {
    /// A completed exact decision for the root candidate at `best`.
    fn exact_result(
        &mut self,
        best: usize,
        world_count: WorldCount,
        exact_nodes: u64,
        exact_status: ExactSearchStatus,
    ) -> PlannerResult {
        PlannerResult {
            budget_exhausted: false,
            best_action: self.evaluations[best].action,
            phase: PlannerPhase::Exact,
            world_count,
            exact_nodes,
            exact_status,
            root_actions: std::mem::take(&mut self.evaluations),
            comparisons: Vec::new(),
        }
    }

    fn fallback(
        mut self,
        preferred: Option<Action>,
        source: &PlayerView,
    ) -> Result<PlannerResult, PlannerError> {
        // A contradictory belief must never become an admitted fallback merely
        // because its enumeration timed out before finding any world.
        let count = self
            .count
            .ok_or(PlannerError::Stopped(crate::AnalysisStopped::Deadline))?;
        let completed = self
            .evaluations
            .iter()
            .filter(|candidate| candidate.projection_evaluated)
            .cloned()
            .collect::<Vec<_>>();
        let (best, comparisons) =
            compare_symbolic_candidates_in_view(&completed, preferred, source);
        let best_action = best
            .map(|index| completed[index].action)
            .or_else(|| {
                preferred.filter(|action| {
                    self.evaluations
                        .iter()
                        .any(|candidate| candidate.action == *action)
                })
            })
            .or_else(|| {
                self.evaluations
                    .iter()
                    .max_by_key(|candidate| candidate.preference)
                    .map(|candidate| candidate.action)
            })
            .ok_or(PlannerError::NoCandidateActions)?;
        for candidate in &mut self.evaluations {
            candidate.exact = None;
        }
        Ok(PlannerResult {
            best_action,
            budget_exhausted: true,
            phase: PlannerPhase::Symbolic,
            world_count: count,
            exact_nodes: self.exact_nodes,
            exact_status: self.exact_status,
            root_actions: self.evaluations,
            comparisons,
        })
    }
}

fn plan_move_inner(
    request: &PlanningRequest<'_>,
    progress: &mut PlanningProgress,
) -> Result<PlannerResult, PlannerError> {
    let PlanningRequest {
        information_set,
        convention,
        analysis,
        config,
        control,
        candidates,
        conditional_clues,
    } = *request;
    control.checkpoint().map_err(PlannerError::Stopped)?;
    let objective = config.objective;
    let deductions = information_set.deductions();
    let preferred = analysis.preferred_action;
    let count = request.count_worlds(progress)?;
    let counted_worlds = count.worlds();
    // Enumerated at most once, by whichever exact phase needs them first.
    let mut worlds = None;

    if count.is_exact()
        && !conditional_clues
        && counted_worlds > 0
        && objective == PlanningObjective::PerfectScore
        && information_set
            .view()
            .play_stacks
            .iter()
            .map(Vec::len)
            .sum::<usize>()
            == usize::from(MAX_SCORE) - 1
    {
        let proof = prove_unanimous_terminal_perfect(
            request.worlds(&mut worlds, counted_worlds)?,
            &mut progress.evaluations,
            preferred,
        )
        .map_err(PlannerError::Rule)?;
        control.checkpoint().map_err(PlannerError::Stopped)?;
        if let Some((best_index, tested_actions)) = proof {
            return Ok(progress.exact_result(
                best_index,
                count,
                tested_actions,
                ExactSearchStatus::TerminalProof,
            ));
        }
    }
    // With one admissible action, searching its continuations cannot change
    // the choice. Still validate current beliefs and retain terminal proofs
    // above; only omit the otherwise unnecessary exhaustive continuation.
    let full_exact_search = candidates > 1
        && !conditional_clues
        && count.is_exact()
        && counted_worlds > 0
        && exact_preflight(
            information_set.view(),
            counted_worlds,
            candidates,
            config.exact_node_limit,
        );
    let mut exact_nodes = 0;
    let mut exact_status = exact_skip_status(count, conditional_clues, candidates);
    progress.exact_status = exact_status;
    if full_exact_search {
        progress.exact_status = ExactSearchStatus::TimeLimit;
        let (best, nodes, status) = run_exact_search(
            request.worlds(&mut worlds, counted_worlds)?,
            convention,
            config,
            preferred,
            &mut progress.evaluations,
            control,
        )?;
        exact_nodes = nodes;
        exact_status = status;
        progress.exact_status = status;
        progress.exact_nodes = nodes;
        if let Some(index) = best {
            return Ok(progress.exact_result(index, count, exact_nodes, exact_status));
        }
    }

    // The admitted policy move is the initial incumbent. Complete it first.
    project_symbolic_roots(
        deductions,
        convention,
        &mut progress.evaluations,
        preferred,
        control,
    )?;
    symbolic_result(
        deductions.view(),
        std::mem::take(&mut progress.evaluations),
        preferred,
        count,
        exact_nodes,
        exact_status,
    )
}

impl PlanningRequest<'_> {
    /// Checks that the belief admits a world, then counts its worlds up to
    /// the exact-search limit. `progress` records each count as it is
    /// established, for a deadline fallback.
    fn count_worlds(&self, progress: &mut PlanningProgress) -> Result<WorldCount, PlannerError> {
        let belief = &self.analysis.belief_constraints;
        let exists = self
            .information_set
            .world_count_with_control(belief, 0, self.control)
            .map_err(PlannerError::Stopped)?;
        if exists == WorldCount::Exact(0) {
            return Err(PlannerError::ConventionBeliefConflict);
        }
        progress.count = Some(exists);
        let count = self
            .information_set
            .world_count_with_control(belief, self.config.exact_world_limit, self.control)
            .map_err(PlannerError::Stopped)?;
        progress.count = Some(count);
        if count == WorldCount::Exact(0) {
            return Err(PlannerError::ConventionBeliefConflict);
        }
        Ok(count)
    }

    /// The belief's complete worlds, enumerated on first use after the
    /// bounded count found `counted_worlds` of them.
    fn worlds<'w>(
        &self,
        worlds: &'w mut Option<Vec<FullState>>,
        counted_worlds: u64,
    ) -> Result<&'w [FullState], PlannerError> {
        if worlds.is_none() {
            *worlds = Some(
                self.information_set
                    .collect_worlds_after_count(
                        &self.analysis.belief_constraints,
                        usize::try_from(counted_worlds).unwrap_or(usize::MAX),
                        self.control,
                    )
                    .map_err(PlannerError::EnumerateWorlds)?,
            );
        }
        Ok(worlds.as_deref().unwrap_or_default())
    }
}

/// The most actions a root candidate's symbolic forecast projects.
const ROOT_PROJECTION_ACTIONS: u8 = 32;

fn project_symbolic_roots(
    deductions: &LogicalDeductions,
    convention: SupportedConvention,
    evaluations: &mut [PlannerActionEvaluation],
    preferred: Option<Action>,
    control: &crate::AnalysisControl,
) -> Result<(), PlannerError> {
    // Project the incumbent first without changing the final comparator's
    // stable candidate order or skipping any alternatives when time permits.
    // Then the few plays and discards, before the many clues: when every
    // clue is an interchangeable Burn, the budget must not run out before
    // the actor's own discard has a forecast to compare.
    let mut order = (0..evaluations.len()).collect::<Vec<_>>();
    order.sort_by_key(|index| {
        let action = evaluations[*index].action;
        (
            Some(action) != preferred,
            matches!(action, Action::Clue { .. }),
        )
    });
    for index in order {
        let evaluation = &mut evaluations[index];
        control.checkpoint().map_err(PlannerError::Stopped)?;
        (evaluation.symbolic_line, evaluation.projection) = convention
            .project_symbolic_projection(
                deductions.view(),
                evaluation.action,
                ROOT_PROJECTION_ACTIONS,
                control,
            )
            .map_err(PlannerError::Stopped)?;
        evaluation.projection_evaluated = true;
    }
    control.checkpoint().map_err(PlannerError::Stopped)
}

fn symbolic_result(
    source: &PlayerView,
    evaluations: Vec<PlannerActionEvaluation>,
    preferred: Option<Action>,
    world_count: WorldCount,
    exact_nodes: u64,
    exact_status: ExactSearchStatus,
) -> Result<PlannerResult, PlannerError> {
    let (best_index, comparisons) =
        compare_symbolic_candidates_in_view(&evaluations, preferred, source);
    let best_index = best_index.ok_or(PlannerError::NoCandidateActions)?;
    Ok(PlannerResult {
        budget_exhausted: false,
        best_action: evaluations[best_index].action,
        phase: PlannerPhase::Symbolic,
        world_count,
        exact_nodes,
        exact_status,
        root_actions: evaluations,
        comparisons,
    })
}

/// Applies convention-forced continuations identically at the root and at
/// every exact observation group. Borrowing the normal action list avoids an
/// allocation on the common path.
fn planning_candidates(analysis: &ConventionAnalysis) -> Cow<'_, [ConventionAction]> {
    analysis.forced_action.map_or_else(
        || Cow::Borrowed(analysis.actions.as_slice()),
        |forced| {
            Cow::Owned(vec![
                analysis
                    .actions
                    .iter()
                    .find(|candidate| candidate.action == forced)
                    .copied()
                    .unwrap_or(ConventionAction {
                        action: forced,
                        preference: crate::ActionPreference::new(0, false)
                            .with_policy_tier(ConventionPolicyTier::Required),
                        reason: crate::ConventionActionReason::Fallback,
                    }),
            ])
        },
    )
}

fn symbolic_evaluation(
    deductions: &LogicalDeductions,
    convention_action: ConventionAction,
) -> PlannerActionEvaluation {
    let action = convention_action.action;
    let view = deductions.view();
    let assessment = match action {
        Action::Play(card) | Action::Discard(card) => assess_card(deductions, card),
        Action::Clue { .. } => None,
    };
    let touch = match action {
        Action::Clue { target, clue } => clue_effects(view, target.index(), clue),
        Action::Play(_) | Action::Discard(_) => ClueTouchSummary::default(),
    };
    PlannerActionEvaluation {
        projection_evaluated: false,
        action,
        preference: convention_action.preference,
        certainly_playable: assessment.is_some_and(|value| value.certainly_playable),
        certainly_useless: assessment.is_some_and(|value| value.certainly_useless),
        draws_card: view.deck_size > 0 && matches!(action, Action::Play(_) | Action::Discard(_)),
        newly_touched: touch.newly_touched,
        immediately_playable_touched: touch.immediately_playable,
        critical_touched: touch.critical,
        oldest_card_touched: touch.oldest,
        symbolic_line: SymbolicLineOutcome::default(),
        projection: crate::ProjectionEvidence::default(),
        exact: None,
        outranks_same_move: Vec::new(),
        chop_moves_bottom_deck_risk: false,
    }
}

fn with_same_move_preferences(
    mut evaluation: PlannerActionEvaluation,
    analysis: &ConventionAnalysis,
) -> PlannerActionEvaluation {
    evaluation.outranks_same_move = analysis
        .same_move_preferences
        .iter()
        .filter(|(better, _)| *better == evaluation.action)
        .map(|(_, worse)| *worse)
        .collect();
    evaluation.chop_moves_bottom_deck_risk =
        analysis.bottom_deck_chop_moves.contains(&evaluation.action);
    evaluation
}

/// The visible cards a clue touches in its target's hand.
#[derive(Clone, Copy, Default)]
struct ClueTouchSummary {
    /// Touched cards without an earlier positive clue of this kind.
    newly_touched: u8,
    immediately_playable: u8,
    critical: u8,
    /// Whether the clue touches the target's oldest card.
    oldest: bool,
}

fn clue_effects(view: &PlayerView, target: usize, clue: Clue) -> ClueTouchSummary {
    let mut summary = ClueTouchSummary::default();
    let Some(hand) = view.hands.get(target) else {
        return summary;
    };
    let oldest = hand.first().map(|card| card.id);
    let stack_heights = view.stack_heights();
    for card in hand {
        let Some(identity) = card.identity.filter(|identity| clue.matches(*identity)) else {
            continue;
        };
        summary.newly_touched += u8::from(!card.clues.has_positive_clue(clue));
        summary.immediately_playable +=
            u8::from(identity.rank.number() == stack_heights[identity.suit.index()] + 1);
        summary.critical += u8::from(is_publicly_critical(view, identity));
        summary.oldest |= oldest == Some(card.id);
    }
    summary
}

fn is_publicly_critical(view: &PlayerView, identity: hanabi_core::Card) -> bool {
    if view.play_stacks[identity.suit.index()].len() >= usize::from(identity.rank.number()) {
        return false;
    }
    view.is_last_copy(identity)
}

#[cfg(test)]
mod tests;
