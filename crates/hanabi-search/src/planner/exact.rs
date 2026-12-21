//! Exact endgame search over every convention-consistent identity world.
//! Worlds are grouped by the acting player's observation before an action
//! is chosen, so no decision depends on cards that player cannot see.

use core::cmp::Ordering;
use std::collections::HashMap;

use hanabi_core::{Action, FullState, GameStatus, MAX_SCORE, PlayerView, RuleError};

use crate::{
    ConventionAnalysis, InformationSetError, LogicalDeductions, SupportedConvention, WorldCount,
};

use super::{
    planning_candidates,
    types::{
        ExactActionValue, ExactSearchStatus, PlannerActionEvaluation, PlannerConfig, PlannerError,
        PlanningObjective,
    },
};

/// Highest score still reachable after accounting for exhausted identities.
#[must_use]
pub(super) fn score_ceiling(state: &FullState) -> u8 {
    state.max_reachable_ranks().iter().sum()
}

pub(super) fn exact_skip_status(
    count: WorldCount,
    conditional_clues: bool,
    candidates: usize,
) -> ExactSearchStatus {
    if !count.is_exact() {
        ExactSearchStatus::WorldLimit
    } else if conditional_clues {
        ExactSearchStatus::ConditionalAdmission
    } else if candidates == 1 {
        ExactSearchStatus::SingleCandidate
    } else {
        ExactSearchStatus::PreflightLimit
    }
}

pub(super) fn run_exact_search(
    worlds: &[FullState],
    convention: SupportedConvention,
    config: PlannerConfig,
    preferred: Option<Action>,
    evaluations: &mut [PlannerActionEvaluation],
    control: &crate::AnalysisControl,
) -> Result<(Option<usize>, u64, ExactSearchStatus), PlannerError> {
    #[cfg(test)]
    let _profile = crate::test_profile::span("exact_search");
    let mut budget = ExactBudget {
        used: 0,
        limit: config.exact_node_limit,
        control,
    };
    let searched = crate::budget::run(|| {
        evaluate_exact_root(
            worlds,
            convention,
            config.objective,
            evaluations,
            preferred,
            &mut budget,
        )
    });
    let searched = match searched {
        Ok(result) => result,
        Err(crate::budget::Stop::MoveDeadline) => {
            return Ok((None, budget.used, ExactSearchStatus::TimeLimit));
        }
        Err(crate::budget::Stop::Request(reason)) => return Err(PlannerError::Stopped(reason)),
    };
    let status = match searched {
        Ok((values, proven)) => {
            for (evaluation, value) in evaluations.iter_mut().zip(values) {
                evaluation.exact = value;
            }
            let best = proven
                .or_else(|| best_exact_index(evaluations, config.objective, preferred))
                .ok_or(PlannerError::NoCandidateActions)?;
            return Ok((Some(best), budget.used, ExactSearchStatus::Completed));
        }
        Err(abort) => abort.limit_status()?,
    };
    Ok((None, budget.used, status))
}

/// The branching factor assumed at every exact-search node, at least. A
/// forced root can reveal several legal continuations. Eight is a
/// conservative floor without forbidding every tractable final-round solve.
pub(super) const MIN_EXACT_BRANCHING: usize = 8;

pub(super) fn exact_preflight(
    view: &PlayerView,
    worlds: u64,
    root_actions: usize,
    node_limit: u64,
) -> bool {
    let remaining_turns = view.final_turns_remaining.map_or_else(
        || view.hands.len().saturating_add(view.deck_size),
        usize::from,
    );
    let branching = u64::try_from(root_actions.max(MIN_EXACT_BRANCHING)).unwrap_or(u64::MAX);
    let mut estimate = worlds;
    let mut frontier = worlds;
    for _ in 0..remaining_turns {
        frontier = frontier.saturating_mul(branching);
        estimate = estimate.saturating_add(frontier);
        if estimate > node_limit {
            return false;
        }
    }
    true
}

