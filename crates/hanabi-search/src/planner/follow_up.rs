//! The forecast's chooser for a modeled player's follow-up move.

use hanabi_core::{Action, PlayerView};

use crate::{LogicalDeductions, SupportedConvention};

use super::{
    compare::{compare_symbolic_candidates_in_view, has_unconditional_perfect_finish},
    majority, planning_candidates, symbolic_evaluation, with_same_move_preferences,
};

/// One bounded strategic choice inside a forecast. Uses the same candidate
/// admission and endpoint comparator as the root; `project_leaf` forecasts
/// each candidate with a leaf policy that does not recursively invoke this
/// chooser. The H-Group caller (`h_group::choose_follow_up`) supplies it, so
/// the planner does not depend on the forecast that calls it.
///
/// `source` is the original observer, kept separate from the modeled actor.
/// The optional majority response is a conditional forecast choice, not a
/// change to admission, card knowledge, or exact-search outcomes. A forecast
/// drops the `excluded` actions (a teammate's clue it cannot evaluate,
/// because the response runs through cards the forecaster cannot see) and
/// takes the actor's next choice.
pub(crate) fn choose_forecast_action(
    source: &PlayerView,
    deductions: &LogicalDeductions,
    profile: crate::HGroupProfile,
    control: &crate::AnalysisControl,
    excluded: &[Action],
    mut project_leaf: impl FnMut(
        Action,
    ) -> Result<
        (crate::SymbolicLineOutcome, crate::ProjectionEvidence),
        crate::AnalysisStopped,
    >,
) -> Result<Option<Action>, crate::AnalysisStopped> {
    let convention = SupportedConvention::HGroup(profile);
    let analysis = convention.analyze(deductions);
    let mut candidates = planning_candidates(&analysis).into_owned();
    candidates.retain(|candidate| !excluded.contains(&candidate.action));
    if candidates.is_empty() {
        return Ok(None);
    }
    // Try the ordinary preferred move first. A certified perfect finish
    // below reaches the score ceiling without branching or assumptions.
    candidates.sort_by_key(|candidate| Some(candidate.action) != analysis.preferred_action);
    if candidates.len() == 1 {
        crate::diagnostics::record(
            deductions.view(),
            &analysis,
            &[],
            &[],
            Some(candidates[0].action),
        );
        return Ok(Some(candidates[0].action));
    }
    let mut evaluations = Vec::with_capacity(candidates.len());
    for candidate in candidates.iter().copied() {
        control.checkpoint()?;
        let mut evaluation =
            with_same_move_preferences(symbolic_evaluation(deductions, candidate), &analysis);
        (evaluation.symbolic_line, evaluation.projection) = project_leaf(candidate.action)?;
        evaluation.projection_evaluated = true;
        let perfect = has_unconditional_perfect_finish(&evaluation);
        evaluations.push(evaluation);
        if perfect {
            // No alternative can improve on an unconditional, funded 25
            // without strikes. In particular, do not recursively expand
            // every interchangeable Burn after all useful cards are clued.
            crate::diagnostics::record(
                deductions.view(),
                &analysis,
                &evaluations,
                &[],
                Some(candidate.action),
            );
            return Ok(Some(candidate.action));
        }
    }
    let (mut best, mut comparisons) =
        compare_symbolic_candidates_in_view(&evaluations, analysis.preferred_action, source);
    if let Some(index) = best
        && let Some(majority) = majority::choose(
            source,
            deductions.view(),
            profile,
            &evaluations,
            index,
            &mut comparisons,
            control,
        )?
    {
        best = Some(majority);
    }
    let selected = best.map(|index| evaluations[index].action);
    crate::diagnostics::record(
        deductions.view(),
        &analysis,
        &evaluations,
        &comparisons,
        selected,
    );
    Ok(selected)
}
