//! Pairwise comparison of root candidates' forecasts and the cycle-safe
//! selection of the best one.

use core::cmp::Ordering;

use hanabi_core::{Action, Clue, MAX_SCORE, PlayerView};

use super::{
    discard_assignment, majority,
    position_value::ProjectedPositionValue,
    risk::{compare_bottom_deck_risks, compare_save_histories},
    types::{
        CandidateComparison, ComparisonBasis, ComparisonReason, ComparisonStage,
        EndpointComparison, PlannerActionEvaluation, RotationCheckpoint,
    },
};

pub(super) fn retain_comparison_basis(
    basis: &mut Option<ComparisonBasis>,
    stage: ComparisonStage,
    horizon: usize,
    left: impl FnOnce() -> Vec<RotationCheckpoint>,
    right: impl FnOnce() -> Vec<RotationCheckpoint>,
) {
    if crate::diagnostics::enabled() {
        *basis = Some(ComparisonBasis {
            stage,
            horizon,
            left: left(),
            right: right(),
            clue_cost_bounds: None,
            scheduled_refunds: None,
            coverage_probability: None,
        });
    }
}

/// Compares every pair of candidates from `source`'s perspective and selects
/// the best, falling back to observer-dependent evidence (known coverage and
/// discard assignment) where the forecasts alone do not decide.
pub(super) fn compare_symbolic_candidates_in_view(
    evaluations: &[PlannerActionEvaluation],
    preferred: Option<Action>,
    source: &PlayerView,
) -> (Option<usize>, Vec<CandidateComparison>) {
    compare_symbolic_candidates_with(evaluations, preferred, |a, b, endpoint, basis| {
        observer_comparison(source, a, b, endpoint, basis)
    })
}

/// Lets `source`'s view decide a pair the forecasts left open.
pub(super) fn observer_comparison(
    source: &PlayerView,
    a: &PlannerActionEvaluation,
    b: &PlannerActionEvaluation,
    mut endpoint: EndpointComparison,
    basis: &mut Option<ComparisonBasis>,
) -> EndpointComparison {
    if matches!(
        endpoint,
        EndpointComparison::Equivalent
            | EndpointComparison::Incomparable
            | EndpointComparison::PreferLeft(ComparisonReason::FundedProgress)
            | EndpointComparison::PreferRight(ComparisonReason::FundedProgress)
    ) && let Some(preference) = majority::known_coverage(source, a, b, basis)
    {
        endpoint = preference;
    }
    if matches!(
        endpoint,
        EndpointComparison::Equivalent | EndpointComparison::Incomparable
    ) && let Some(preference) = discard_assignment::compare(source, a, b, basis)
    {
        endpoint = preference;
    }
    endpoint
}

/// The pairwise comparison and cycle-safe selection, with `observer`
/// adjusting each pair's endpoint comparison.
pub(super) fn compare_symbolic_candidates_with(
    evaluations: &[PlannerActionEvaluation],
    preferred: Option<Action>,
    observer: impl Fn(
        &PlannerActionEvaluation,
        &PlannerActionEvaluation,
        EndpointComparison,
        &mut Option<ComparisonBasis>,
    ) -> EndpointComparison,
) -> (Option<usize>, Vec<CandidateComparison>) {
    let count = evaluations.len();
    let mut reaches = vec![vec![false; count]; count];
    let mut evidence_reaches = reaches.clone();
    let mut comparisons = Vec::new();
    for left in 0..count {
        reaches[left][left] = true;
        evidence_reaches[left][left] = true;
        for right in left + 1..count {
            let a = &evaluations[left];
            let b = &evaluations[right];
            let (endpoint, mut basis) = same_move_comparison(a, b)
                .map_or_else(|| compare_endpoints_with_basis(a, b), |e| (e, None));
            let endpoint = observer(a, b, endpoint, &mut basis);
            match endpoint {
                EndpointComparison::PreferLeft(reason) if is_line_evidence(reason) => {
                    evidence_reaches[left][right] = true;
                }
                EndpointComparison::PreferRight(reason) if is_line_evidence(reason) => {
                    evidence_reaches[right][left] = true;
                }
                _ => {}
            }
            let (ordering, reason) = match endpoint {
                EndpointComparison::PreferLeft(reason) => (Ordering::Greater, reason),
                EndpointComparison::PreferRight(reason) => (Ordering::Less, reason),
                EndpointComparison::Equivalent | EndpointComparison::Incomparable => {
                    symbolic_fallback_comparison(a, b, preferred)
                }
            };
            reaches[left][right] = ordering.is_gt();
            reaches[right][left] = !ordering.is_gt();
            comparisons.push(CandidateComparison {
                authority: reason.authority(),
                basis,
                left: a.action,
                right: b.action,
                endpoint,
                preferred: if ordering.is_gt() { a.action } else { b.action },
                reason,
                in_cycle: false,
            });
        }
    }
    // Preserve the established cycle-safe selection. A partial endpoint order
    // plus heuristic fallback is not assumed to be transitive.
    for via in 0..count {
        for from in 0..count {
            for to in 0..count {
                reaches[from][to] |= reaches[from][via] && reaches[via][to];
                evidence_reaches[from][to] |=
                    evidence_reaches[from][via] && evidence_reaches[via][to];
            }
        }
    }
    let mut edge = 0;
    for (left, row) in reaches.iter().enumerate() {
        for (right, other) in reaches.iter().enumerate().skip(left + 1) {
            comparisons[edge].in_cycle = row[right] && other[left];
            edge += 1;
        }
    }
    // Start with the policy's ordering, then improve it using direct line
    // comparisons. A weak fallback edge must not form a cycle that restores
    // a candidate explicitly beaten by its projected alternative. If the
    // evidence itself cycles, retain its SCC and use the stable fallback.
    let fallback = |left: &usize, right: &usize| {
        symbolic_fallback_comparison(&evaluations[*left], &evaluations[*right], preferred).0
    };
    let baseline = (0..count)
        .filter(|index| reaches[*index].iter().all(|reachable| *reachable))
        .max_by(fallback);
    let selected = baseline.and_then(|seed| {
        (0..count)
            .filter(|index| evidence_reaches[*index][seed])
            .filter(|index| {
                (0..count).all(|other| {
                    !evidence_reaches[other][*index] || evidence_reaches[*index][other]
                })
            })
            .max_by(fallback)
    });
    (selected, comparisons)
}