/// Finds a root play that ends every convention-consistent world at 25.
///
/// A unanimous perfect terminal result is globally maximal under the
/// perfect-score objective. Non-play actions cannot immediately increase a
/// score of 24, so only admitted plays need to be checked. Among multiple
/// proofs, ordinary convention ordering remains the deterministic tie-break.
pub(super) fn prove_unanimous_terminal_perfect(
    worlds: &[FullState],
    evaluations: &mut [PlannerActionEvaluation],
    preferred: Option<Action>,
) -> Result<Option<(usize, u64)>, RuleError> {
    let mut tested_actions = 0_u64;
    let mut best = None;
    for (index, evaluation) in evaluations.iter_mut().enumerate() {
        if !matches!(evaluation.action, Action::Play(_)) {
            continue;
        }
        tested_actions += 1;
        let mut value = ExactActionValue::default();
        let mut unanimous = true;
        for world in worlds {
            crate::budget::checkpoint();
            let mut advanced = world.clone();
            advanced.apply(evaluation.action)?;
            if advanced.final_score() != Some(MAX_SCORE) {
                unanimous = false;
                break;
            }
            value.add(terminal_value(&advanced));
        }
        if !unanimous {
            continue;
        }
        evaluation.exact = Some(value);
        let key = tie_key(evaluation.preference, evaluation.action, preferred, index);
        if best.is_none_or(|(_, current)| key > current) {
            best = Some((index, key));
        }
    }
    Ok(best.map(|(index, _)| (index, tested_actions)))
}

pub(super) fn best_exact_index(
    evaluations: &[PlannerActionEvaluation],
    objective: PlanningObjective,
    preferred: Option<Action>,
) -> Option<usize> {
    evaluations
        .iter()
        .enumerate()
        .max_by(|(left_index, left), (right_index, right)| {
            let exact = left
                .exact
                .expect("exact selection follows a complete root solve")
                .compare(
                    right
                        .exact
                        .expect("exact selection follows a complete root solve"),
                    objective,
                );
            exact.then_with(|| {
                tie_key(left.preference, left.action, preferred, *left_index).cmp(&tie_key(
                    right.preference,
                    right.action,
                    preferred,
                    *right_index,
                ))
            })
        })
        .map(|(index, _)| index)
}

pub(super) type ExactRootValues = (Vec<Option<ExactActionValue>>, Option<usize>);

pub(super) fn evaluate_exact_root(
    worlds: &[FullState],
    convention: SupportedConvention,
    objective: PlanningObjective,
    candidates: &[PlannerActionEvaluation],
    preferred: Option<Action>,
    budget: &mut ExactBudget,
) -> Result<ExactRootValues, ExactAbort> {
    let mut values = vec![None; candidates.len()];
    let upper = exact_value_upper_bound(worlds);
    let mut ordered = candidates.iter().enumerate().collect::<Vec<_>>();
    ordered.sort_by_key(|(index, candidate)| {
        core::cmp::Reverse(tie_key(
            candidate.preference,
            candidate.action,
            preferred,
            *index,
        ))
    });
    // Exact branches repeatedly converge on the same public observation.
    // Convention interpretation is a pure function of that observation, so
    // compile it once for the whole solve instead of replaying H-Group history
    // independently in every identity world and branch.
    let mut analysis_cache = ConventionAnalysisCache::default();
    for (index, candidate) in ordered {
        budget.consume()?;
        let value = solve_partitioned(
            advance_worlds(worlds, candidate.action)?,
            convention,
            objective,
            budget,
            &mut analysis_cache,
            1,
        )?;
        values[index] = Some(value);
        if value.compare(upper, objective) == Ordering::Equal {
            return Ok((values, Some(index)));
        }
    }
    Ok((values, None))
}

/// Every world after `action`.
pub(super) fn advance_worlds(
    worlds: &[FullState],
    action: Action,
) -> Result<Vec<FullState>, RuleError> {
    worlds
        .iter()
        .map(|world| {
            let mut state = world.clone();
            state.apply(action)?;
            Ok(state)
        })
        .collect()
}

/// Orders equally valued exact candidates: the convention's preference
/// (which compares its policy tier first), then its preferred action, then
/// the earlier candidate. Greater is better.
pub(super) fn tie_key(
    preference: crate::ActionPreference,
    action: Action,
    preferred: Option<Action>,
    index: usize,
) -> (crate::ActionPreference, bool, core::cmp::Reverse<usize>) {
    (
        preference,
        preferred == Some(action),
        core::cmp::Reverse(index),
    )
}

/// The deepest exact-search recursion, in actions after the root.
pub(super) const MAX_EXACT_DEPTH: u16 = 512;

