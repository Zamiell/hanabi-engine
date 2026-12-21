//! Bottom-deck-risk and Save Principle comparisons between two forecasts.

use core::cmp::Ordering;

use hanabi_core::Action;

use crate::ProjectionEvidence;

use super::types::{ExposedChopCards, PlannerActionEvaluation};

pub(super) fn compare_identified_losses(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
    horizon: usize,
) -> Ordering {
    // A possible loss at an unknown future discard is not the same evidence
    // as discarding an identified needed card. When total risk counts tie,
    // retain this distinction instead of letting speculative risk erase
    // demonstrated protection. Do not credit merely delaying a known loss
    // beyond the shared horizon, a required sacrifice, or a root discard.
    // Reviewed example: p4v0s1 turn 14, green protects Donald's p4 while red
    // discards it. This does not assume favorable future draws or claim that
    // the protected line is risk-free forever.
    let known_prefix = |candidate: &PlannerActionEvaluation| {
        candidate
            .projection
            .steps
            .iter()
            .take(horizon)
            .filter(|step| step.consequences.bottom_deck_risk.is_some())
            .count()
    };
    let known = known_prefix(left).cmp(&known_prefix(right));
    let preserves_protection = |candidate: &PlannerActionEvaluation| {
        !candidate.projection.steps.is_empty()
            && candidate
                .projection
                .unresolved_discard
                .is_some_and(|discard| discard.bottom_deck_risk && !discard.required_protection)
            && candidate.symbolic_line.position_value.is_some_and(|value| {
                value.exposed_chop_quality == crate::SecuredCardQuality::default()
            })
    };
    if known != Ordering::Equal
        && known
            == left
                .projection
                .maximum_bottom_deck_risks()
                .cmp(&right.projection.maximum_bottom_deck_risks())
        && match known {
            Ordering::Less => preserves_protection(left),
            Ordering::Greater => preserves_protection(right),
            Ordering::Equal => false,
        }
    {
        known
    } else {
        Ordering::Equal
    }
}

/// Bottom-deck-risk discards in `risky` that `safe` has not avoided.
///
/// A discard a player chose with a clue token in hand is no loss against a
/// line that stops with the same card unprotected on its chop and no token
/// left: that line is where the first one stood before choosing (p4v0s2 #6:
/// Alice discards yellow 4 with a clue available; the other line ends with
/// it on her chop and 0 clue tokens). A discard forced by an empty clue bank
/// stays a difference (p4v0s1 #14, Donald's purple 4).
pub(super) fn chosen_and_only_postponed(
    risky: &PlannerActionEvaluation,
    safe: &PlannerActionEvaluation,
    horizon: usize,
) -> usize {
    let pending = safe
        .symbolic_line
        .position_value
        .filter(|value| value.clues == 0)
        .map_or_else(ExposedChopCards::default, |value| {
            value.exposed_bottom_deck_chop_cards
        });
    let Some(end_tokens) = risky.symbolic_line.position_value.map(|value| value.clues) else {
        return 0;
    };
    let steps = &risky.projection.steps;
    steps
        .iter()
        .enumerate()
        .take(horizon)
        .filter(|(index, step)| {
            let Action::Discard(card) = step.projected.action else {
                return false;
            };
            let later = steps[*index..].iter().fold(0_i32, |net, later| {
                net + i32::from(later.consequences.clues_gained)
                    - i32::from(later.consequences.clues_spent)
            });
            step.consequences.bottom_deck_risk.is_some()
                && pending.contains(card)
                && i32::from(end_tokens) - later >= 1
        })
        .count()
}