/// Edges that may override the policy's baseline selection.
pub(super) const fn is_line_evidence(reason: ComparisonReason) -> bool {
    matches!(
        reason,
        ComparisonReason::SameMoveInformation
            | ComparisonReason::PerfectFinish
            | ComparisonReason::FundedProgress
            | ComparisonReason::ClueEfficiency
            | ComparisonReason::ProgressTiming
            | ComparisonReason::BottomDeckRisk
    )
}

/// The same convention move as a color clue outranks its rank
/// twin before forecast noise between their otherwise identical lines.
pub(super) fn same_move_comparison(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
) -> Option<EndpointComparison> {
    EndpointComparison::prefer(
        ComparisonReason::SameMoveInformation,
        || left.outranks_same_move.contains(&right.action),
        || right.outranks_same_move.contains(&left.action),
    )
}

pub(super) fn compare_endpoints_with_basis(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
) -> (EndpointComparison, Option<ComparisonBasis>) {
    let mut basis = None;
    let comparison = compare_endpoint_evidence(left, right, &mut basis);
    let horizon = left
        .projection
        .risk_horizon()
        .min(right.projection.risk_horizon())
        .max(1);
    let risk = left
        .projection
        .recorded_bottom_deck_risks_at(horizon)
        .cmp(&right.projection.recorded_bottom_deck_risks_at(horizon));
    // A resource snapshot cannot dominate by trimming away a recorded loss.
    // Unexecuted discard possibilities belong to the assessed-risk comparison,
    // not this guard: reaching equal uncertainty earlier is not itself a loss.
    let guarded = match comparison {
        EndpointComparison::PreferLeft(
            ComparisonReason::EndpointResources
            | ComparisonReason::FundedProgress
            | ComparisonReason::ClueEfficiency
            | ComparisonReason::ProgressTiming,
        ) if risk == Ordering::Greater => EndpointComparison::Incomparable,
        EndpointComparison::PreferRight(
            ComparisonReason::EndpointResources
            | ComparisonReason::FundedProgress
            | ComparisonReason::ClueEfficiency
            | ComparisonReason::ProgressTiming,
        ) if risk == Ordering::Less => EndpointComparison::Incomparable,
        _ => comparison,
    };
    if guarded != comparison {
        basis = None;
    }
    (guarded, basis)
}

/// A funded, assumption-free terminal forecast reaches the game's score
/// ceiling. An unfinished alternative cannot earn precedence from tempo or
/// resource heuristics. This is forecast evidence, not an exhaustive-world solve.
pub(super) fn has_unconditional_perfect_finish(candidate: &PlannerActionEvaluation) -> bool {
    perfect_finish_actions(&candidate.projection).is_some()
}

/// Actions until a certain 25, or `None` when the finish is not certain. A
/// discard of an unseen card branches on its identity; the finish is still
/// certain when every possible identity's line wins, and lasts as long as the
/// slowest of them.
pub(super) fn perfect_finish_actions(p: &crate::ProjectionEvidence) -> Option<usize> {
    if !p.clue_branches.is_empty()
        || !p.private_branches.is_empty()
        || !p.assumptions.is_empty()
        || !p.alternatives.is_empty()
    {
        return None;
    }
    if !p.discard_branches.is_empty() {
        return p
            .discard_branches
            .iter()
            .map(|branch| perfect_finish_actions(&branch.continuation))
            .try_fold(0, |slowest, actions| Some(slowest.max(actions?)));
    }
    (p.frontier == crate::PlanFrontier::Terminal
        && p.dependencies
            .iter()
            .all(|dependency| dependency.status == crate::DependencyStatus::Supported)
        && p.unresolved_discard.is_none()
        && p.resources.unfunded_turn.is_none()
        && p.maximum_strikes() == 0
        && p.checkpoints
            .last()
            .is_some_and(|point| point.value.score == MAX_SCORE))
    .then_some(p.steps.len())
}