pub(super) fn solve_partitioned(
    worlds: Vec<FullState>,
    convention: SupportedConvention,
    objective: PlanningObjective,
    budget: &mut ExactBudget,
    analysis_cache: &mut ConventionAnalysisCache,
    depth: u16,
) -> Result<ExactActionValue, ExactAbort> {
    if depth > MAX_EXACT_DEPTH {
        return Err(ExactAbort::DepthExceeded);
    }
    let mut terminal = ExactActionValue::default();
    let mut groups: Vec<(PlayerView, Vec<FullState>)> = Vec::new();
    let mut group_indices: HashMap<PlayerView, usize> = HashMap::new();
    for world in worlds {
        if world.is_terminal() {
            terminal.add(terminal_value(&world));
            continue;
        }
        let view = world
            .view_for(world.current_player())
            .ok_or(ExactAbort::InvalidCurrentPlayer)?;
        if let Some(index) = group_indices.get(&view).copied() {
            groups[index].1.push(world);
        } else {
            group_indices.insert(view.clone(), groups.len());
            groups.push((view, vec![world]));
        }
    }
    for (view, group) in groups {
        terminal.add(solve_observation_group(
            view,
            &group,
            convention,
            objective,
            budget,
            analysis_cache,
            depth,
        )?);
    }
    Ok(terminal)
}

pub(super) fn solve_observation_group(
    view: PlayerView,
    worlds: &[FullState],
    convention: SupportedConvention,
    objective: PlanningObjective,
    budget: &mut ExactBudget,
    analysis_cache: &mut ConventionAnalysisCache,
    depth: u16,
) -> Result<ExactActionValue, ExactAbort> {
    if let Some(value) = equivalent_terminal_actions(&view, worlds, objective)? {
        return Ok(value);
    }
    budget.control.checkpoint()?;
    let analysis = analysis_cache.compile(view, convention)?;
    budget.control.checkpoint()?;
    let preferred = analysis.preferred_action;
    let candidates = planning_candidates(&analysis);
    if candidates.is_empty() {
        return Err(ExactAbort::NoCandidateActions);
    }

    // No continuation can recover a lost stack or score above its current
    // ceiling. Visit tie-break-preferred actions first, so reaching this bound
    // proves that remaining candidates cannot improve either value or ties.
    let upper_bound = exact_value_upper_bound(worlds);
    let mut ordered = candidates.iter().copied().enumerate().collect::<Vec<_>>();
    ordered.sort_by_key(|(index, candidate)| {
        core::cmp::Reverse(tie_key(
            candidate.preference,
            candidate.action,
            preferred,
            *index,
        ))
    });
    let mut best: Option<(ExactActionValue, _)> = None;
    for (index, candidate) in ordered {
        let action = candidate.action;
        budget.consume()?;
        let value = solve_partitioned(
            advance_worlds(worlds, action)?,
            convention,
            objective,
            budget,
            analysis_cache,
            depth + 1,
        )?;
        let key = tie_key(candidate.preference, action, preferred, index);
        let replace = best.as_ref().is_none_or(|(current, current_key)| {
            value
                .compare(*current, objective)
                .then_with(|| key.cmp(current_key))
                == Ordering::Greater
        });
        if replace {
            best = Some((value, key));
        }
        if value.compare(upper_bound, objective) == Ordering::Equal {
            break;
        }
    }
    best.map(|(value, _)| value)
        .ok_or(ExactAbort::NoCandidateActions)
}

/// Avoid convention compilation only when every rules-legal action ends every
/// world with the same utility. Any convention-admissible subset must then have
/// that value too; this does not relax the root player's convention constraints.
pub(super) fn equivalent_terminal_actions(
    view: &PlayerView,
    worlds: &[FullState],
    objective: PlanningObjective,
) -> Result<Option<ExactActionValue>, ExactAbort> {
    if view.final_turns_remaining != Some(1) {
        return Ok(None);
    }
    let mut common: Option<ExactActionValue> = None;
    for action in view.legal_actions() {
        let mut value = ExactActionValue::default();
        for world in worlds {
            let mut advanced = world.clone();
            advanced.apply(action)?;
            if !advanced.is_terminal() {
                return Ok(None);
            }
            value.add(terminal_value(&advanced));
        }
        if common.is_some_and(|previous| value.compare(previous, objective) != Ordering::Equal) {
            return Ok(None);
        }
        common = Some(value);
    }
    Ok(common)
}

/// Optimistic final-round score with omniscient players and free passes.
/// Each remaining player acts at most once and there are no further draws.
/// This is only an upper bound: actual decisions still share observations
/// across worlds and must obey their convention constraints.
pub(super) fn exact_value_upper_bound(worlds: &[FullState]) -> ExactActionValue {
    let mut bound = ExactActionValue::default();
    for world in worlds {
        let ceiling = u64::from(score_ceiling(world));
        let reachable = final_round_score_bound(world).map_or(ceiling, |value| ceiling.min(value));
        bound.worlds += 1;
        bound.perfect_worlds += u64::from(reachable == u64::from(MAX_SCORE));
        bound.score_sum += reachable;
        bound.score_ceiling_sum += ceiling;
    }
    bound
}