pub(super) fn compare_bottom_deck_risks(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
) -> Ordering {
    fn assessed_tail(evidence: &crate::ProjectionEvidence, immediate_discard_risk: bool) -> usize {
        let local = evidence
            .unresolved_discard
            .filter(|discard| {
                discard.required_protection
                    || evidence.steps.is_empty()
                    || (discard.strategically_selected
                        && (!immediate_discard_risk || evidence.resources.tokens == 0))
            })
            .and_then(|_| evidence.forecast_discard_risk())
            .unwrap_or(0);
        evidence
            .branches()
            .map(|branch| assessed_tail(branch, immediate_discard_risk))
            .max()
            .unwrap_or(0)
            .max(local)
    }
    let horizon = left
        .projection
        .risk_horizon()
        .min(right.projection.risk_horizon())
        .max(1);
    // Optional unknown discards at different forecast frontiers are not
    // like-for-like decisions. One line may still clue instead; reaching
    // uncertainty sooner does not demonstrate an avoidable card loss.
    // Immediate root risk and convention-required discards remain relevant.
    let aligned_risk_frontiers = left.projection.risk_horizon() == right.projection.risk_horizon();
    let left_prefix = left
        .projection
        .comparable_bottom_deck_risks_at(horizon, aligned_risk_frontiers);
    let right_prefix = right
        .projection
        .comparable_bottom_deck_risks_at(horizon, aligned_risk_frontiers);
    let prefix = left_prefix.cmp(&right_prefix);
    if prefix == Ordering::Equal {
        let identified = compare_identified_losses(left, right, horizon);
        if identified != Ordering::Equal {
            return identified;
        }
    }
    // A worsened chop remains a liability when a short projection stops
    // before discarding it. It cannot prove risk avoidance, but also must
    // not be counted as an executed loss.
    let unresolved_exposure = |candidate: &PlannerActionEvaluation| {
        candidate.projection.forecast_discard_risk().is_none()
            || candidate.symbolic_line.position_value.is_some_and(|value| {
                value.exposed_chop_quality != crate::SecuredCardQuality::default()
            })
    };
    if (prefix == Ordering::Less && unresolved_exposure(left))
        || (prefix == Ordering::Greater && unresolved_exposure(right))
    {
        return Ordering::Equal;
    }
    if (prefix == Ordering::Less
        && chosen_and_only_postponed(right, left, horizon) >= right_prefix - left_prefix)
        || (prefix == Ordering::Greater
            && chosen_and_only_postponed(left, right, horizon) >= left_prefix - right_prefix)
    {
        return Ordering::Equal;
    }
    // A shared prefix prevents penalizing a longer forecast merely for seeing
    // farther. But it must not certify avoidance when the allegedly safer line
    // already predicts the same committed loss just beyond that cutoff.
    // Choosing an action in a bounded future forecast is not a commitment
    // by that player. When comparing a discard that takes risk NOW against
    // a reversible future choice, a still-available clue matters. Do not use
    // that future choice to cancel the immediate risk. When neither root
    // action takes that risk yet, retain the ordinary like-for-like forecast
    // comparison: simply postponing a forecast is not evidence of avoidance.
    // Preserve actual modeled losses and required protection discards, and
    // keep a selected discard when there is no token to spend instead.
    // Keep unresolved discard risk already inside the prefix: it is risk, not
    // a recorded known-card loss, so the full known-loss counter omits it.
    let immediate_discard_risk = [left, right].iter().any(|candidate| {
        matches!(candidate.action, Action::Discard(_))
            && candidate.projection.bottom_deck_risks_at(1) > 0
    });
    let complete = left
        .projection
        .maximum_bottom_deck_risks()
        .max(assessed_tail(&left.projection, immediate_discard_risk))
        .max(left_prefix)
        .cmp(
            &right
                .projection
                .maximum_bottom_deck_risks()
                .max(assessed_tail(&right.projection, immediate_discard_risk))
                .max(right_prefix),
        );
    if prefix == complete {
        prefix
    } else {
        Ordering::Equal
    }
}

pub(super) fn compare_save_histories(
    left: &ProjectionEvidence,
    right: &ProjectionEvidence,
) -> Ordering {
    let left_horizon = usize::from(left.common_horizon()).max(1);
    let right_horizon = usize::from(right.common_horizon()).max(1);
    let risk = |line: &ProjectionEvidence, horizon| {
        (
            line.critical_losses_at(horizon),
            line.save_violations_at(horizon),
        )
    };
    let shared = left_horizon.min(right_horizon);
    let prefix = risk(left, shared).cmp(&risk(right, shared));
    if prefix != Ordering::Equal {
        return prefix;
    }
    // An unfinished sibling must not erase a witnessed conditional loss.
    // The competing line must be complete through that loss's time: a shorter
    // unknown forecast still cannot certify that it avoids a longer one's loss.
    let prefer_left = risk(left, left_horizon) < risk(right, left_horizon);
    let prefer_right = risk(right, right_horizon) < risk(left, right_horizon);
    match (prefer_left, prefer_right) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => Ordering::Equal,
    }
}