/// A small timing preference within teammate-leading Priority, using actual
/// scheduled plays before the actor returns, never merely a reachable five.
pub(super) fn compare_priority_refund_timing(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
    basis: &mut Option<ComparisonBasis>,
) -> Option<EndpointComparison> {
    if !left.preference.teammate_play_priority() || !right.preference.teammate_play_priority() {
        return None;
    }
    let before_return = |candidate: &PlannerActionEvaluation| {
        let actor = candidate.projection.steps.first()?.projected.actor;
        Some(
            candidate
                .projection
                .steps
                .iter()
                .skip(1)
                .position(|step| step.projected.actor == actor)
                .map_or(candidate.projection.steps.len(), |index| index + 1),
        )
    };
    let horizon = before_return(left)?.min(before_return(right)?);
    let a = *left.projection.checkpoints.get(horizon.checked_sub(1)?)?;
    let b = *right.projection.checkpoints.get(horizon - 1)?;
    if usize::from(a.actions) != horizon
        || a.actions != b.actions
        || a.value.score != b.value.score
        || a.value.committed_future_plays != b.value.committed_future_plays
    {
        return None;
    }
    let refund = |candidate: &PlannerActionEvaluation| {
        if candidate.projection.steps.len() < horizon
            || candidate
                .projection
                .checkpoints
                .iter()
                .take(horizon)
                .any(|c| c.value.exposed_critical_chops != 0 || c.value.save_pressure != 0)
        {
            return None;
        }
        Some(
            candidate
                .projection
                .steps
                .iter()
                .take(horizon)
                .filter(|step| matches!(step.projected.action, Action::Play(_)))
                .map(|step| step.consequences.clues_gained)
                .sum::<u8>(),
        )
    };
    let refunds = (refund(left)?, refund(right)?);
    let preferred = EndpointComparison::prefer(
        ComparisonReason::PriorityRefundTiming,
        || {
            refunds.0 > refunds.1
                && a.value.clues > b.value.clues
                && a.value.preserves_funded_progress(b.value)
        },
        || {
            refunds.1 > refunds.0
                && b.value.clues > a.value.clues
                && b.value.preserves_funded_progress(a.value)
        },
    )?;
    retain_comparison_basis(
        basis,
        ComparisonStage::PriorityRefundTiming,
        horizon,
        || vec![a],
        || vec![b],
    );
    if let Some(basis) = basis {
        basis.scheduled_refunds = Some(refunds);
    }
    Some(preferred)
}