pub(super) fn final_round_score_bound(world: &FullState) -> Option<u64> {
    let remaining = world.final_turns_remaining()?;
    let heights = world.stack_heights();
    Some(
        u64::from(world.score())
            + u64::from(final_round_max_plays(
                world,
                heights,
                world.current_player().index(),
                remaining,
            )),
    )
}

pub(super) fn final_round_max_plays(
    world: &FullState,
    heights: [u8; 5],
    actor: usize,
    remaining: u8,
) -> u8 {
    if remaining == 0 {
        return 0;
    }
    let next = (actor + 1) % world.hands().len();
    let mut best = final_round_max_plays(world, heights, next, remaining - 1);
    for card in &world.hands()[actor] {
        let identity = world.card(*card).expect("world hand card");
        if identity.rank.number() == heights[identity.suit.index()] + 1 {
            let mut advanced = heights;
            advanced[identity.suit.index()] += 1;
            best = best.max(1 + final_round_max_plays(world, advanced, next, remaining - 1));
        }
    }
    best
}

/// Per-solve cache for the pure observer-relative convention compiler.
/// Keeping this local to one exact search avoids global mutable state while
/// allowing identity-world branches with the same observation to share the
/// expensive history reduction.
#[derive(Default)]
pub(super) struct ConventionAnalysisCache {
    pub(super) entries: HashMap<PlayerView, std::rc::Rc<ConventionAnalysis>>,
    #[cfg(test)]
    pub(super) compilations: usize,
}

impl ConventionAnalysisCache {
    pub(super) fn compile(
        &mut self,
        view: PlayerView,
        convention: SupportedConvention,
    ) -> Result<std::rc::Rc<ConventionAnalysis>, ExactAbort> {
        if let Some(cached) = self.entries.get(&view) {
            return Ok(cached.clone());
        }
        let deductions = LogicalDeductions::new(view.clone())?;
        let compiled = std::rc::Rc::new(convention.analyze(&deductions));
        self.entries.insert(view, compiled.clone());
        #[cfg(test)]
        {
            self.compilations += 1;
        }
        Ok(compiled)
    }
}

pub(super) fn terminal_value(state: &FullState) -> ExactActionValue {
    let score = state
        .final_score()
        .expect("terminal states have an official score");
    ExactActionValue {
        worlds: 1,
        perfect_worlds: u64::from(score == MAX_SCORE),
        score_sum: u64::from(score),
        strikeout_worlds: u64::from(matches!(
            state.status(),
            GameStatus::Finished(hanabi_core::EndReason::TooManyStrikes)
        )),
        score_ceiling_sum: u64::from(score_ceiling(state)),
    }
}

pub(super) struct ExactBudget<'a> {
    used: u64,
    limit: u64,
    control: &'a crate::AnalysisControl,
}

impl ExactBudget<'_> {
    pub(super) fn consume(&mut self) -> Result<(), ExactAbort> {
        self.control.checkpoint()?;
        if self.used >= self.limit {
            return Err(ExactAbort::BudgetExceeded);
        }
        self.used += 1;
        Ok(())
    }
}

#[derive(Debug)]
pub(super) enum ExactAbort {
    Stopped(crate::AnalysisStopped),
    BudgetExceeded,
    DepthExceeded,
    InvalidCurrentPlayer,
    NoCandidateActions,
    InformationSet(InformationSetError),
    Rule(RuleError),
}

impl ExactAbort {
    /// The status of a search abandoned at a node or depth limit; any other
    /// abort fails the whole request.
    pub(super) fn limit_status(self) -> Result<ExactSearchStatus, PlannerError> {
        match self {
            Self::BudgetExceeded => Ok(ExactSearchStatus::NodeLimit),
            Self::DepthExceeded => Ok(ExactSearchStatus::DepthLimit),
            Self::InvalidCurrentPlayer | Self::NoCandidateActions => {
                Err(PlannerError::NoCandidateActions)
            }
            Self::InformationSet(error) => Err(PlannerError::InformationSet(error)),
            Self::Rule(error) => Err(PlannerError::Rule(error)),
            Self::Stopped(error) => Err(PlannerError::Stopped(error)),
        }
    }
}

impl From<crate::AnalysisStopped> for ExactAbort {
    fn from(error: crate::AnalysisStopped) -> Self {
        Self::Stopped(error)
    }
}

impl From<RuleError> for ExactAbort {
    fn from(error: RuleError) -> Self {
        Self::Rule(error)
    }
}

impl From<InformationSetError> for ExactAbort {
    fn from(error: InformationSetError) -> Self {
        Self::InformationSet(error)
    }
}
