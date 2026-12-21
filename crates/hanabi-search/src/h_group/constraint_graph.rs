use hanabi_core::CardId;

use super::{
    BeliefConstraints, HGroupConnectionPromise, HGroupInferences, HGroupState,
    IdentityClaimRelation, IdentitySet, LogicalDeductions,
};

/// One mutually exclusive branch of a factor: every listed card must have one
/// of its listed identities.
type Alternative = Vec<(CardId, IdentitySet)>;

/// Canonical symbolic convention constraints passed to exact world building.
///
/// Per-card domains are common constraints. Relational claims and ordered
/// connection alternatives are mutually exclusive branches; they are kept
/// symbolic here rather than flattened into unrelated marginal domains.
pub(super) fn convention_belief_constraints(
    deductions: &LogicalDeductions,
    replay: &HGroupState,
    inferred: &HGroupInferences,
) -> BeliefConstraints {
    let mut constraints = inferred
        .cards
        .iter()
        .map(|card| (card.card, card.identities))
        .collect::<Vec<_>>();
    let own_cards = deductions.view().hands[deductions.view().observer.index()]
        .iter()
        .map(|card| card.id)
        .collect::<Vec<_>>();
    let mut factors = Vec::new();

    for claim in replay.cards.facts.identity_claims().iter().filter(|claim| {
        claim.relation == IdentityClaimRelation::OneOf && !claim.source.is_connection()
    }) {
        let claimed = IdentitySet::singleton(claim.identity);
        let claim_was_demonstrated = claim
            .cards
            .iter()
            .copied()
            .any(|card| deductions.view().identity(card) == Some(claim.identity));
        if claim_was_demonstrated {
            for card in claim
                .cards
                .iter()
                .copied()
                .filter(|card| own_cards.contains(card))
            {
                constraints.push((card, IdentitySet::all().without(claimed)));
            }
            continue;
        }
        let candidates = claim
            .cards
            .iter()
            .copied()
            .filter(|card| own_cards.contains(card))
            .filter(|card| super::sight_of(deductions.view(), *card).is_hidden())
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            continue;
        }
        let claim_alternatives = candidates
            .iter()
            .map(|selected| {
                candidates
                    .iter()
                    .map(|card| {
                        (
                            *card,
                            if card == selected {
                                claimed
                            } else {
                                IdentitySet::all().without(claimed)
                            },
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        factors.push(claim_alternatives);
    }

    let view = deductions.view();
    let heights = view.stack_heights();
    let immediately_playable = IdentitySet::all()
        .iter()
        .filter(|identity| identity.rank.number() == heights[identity.suit.index()] + 1)
        .collect::<IdentitySet>();
    factors.extend(
        inferred
            .connection_promises
            .iter()
            .map(|promise| connection_promise_factor(promise, immediately_playable)),
    );

    BeliefConstraints {
        constraints,
        factors,
    }
}

/// An ordered connection promise as one factor: either its first candidate is
/// the promised identity, or it is some other playable card and a later
/// candidate is.
fn connection_promise_factor(
    promise: &HGroupConnectionPromise,
    immediately_playable: IdentitySet,
) -> Vec<Alternative> {
    let expected = IdentitySet::singleton(promise.identity);
    let wrong_success = immediately_playable.without(expected);
    promise
        .cards
        .iter()
        .enumerate()
        .map(|(correct, card)| {
            promise.cards[..correct]
                .iter()
                .copied()
                .map(|prior| (prior, wrong_success))
                .chain(core::iter::once((*card, expected)))
                .collect()
        })
        .collect()
}

/// Compatibility wrapper for callers not yet moved to
/// [`convention_belief_constraints`].
pub(super) struct ConventionConstraintGraph(BeliefConstraints);

impl ConventionConstraintGraph {
    pub(super) fn from_replay(
        deductions: &LogicalDeductions,
        replay: &HGroupState,
        inferred: &HGroupInferences,
    ) -> Self {
        Self(convention_belief_constraints(deductions, replay, inferred))
    }

    pub(super) fn into_belief_constraints(self) -> BeliefConstraints {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use hanabi_core::{Card, Rank, Suit};

    use super::*;

    /// The candidates of one ordered promise stay one disjunctive factor:
    /// each alternative is a whole branch, not a per-card marginal.
    #[test]
    fn connection_promise_stays_one_symbolic_factor() {
        let red_two = Card::new(Suit::Red, Rank::Two);
        let blue_one = Card::new(Suit::Blue, Rank::One);
        let playable = [red_two, blue_one].into_iter().collect::<IdentitySet>();
        let promise = HGroupConnectionPromise {
            cards: vec![CardId::new(1), CardId::new(2)],
            identity: red_two,
        };
        assert_eq!(
            connection_promise_factor(&promise, playable),
            vec![
                vec![(CardId::new(1), IdentitySet::singleton(red_two))],
                vec![
                    (CardId::new(1), IdentitySet::singleton(blue_one)),
                    (CardId::new(2), IdentitySet::singleton(red_two)),
                ],
            ]
        );
    }
}
