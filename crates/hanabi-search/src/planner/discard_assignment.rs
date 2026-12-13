//! Who should discard when the forecasts otherwise agree. The player holding
//! the fewest useful cards discards, so that everyone still has something to
//! do in the final round (user review of p4v0s1 #34, 2026-12-13).
use super::{ComparisonBasis, ComparisonReason, EndpointComparison, PlannerActionEvaluation};
use hanabi_core::{Action, PlayerView};

/// Prefers the line whose discards fall on the players holding fewer useful
/// cards. Applies only when both lines reach the same score, clue tokens,
/// discard count and secured plays in every possible world at their shared
/// horizon, and neither risks a strike or the loss of a needed card.
pub(super) fn compare(
    source: &PlayerView,
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
    basis: &mut Option<ComparisonBasis>,
) -> Option<EndpointComparison> {
    if [left, right].iter().any(|candidate| {
        super::has_unconditional_perfect_finish(candidate)
            || candidate.projection.maximum_strikes() != 0
            || candidate.projection.maximum_save_violations() != 0
            || candidate.projection.maximum_bottom_deck_risks() != 0
            || candidate.projection.critical_losses_at(usize::MAX) != 0
    }) {
        return None;
    }
    let horizon = left
        .projection
        .common_horizon()
        .min(right.projection.common_horizon());
    let left_values = left.projection.checkpoints_at(horizon);
    let right_values = right.projection.checkpoints_at(horizon);
    let first = *left_values.first()?;
    if right_values.is_empty()
        || !left_values.iter().chain(&right_values).all(|other| {
            other.discards == first.discards
                && other.value.score == first.value.score
                && other.value.clues == first.value.clues
                && other.value.secured_future_plays == first.value.secured_future_plays
                && other.value.committed_future_plays == first.value.committed_future_plays
                && other.value.exposed_critical_chops == first.value.exposed_critical_chops
                && other.value.clue_demand == first.value.clue_demand
                && other.value.save_pressure == first.value.save_pressure
        })
    {
        return None;
    }
    // The useful cards held by each discarder, counted once per discard.
    let load = |candidate: &PlannerActionEvaluation| {
        let discarders = candidate
            .projection
            .steps
            .iter()
            .take(usize::from(horizon))
            .filter(|step| matches!(step.projected.action, Action::Discard(_)))
            .map(|step| step.projected.actor)
            .collect::<Vec<_>>();
        (discarders.len() == usize::from(first.discards)).then(|| {
            discarders
                .iter()
                .map(|player| crate::h_group::known_useful_cards(source, *player))
                .sum::<usize>()
        })
    };
    let result = match load(left)?.cmp(&load(right)?) {
        core::cmp::Ordering::Less => {
            EndpointComparison::PreferLeft(ComparisonReason::DiscardAssignment)
        }
        core::cmp::Ordering::Greater => {
            EndpointComparison::PreferRight(ComparisonReason::DiscardAssignment)
        }
        core::cmp::Ordering::Equal => return None,
    };
    super::retain_comparison_basis(
        basis,
        "discardAssignment",
        usize::from(horizon),
        || left_values.clone(),
        || right_values.clone(),
    );
    Some(result)
}