/// Compares two forecasts at the last checkpoint both reach: scheduled play
/// refunds first, then the clue cost each line still owes.
#[expect(clippy::too_many_lines)]
pub(super) fn compare_at_common_horizon(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
    basis: &mut Option<ComparisonBasis>,
) -> Option<EndpointComparison> {
    let horizon = left
        .projection
        .common_horizon()
        .min(right.projection.common_horizon());
    let left_values = left.projection.checkpoints_at(horizon);
    let right_values = right.projection.checkpoints_at(horizon);
    if horizon > 0 && !left_values.is_empty() && !right_values.is_empty() {
        let refunds = (
            left.projection.play_refunds_after(horizon),
            right.projection.play_refunds_after(horizon),
        );
        let funded = |mut value: ProjectedPositionValue, refund: u8| {
            // A future 5 refund can fund discretionary follow-up work, but
            // cannot excuse an exposed critical card or an immediate Save.
            if value.exposed_critical_chops == 0 && value.save_pressure == 0 {
                value.clues = value.clues.saturating_add(refund);
            }
            value
        };
        let wins = |a: &[RotationCheckpoint],
                    b: &[RotationCheckpoint],
                    refunds: (u8, u8),
                    draws_before_clue: bool,
                    clue_over_play: bool| {
            a.iter().all(|a| {
                b.iter().all(|b| {
                    let a = funded(a.value, refunds.0);
                    let b = funded(b.value, refunds.1);
                    a.productive_preference(b)
                        && (!draws_before_clue || a.preserves_clarification_funding(b))
                        && !(clue_over_play && a.leads_only_in_timing(b))
                })
            })
        };
        let reason = EndpointComparison::prefer(
            ComparisonReason::FundedProgress,
            || {
                wins(
                    &left_values,
                    &right_values,
                    refunds,
                    left.draws_card && matches!(right.action, Action::Clue { .. }),
                    matches!(left.action, Action::Clue { .. })
                        && matches!(right.action, Action::Play(_)),
                )
            },
            || {
                wins(
                    &right_values,
                    &left_values,
                    (refunds.1, refunds.0),
                    right.draws_card && matches!(left.action, Action::Clue { .. }),
                    matches!(right.action, Action::Clue { .. })
                        && matches!(left.action, Action::Play(_)),
                )
            },
        );
        if let Some(reason) = reason {
            retain_comparison_basis(
                basis,
                ComparisonStage::FundedProgress,
                usize::from(horizon),
                || left_values,
                || right_values,
            );
            if let Some(basis) = basis {
                basis.scheduled_refunds = Some(refunds);
            }
            return Some(reason);
        }
        if let Some((a_cost, b_cost)) = left
            .projection
            .clue_cost_at(horizon)
            .zip(right.projection.clue_cost_at(horizon))
        {
            let efficient = |a: &[RotationCheckpoint], b: &[RotationCheckpoint]| {
                a.iter().all(|a| {
                    b.iter().all(|b| {
                        a.value.score == b.value.score
                            && a.value.committed_future_plays == b.value.committed_future_plays
                            && a.value.preserves_funded_progress(b.value)
                            // Clue tokens saved by leaving a needed,
                            // single-copy card on a chop are not efficiency
                            // (user ruling, p4v0s3 #7: the Chop Move that
                            // saves green 4 permanently is better).
                            && a.value.exposed_bottom_deck_chops
                                <= b.value.exposed_bottom_deck_chops
                    })
                })
            };
            // Include outstanding critical Saves in the clue bill. Deferring
            // a funded Save is not losing protection, but neither is it free
            // efficiency: compare completed plus still-required work.
            let costs = |values: &[RotationCheckpoint], bounds: (u8, u8)| {
                (
                    bounds.0.saturating_add(
                        values
                            .iter()
                            .map(|v| v.value.exposed_critical_chops)
                            .min()
                            .unwrap_or(0),
                    ),
                    bounds.1.saturating_add(
                        values
                            .iter()
                            .map(|v| v.value.exposed_critical_chops)
                            .max()
                            .unwrap_or(0),
                    ),
                )
            };
            let (a_cost, b_cost) = (costs(&left_values, a_cost), costs(&right_values, b_cost));
            let preference = EndpointComparison::prefer(
                ComparisonReason::ClueEfficiency,
                || a_cost.1 < b_cost.0 && efficient(&left_values, &right_values),
                || b_cost.1 < a_cost.0 && efficient(&right_values, &left_values),
            );
            if let Some(preference) = preference {
                retain_comparison_basis(
                    basis,
                    ComparisonStage::ClueEfficiency,
                    usize::from(horizon),
                    || left_values,
                    || right_values,
                );
                if let Some(basis) = basis {
                    basis.clue_cost_bounds = Some((a_cost, b_cost));
                }
                return Some(preference);
            }
            // A later equal score must not erase an earlier lead. Require
            // no score deficit at ANY shared checkpoint, strictly earlier
            // progress somewhere, and no extra completed/pending clue cost.
            let timing = |a: &PlannerActionEvaluation,
                          a_values: &[RotationCheckpoint],
                          b: &PlannerActionEvaluation,
                          b_values: &[RotationCheckpoint]| {
                // Earlier points are a scheduling preference, not permission
                // to replace an endpoint's ready successors with blocked work.
                // Only additional secured cards may account for additional
                // blocked cards (p4v0s1 #24 Chop Move Ignition branch).
                if !a_values.iter().all(|a| {
                    b_values.iter().all(|b| {
                        a.value
                            .blocked_clued_cards
                            .saturating_sub(b.value.blocked_clued_cards)
                            <= a.value
                                .secured_future_plays
                                .saturating_sub(b.value.secured_future_plays)
                            && a.value.visible_successors >= b.value.visible_successors
                            && (a.value.secured_future_plays != b.value.secured_future_plays
                                || a.value
                                    .secured_card_quality
                                    .no_worse_than(b.value.secured_card_quality))
                    })
                }) {
                    return false;
                }
                let mut ahead = false;
                for turn in 1..=horizon {
                    let minimum = a
                        .projection
                        .iter_checkpoints_at(turn)
                        .map(|v| v.value.score)
                        .min();
                    let maximum = b
                        .projection
                        .iter_checkpoints_at(turn)
                        .map(|v| v.value.score)
                        .max();
                    let (Some(minimum), Some(maximum)) = (minimum, maximum) else {
                        return false;
                    };
                    if minimum < maximum {
                        return false;
                    }
                    ahead |= minimum > maximum;
                }
                ahead
            };
            let preference = EndpointComparison::prefer(
                ComparisonReason::ProgressTiming,
                || {
                    a_cost.1 <= b_cost.0
                        && efficient(&left_values, &right_values)
                        && timing(left, &left_values, right, &right_values)
                },
                || {
                    b_cost.1 <= a_cost.0
                        && efficient(&right_values, &left_values)
                        && timing(right, &right_values, left, &left_values)
                },
            );
            if let Some(preference) = preference {
                retain_comparison_basis(
                    basis,
                    ComparisonStage::ProgressTiming,
                    usize::from(horizon),
                    || left_values,
                    || right_values,
                );
                if let Some(basis) = basis {
                    basis.clue_cost_bounds = Some((a_cost, b_cost));
                }
                return Some(preference);
            }
        }
    }
    None
}

