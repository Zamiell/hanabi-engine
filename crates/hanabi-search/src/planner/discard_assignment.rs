//! Who should discard when the forecasts otherwise agree. The player holding
//! the fewest useful cards discards, so that everyone still has something to
//! do in the final round (user review of p4v0s1 #34, 2026-12-13). Between
//! equals, the discarder is the one who draws: prefer a player who does not
//! hold the successor of a card the team is still waiting to draw (#42).
use hanabi_core::{Action, Card, PlayerId, PlayerView};

use super::{ComparisonBasis, ComparisonReason, EndpointComparison, PlannerActionEvaluation};
use crate::{IdentitySet, h_group::is_eventually_useful};

/// Prefers the line whose discards fall on the players holding fewer useful
/// cards. Applies only between the deciding player's discard and another move,
/// when both lines reach the same score, clue tokens,
/// discard count and secured plays in every possible world at their shared
/// horizon, and neither risks a strike or the loss of a needed card.
pub(super) fn compare(
    source: &PlayerView,
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
    basis: &mut Option<ComparisonBasis>,
) -> Option<EndpointComparison> {
    // The question is whether the deciding player should be the one to
    // discard: exactly one of the two moves is their discard.
    if matches!(left.action, Action::Discard(_)) == matches!(right.action, Action::Discard(_)) {
        return None;
    }
    if [left, right].iter().any(|candidate| {
        super::has_unconditional_perfect_finish(candidate)
            || candidate.projection.maximum_strikes() != 0
            || candidate.projection.maximum_save_violations() != 0
            || candidate.projection.maximum_bottom_deck_risks() != 0
            // An assumed move does not establish who discards.
            || candidate.projection.assumes_a_move()
            || candidate.projection.critical_losses_at(usize::MAX) != 0
    }) {
        return None;
    }
    // Only the steps shared by every possible world name their discarders.
    let shared = left
        .projection
        .steps
        .len()
        .min(right.projection.steps.len());
    let horizon = left
        .projection
        .common_horizon()
        .min(right.projection.common_horizon())
        .min(u8::try_from(shared).unwrap_or(u8::MAX));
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
        // Fewest useful cards first. Between equals, the discarder draws,
        // and a missing card is slow in the hand that holds its successor.
        (discarders.len() == usize::from(first.discards)).then(|| {
            let total = |count: fn(&PlayerView, hanabi_core::PlayerId) -> usize| {
                discarders
                    .iter()
                    .map(|player| count(source, *player))
                    .sum::<usize>()
            };
            (total(known_useful_cards), total(slow_draws))
        })
    };
    // Fewer useful cards on the discarders is better.
    let result = EndpointComparison::from_ordering(
        load(left)?.cmp(&load(right)?).reverse(),
        ComparisonReason::DiscardAssignment,
    )?;
    super::retain_comparison_basis(
        basis,
        super::ComparisonStage::DiscardAssignment,
        usize::from(horizon),
        || left_values,
        || right_values,
    );
    Some(result)
}

/// What the observer knows a held card to be: its visible identity, or for
/// their own clued card the single still-needed identity its clues allow.
fn known_needed_identity(view: &PlayerView, card: &hanabi_core::ObservedCard) -> Option<Card> {
    let identity = card.identity.or_else(|| {
        let mut needed = IdentitySet::from_facts(card.clues)
            .iter()
            .filter(|identity| is_eventually_useful(view, *identity));
        let only = needed.next()?;
        (!card.clues.is_untouched() && needed.next().is_none()).then_some(only)
    })?;
    is_eventually_useful(view, identity).then_some(identity)
}

/// The needed identities `player` will supply. An unclued card is left out
/// when another player holds a clued copy, which is the one the team plays.
fn supplied_identities(view: &PlayerView, player: PlayerId) -> Vec<Card> {
    let mut supplied = Vec::new();
    for card in &view.hands[player.index()] {
        let Some(identity) = known_needed_identity(view, card) else {
            continue;
        };
        let clued_elsewhere = card.clues.is_untouched()
            && view.hands.iter().enumerate().any(|(other, hand)| {
                other != player.index()
                    && hand.iter().any(|held| {
                        !held.clues.is_untouched()
                            && known_needed_identity(view, held) == Some(identity)
                    })
            });
        if !clued_elsewhere && !supplied.contains(&identity) {
            supplied.push(identity);
        }
    }
    supplied
}

/// The cards `player` holds that the observer knows the team still needs.
/// The observer's own clued cards count even when their exact identity is
/// open, since clued cards are useful; their unclued cards cannot be counted.
pub(super) fn known_useful_cards(view: &PlayerView, player: PlayerId) -> usize {
    let open_clued = view.hands[player.index()]
        .iter()
        .filter(|card| {
            card.identity.is_none()
                && !card.clues.is_untouched()
                && known_needed_identity(view, card).is_none()
                && IdentitySet::from_facts(card.clues)
                    .iter()
                    .any(|identity| is_eventually_useful(view, identity))
        })
        .count();
    supplied_identities(view, player).len() + open_clued
}

/// How many still-unseen needed cards would be slow for `player` to draw:
/// cards whose direct successor that player supplies, so that one player
/// would have to play both in turn. A card is unseen when the observer sees
/// no copy in any other hand.
pub(super) fn slow_draws(view: &PlayerView, player: PlayerId) -> usize {
    supplied_identities(view, player)
        .iter()
        .filter(|held| {
            held.predecessor().is_some_and(|needed| {
                is_eventually_useful(view, needed)
                    && !view
                        .hands
                        .iter()
                        .flatten()
                        .any(|card| card.identity == Some(needed))
            })
        })
        .count()
}
