//! The forecast's chooser for a modeled player's follow-up move.

use hanabi_core::{Action, PlayerView};

use crate::{LogicalDeductions, SupportedConvention};

use super::{
    compare::{compare_symbolic_candidates_in_view, has_unconditional_perfect_finish},
    majority, planning_candidates, symbolic_evaluation, with_same_move_preferences,
};

/// One bounded strategic choice inside a forecast. Uses the same candidate
/// admission and endpoint comparator as the root; its leaf policy does not
/// recursively invoke this chooser.
#[cfg(test)]
pub(crate) fn choose_projected_follow_up(
    deductions: &LogicalDeductions,
    profile: crate::HGroupProfile,
    control: &crate::AnalysisControl,
) -> Result<Option<Action>, crate::AnalysisStopped> {
    choose_projected_follow_up_from(deductions.view(), deductions, profile, control)
}

/// Preserve the original observer separately from the modeled actor. The
/// optional majority response is a conditional forecast choice, not a change
/// to admission, card knowledge, or exact-search outcomes.
pub(crate) fn choose_projected_follow_up_from(
    source: &PlayerView,
    deductions: &LogicalDeductions,
    profile: crate::HGroupProfile,
    control: &crate::AnalysisControl,
) -> Result<Option<Action>, crate::AnalysisStopped> {
    choose_projected_follow_up_excluding(source, deductions, profile, control, &[])
}

/// As [`choose_projected_follow_up_from`], without the `excluded` actions: a
/// forecast drops a teammate's clue it cannot evaluate, because the response
/// runs through cards the forecaster cannot see, and takes their next choice.
pub(crate) fn choose_projected_follow_up_excluding(
    source: &PlayerView,
    deductions: &LogicalDeductions,
    profile: crate::HGroupProfile,
    control: &crate::AnalysisControl,
    excluded: &[Action],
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
        (evaluation.symbolic_line, evaluation.projection) =
            crate::h_group::symbolic_line::project_leaf_projection(
                deductions.view(),
                profile,
                candidate.action,
                control,
            )?;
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