#[expect(clippy::too_many_lines)]
pub(super) fn compare_endpoint_evidence(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
    basis: &mut Option<ComparisonBasis>,
) -> EndpointComparison {
    if let (Some(left_actions), Some(right_actions)) = (
        perfect_finish_actions(&left.projection),
        perfect_finish_actions(&right.projection),
    ) {
        // A won game has no remaining clue demand, so leftover tokens cannot
        // distinguish two certain perfect finishes. The sooner finish is
        // better (user review of p4v0s2 #40, 2026-12-10).
        return EndpointComparison::from_ordering(
            right_actions.cmp(&left_actions),
            ComparisonReason::PerfectFinish,
        )
        .unwrap_or(EndpointComparison::Equivalent);
    }
    if let Some(preference) = EndpointComparison::from_ordering(
        has_unconditional_perfect_finish(left).cmp(&has_unconditional_perfect_finish(right)),
        ComparisonReason::PerfectFinish,
    )
    .or_else(|| {
        EndpointComparison::from_ordering(
            compare_save_histories(&left.projection, &right.projection).reverse(),
            ComparisonReason::SavePrinciple,
        )
    }) {
        return preference;
    }
    if left.preference.policy_tier() != right.preference.policy_tier()
        || left.preference.advances_terminal_plan() != right.preference.advances_terminal_plan()
        || left.symbolic_line.strikes != right.symbolic_line.strikes
        || left.projection.maximum_strikes() != right.projection.maximum_strikes()
    {
        return EndpointComparison::Incomparable;
    }
    if let Some(preference) = EndpointComparison::from_ordering(
        compare_bottom_deck_risks(left, right).reverse(),
        ComparisonReason::BottomDeckRisk,
    ) {
        return preference;
    }
    if let Some(preference) = compare_priority_refund_timing(left, right, basis) {
        return preference;
    }
    // Globally known transferred cards follow ordinary Priority, not urgent
    // blind-play priority. Preserve the convention's scheduled order rather
    // than letting endpoint resources silently reverse it.
    // https://hanabi.github.io/level-25/#3-playing-globally-known-cards
    if let Some(preference) = EndpointComparison::from_ordering(
        left.preference.compare_play_order(right.preference),
        ComparisonReason::ConventionPlayOrder,
    ) {
        return preference;
    }
    if let Some(comparison) = compare_at_common_horizon(left, right, basis) {
        return comparison;
    }
    // Positional-access development schedules a held play versus spending
    // the turn on a clue. Clue-versus-clue comparisons below additionally
    // require strictly more realized points: speculative access alone must
    // not replace a 2-for-1 clue with a speculative 1-for-1.
    let schedules_play_and_clue = matches!(
        (left.action, right.action),
        (Action::Play(_), Action::Clue { .. }) | (Action::Clue { .. }, Action::Play(_))
    );
    let compares_clues = matches!(
        (left.action, right.action),
        (Action::Clue { .. }, Action::Clue { .. })
    );
    if let Some((a, b)) = left
        .symbolic_line
        .first_rotation
        .zip(right.symbolic_line.first_rotation)
        && schedules_play_and_clue
        && a.actions == b.actions
    {
        let prefer_left = a
            .value
            .development_preference(b.value, a.discards, b.discards);
        let prefer_right = b
            .value
            .development_preference(a.value, b.discards, a.discards);
        if let Some(preference) = EndpointComparison::prefer(
            ComparisonReason::RotationDevelopment,
            || prefer_left && !prefer_right,
            || prefer_right && !prefer_left,
        ) {
            retain_comparison_basis(
                basis,
                ComparisonStage::FirstRotation,
                usize::from(a.actions),
                || vec![a],
                || vec![b],
            );
            return preference;
        }
    }
    if left.symbolic_line.actions != right.symbolic_line.actions
        || left.projection.has_branches()
        || right.projection.has_branches()
    {
        // Compare at the latest shared elapsed turn, retaining both tails.
        // A later observed strike is checked above and cannot be trimmed away.
        let horizon = left
            .projection
            .common_horizon()
            .min(right.projection.common_horizon());
        let left_values = left.projection.checkpoints_at(horizon);
        let right_values = right.projection.checkpoints_at(horizon);
        if !left_values.is_empty() && !right_values.is_empty() {
            retain_comparison_basis(
                basis,
                ComparisonStage::SharedHorizon,
                usize::from(horizon),
                || left_values.clone(),
                || right_values.clone(),
            );
            // Compare world by world: a branch that assumes a hidden card is
            // red 4 is weighed only against the other line's branches where
            // that card can also be red 4, never against a different deal.
            let left_worlds = left.projection.world_checkpoints_at(horizon);
            let right_worlds = right.projection.world_checkpoints_at(horizon);
            let mut pairs = Vec::new();
            for (left_world, a) in &left_worlds {
                for (right_world, b) in &right_worlds {
                    if crate::h_group::worlds_agree(left_world, right_world) {
                        pairs.push((a.value, b.value));
                    }
                }
            }
            if pairs.is_empty() {
                pairs = left_values
                    .iter()
                    .flat_map(|a| right_values.iter().map(|b| (a.value, b.value)))
                    .collect();
            }
            let every_pair =
                |predicate: fn(ProjectedPositionValue, ProjectedPositionValue) -> bool| {
                    pairs.iter().all(|(a, b)| predicate(*a, *b))
                };
            // Clue-versus-clue development requires strictly more *realized*
            // points in every branch, not speculative access or a longer queue.
            if let Some(preference) = EndpointComparison::prefer(
                ComparisonReason::RotationDevelopment,
                || {
                    (schedules_play_and_clue
                        || (compares_clues && every_pair(|a, b| a.score > b.score)))
                        && every_pair(ProjectedPositionValue::developed_points_preference)
                },
                || {
                    (schedules_play_and_clue
                        || (compares_clues && every_pair(|a, b| b.score > a.score)))
                        && every_pair(|a, b| b.developed_points_preference(a))
                },
            )
            .or_else(|| {
                EndpointComparison::prefer(
                    ComparisonReason::EndpointResources,
                    || every_pair(ProjectedPositionValue::dominates),
                    || every_pair(|a, b| b.dominates(a)),
                )
            }) {
                return preference;
            }
        }
    }
    if left.symbolic_line.actions != right.symbolic_line.actions
        || left.symbolic_line.stop_reason != right.symbolic_line.stop_reason
    {
        *basis = None;
        return EndpointComparison::Incomparable;
    }
    let Some((mut a, mut b)) = left
        .symbolic_line
        .position_value
        .zip(right.symbolic_line.position_value)
    else {
        return EndpointComparison::Incomparable;
    };
    if let Some((left_rotation, right_rotation)) = left
        .symbolic_line
        .first_rotation
        .zip(right.symbolic_line.first_rotation)
        && left_rotation.actions == right_rotation.actions
        && a.score == b.score
        && let Some((left_reserve, right_reserve)) = a
            .funded_completion_reserve(left_rotation.actions)
            .zip(b.funded_completion_reserve(right_rotation.actions))
    {
        let reserve = left_reserve.max(right_reserve);
        if a.clues >= reserve && b.clues >= reserve {
            a.clues = reserve;
            b.clues = reserve;
        }
    }
    retain_comparison_basis(
        basis,
        ComparisonStage::NormalizedEndpoints,
        usize::from(left.symbolic_line.actions),
        || {
            vec![RotationCheckpoint {
                actions: left.symbolic_line.actions,
                discards: left.symbolic_line.discards,
                value: a,
            }]
        },
        || {
            vec![RotationCheckpoint {
                actions: right.symbolic_line.actions,
                discards: right.symbolic_line.discards,
                value: b,
            }]
        },
    );
    // Reviewed p4v0s1 turn 19: two 2-for-1s beat a 2-for-1 plus a
    // 1-for-1 at equal realized points and clue cost. Previously secured
    // connectors becoming ready are tempo, not additional cards obtained.
    let horizon = left.symbolic_line.actions;
    if compares_clues
        && !left.projection.has_branches()
        && !right.projection.has_branches()
        && let Some((left_cost, right_cost)) = left
            .projection
            .clue_cost_at(horizon)
            .zip(right.projection.clue_cost_at(horizon))
        && let Some(preference) = EndpointComparison::prefer(
            ComparisonReason::ClueEfficiency,
            || left_cost.1 <= right_cost.0 && a.clue_efficiency_preference(b),
            || right_cost.1 <= left_cost.0 && b.clue_efficiency_preference(a),
        )
    {
        if let Some(basis) = basis {
            basis.clue_cost_bounds = Some((left_cost, right_cost));
        }
        return preference;
    }
    if let Some(preference) = EndpointComparison::prefer(
        ComparisonReason::ProtectedDevelopment,
        || a.protection_development_preference(b),
        || b.protection_development_preference(a),
    )
    .or_else(|| {
        EndpointComparison::prefer(
            ComparisonReason::RotationDevelopment,
            || compares_clues && a.score > b.score && a.developed_points_preference(b),
            || compares_clues && b.score > a.score && b.developed_points_preference(a),
        )
    })
    .or_else(|| {
        a.conditional_continuation_preference(b)
            .and_then(|prefers_left| {
                EndpointComparison::prefer(
                    ComparisonReason::ConditionalOpportunity,
                    || prefers_left,
                    || true,
                )
            })
    })
    .or_else(|| {
        EndpointComparison::prefer(
            ComparisonReason::EndpointResources,
            || a.dominates(b),
            || b.dominates(a),
        )
    })
    .or_else(|| {
        (left.preference == right.preference
            && a.without_speculative_finesse() == b.without_speculative_finesse())
        .then(|| {
            EndpointComparison::from_ordering(
                a.finesse_opportunities.cmp(&b.finesse_opportunities),
                ComparisonReason::SpeculativeFinesse,
            )
        })
        .flatten()
    }) {
        return preference;
    }
    if a == b {
        EndpointComparison::Equivalent
    } else {
        EndpointComparison::Incomparable
    }
}

/// Prefer taking a certain play when the next teammate can spend their turn
/// on a funded clue with a demonstrated scoring response. This is only a
/// scheduling fallback: endpoint evidence, safety, and urgent policy tiers
/// still take precedence. An unknown or merely promised response earns nothing.
pub(super) fn has_productive_teammate_handoff(candidate: &PlannerActionEvaluation) -> bool {
    if !matches!(candidate.action, Action::Play(_)) {
        return false;
    }
    let [play, clue, response, ..] = candidate.projection.steps.as_slice() else {
        return false;
    };
    // A settled convention identity is sufficient too: literal clue facts
    // alone need not identify a perfectly readable Play Clue's card.
    (candidate.certainly_playable
        || play
            .interpreted_identities
            .is_some_and(|identities| identities.len() == 1))
        && play.projected.action == candidate.action
        && play.consequences.score_gain == 1
        && clue.projected.actor != play.projected.actor
        && matches!(clue.projected.action, Action::Clue { .. })
        && clue.turn == play.turn + 1
        && response.turn == clue.turn + 1
        && response.projected.actor != play.projected.actor
        && matches!(response.projected.action, Action::Play(_))
        && response.consequences.score_gain == 1
        && [play, clue, response].iter().all(|step| {
            step.consequences.strikes == 0
                && step.consequences.bottom_deck_risk.is_none()
                && step.consequences.save_principle_violation.is_none()
        })
        && candidate
            .projection
            .resources
            .transitions
            .iter()
            .any(|transition| {
                transition.turn == clue.turn && transition.spent == 1 && transition.before >= 1
            })
}

/// Delegating a clue must not replace executable follow-up plays with merely
/// touched cards. Compare the immediate three-action handoff, before subsequent
/// scheduling diverges, and require no greater clue expenditure. Include realized
/// points so playing early cannot look like losing a commitment.
/// The actions of a teammate handoff: play, clue, response (see
/// [`has_productive_teammate_handoff`]).
pub(super) const HANDOFF_ACTIONS: u8 = 3;

pub(super) fn handoff_loses_committed_progress(
    play: &PlannerActionEvaluation,
    clue: &PlannerActionEvaluation,
) -> bool {
    let available = play
        .projection
        .common_horizon()
        .min(clue.projection.common_horizon());
    let horizon = HANDOFF_ACTIONS;
    if available < horizon {
        return false;
    }
    let Some((play_cost, clue_cost)) = play
        .projection
        .clue_cost_at(horizon)
        .zip(clue.projection.clue_cost_at(horizon))
    else {
        return false;
    };
    let plays = play.projection.checkpoints_at(horizon);
    let clues = clue.projection.checkpoints_at(horizon);
    clue_cost.1 <= play_cost.0
        && !plays.is_empty()
        && !clues.is_empty()
        && clues.iter().all(|clue| {
            plays.iter().all(|play| {
                clue.value.committed_future_plays > play.value.committed_future_plays
                    && clue
                        .value
                        .score
                        .saturating_add(clue.value.committed_future_plays)
                        > play
                            .value
                            .score
                            .saturating_add(play.value.committed_future_plays)
            })
        })
}

pub(super) fn compare_teammate_handoff(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
) -> Ordering {
    match (left.action, right.action) {
        (Action::Play(_), Action::Clue { .. })
            if has_productive_teammate_handoff(left)
                && !handoff_loses_committed_progress(left, right) =>
        {
            Ordering::Greater
        }
        (Action::Clue { .. }, Action::Play(_))
            if has_productive_teammate_handoff(right)
                && !handoff_loses_committed_progress(right, left) =>
        {
            Ordering::Less
        }
        _ => Ordering::Equal,
    }
}

/// Among lines nothing else separates, a clue that Chop Moves a bottom-deck
/// risk beats a line that leaves more needed, single-copy cards on a chop
/// (user ruling, p4v0s3 #7, 2026-12-13: "saving green 4 permanently with the
/// TCCM is better"; "cathy should be trying to find lines that minimizes BDR,
/// where lines are incomparable in other ways"). Exposure is compared after
/// the same number of actions, so a forecast that stops early is not
/// rewarded, and only a line whose own clue protects such a card can win:
/// chops exposed in passing during a long forecast decide nothing.
pub(super) fn compare_exposed_bottom_deck_chops(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
) -> Ordering {
    let exposure = left.projection.checkpoints.iter().rev().find_map(|a| {
        right
            .projection
            .checkpoints
            .iter()
            .find(|b| b.actions == a.actions)
            .map(|b| {
                b.value
                    .exposed_bottom_deck_chops
                    .cmp(&a.value.exposed_bottom_deck_chops)
            })
    });
    // The Chop Move must not come at the price of a critical card: right
    // after it, no more critical chops may be exposed than after the other
    // action (a Save of a 5 on chop still comes first).
    let critical_after = |line: &PlannerActionEvaluation| {
        line.projection
            .checkpoints
            .iter()
            .find(|checkpoint| checkpoint.actions == 1)
            .map(|checkpoint| checkpoint.value.exposed_critical_chops)
    };
    // The ruling compared two clues. A known play still comes first and
    // leaves the Chop Move to a later turn (user rulings, p4v0s1 #18 and
    // p4v0s2 #8; p4v0s3 #18: Bob plays purple 2 and gives the green Tempo
    // Clue Chop Move to Cathy a round later).
    let safe = |winner: &PlannerActionEvaluation, loser: &PlannerActionEvaluation| {
        winner.chop_moves_bottom_deck_risk
            && !matches!(loser.action, Action::Play(_))
            && critical_after(winner)
                .zip(critical_after(loser))
                .is_some_and(|(winner, loser)| winner <= loser)
    };
    match exposure {
        Some(Ordering::Greater) if safe(left, right) => Ordering::Greater,
        Some(Ordering::Less) if safe(right, left) => Ordering::Less,
        _ => Ordering::Equal,
    }
}

#[expect(clippy::too_many_lines)]
pub(super) fn symbolic_fallback_comparison(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
    preferred: Option<Action>,
) -> (Ordering, ComparisonReason) {
    // A line that stopped before projecting anything shows the current
    // board, not a future: an unfinished forecast is not evidence that the
    // action is good, so position values are compared only between lines
    // that each projected at least one action.
    let resources = left
        .symbolic_line
        .position_value
        .zip(right.symbolic_line.position_value)
        .filter(|_| left.symbolic_line.actions > 0 && right.symbolic_line.actions > 0);
    let dimensions = [
        (
            compare_save_histories(&right.projection, &left.projection),
            ComparisonReason::SavePrinciple,
        ),
        (
            left.preference
                .policy_tier()
                .cmp(&right.preference.policy_tier()),
            ComparisonReason::PolicyTier,
        ),
        (
            right
                .projection
                .maximum_strikes()
                .cmp(&left.projection.maximum_strikes()),
            ComparisonReason::ConditionalStrikes,
        ),
        (
            right.symbolic_line.strikes.cmp(&left.symbolic_line.strikes),
            ComparisonReason::KnownStrikes,
        ),
        (
            compare_bottom_deck_risks(left, right).reverse(),
            ComparisonReason::BottomDeckRisk,
        ),
        (
            left.preference
                .advances_terminal_plan()
                .cmp(&right.preference.advances_terminal_plan()),
            ComparisonReason::TerminalProgress,
        ),
        (
            left.preference.compare_play_order(right.preference),
            ComparisonReason::ConventionPlayOrder,
        ),
        (
            resources.map_or(Ordering::Equal, |(a, b)| compare_save_pressure(a, b)),
            ComparisonReason::SavePressure,
        ),
        (
            resources.map_or(Ordering::Equal, |(a, b)| {
                b.foregone_touch_opportunities
                    .cmp(&a.foregone_touch_opportunities)
            }),
            ComparisonReason::WaitingOpportunity,
        ),
        (
            // A checked discard frontier provides a local risk assessment;
            // an unfinished clue/play is not evidence of zero future losses.
            match (
                left.projection.forecast_discard_risk(),
                right.projection.forecast_discard_risk(),
            ) {
                // These totals cover the whole forecast, unlike the shared-
                // horizon comparison above. Comparing different durations
                // rewards stopping early at an unknown card. Keep full-tail
                // diagnostics without using them to bypass that cutoff.
                (Some(a), Some(b))
                    if left.projection.risk_horizon() == right.projection.risk_horizon() =>
                {
                    b.cmp(&a)
                }
                _ => Ordering::Equal,
            },
            ComparisonReason::ForecastBottomDeckRisk,
        ),
        (
            compare_teammate_handoff(left, right),
            ComparisonReason::TeammateClueHandoff,
        ),
        (
            compare_exposed_bottom_deck_chops(left, right),
            ComparisonReason::ExposedBottomDeckChops,
        ),
        (
            left.preference
                .within_category()
                .cmp(&right.preference.within_category()),
            ComparisonReason::ConventionPreference,
        ),
        (
            (preferred == Some(left.action)).cmp(&(preferred == Some(right.action))),
            ComparisonReason::PreferredAction,
        ),
        (
            left.symbolic_line.compare(right.symbolic_line),
            ComparisonReason::LineProgress,
        ),
        (
            left.certainly_playable.cmp(&right.certainly_playable),
            ComparisonReason::PlayCertainty,
        ),
        (
            left.certainly_useless.cmp(&right.certainly_useless),
            ComparisonReason::TrashCertainty,
        ),
        (
            left.critical_touched.cmp(&right.critical_touched),
            ComparisonReason::CriticalTouch,
        ),
        (
            left.oldest_card_touched.cmp(&right.oldest_card_touched),
            ComparisonReason::OldestTouch,
        ),
        (
            left.immediately_playable_touched
                .cmp(&right.immediately_playable_touched),
            ComparisonReason::PlayableTouch,
        ),
        (
            left.newly_touched.cmp(&right.newly_touched),
            ComparisonReason::NewTouch,
        ),
        (
            stable_action_key(right.action).cmp(&stable_action_key(left.action)),
            ComparisonReason::StableOrder,
        ),
    ];
    dimensions
        .into_iter()
        .find(|(order, _)| *order != Ordering::Equal)
        .unwrap_or((Ordering::Equal, ComparisonReason::StableOrder))
}

pub(super) fn compare_save_pressure(
    a: ProjectedPositionValue,
    b: ProjectedPositionValue,
) -> Ordering {
    let preference = b.save_pressure.cmp(&a.save_pressure);
    // Pressure measures possible follow-up Saves. Avoiding that prospective
    // cost by leaving more *current critical chops* exposed is not an
    // improvement. Incomparable positions must use the remaining evidence.
    // Reproduced in p4v0s1 turn 23's rank-2 projection, at projected turn 34.
    // https://hanabi.github.io/beginner/save-principle/
    match preference {
        Ordering::Greater if a.exposed_critical_chops > b.exposed_critical_chops => Ordering::Equal,
        Ordering::Less if b.exposed_critical_chops > a.exposed_critical_chops => Ordering::Equal,
        _ => preference,
    }
}

pub(super) fn stable_action_key(action: Action) -> (u8, usize, usize) {
    match action {
        Action::Play(card) => (0, card.index(), 0),
        Action::Discard(card) => (1, card.index(), 0),
        Action::Clue {
            target,
            clue: Clue::Suit(suit),
        } => (2, target.index(), suit.index()),
        Action::Clue {
            target,
            clue: Clue::Rank(rank),
        } => (3, target.index(), rank.index()),
    }
}
