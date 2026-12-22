//! Scheduling evidence for the intentional duplicate in a Distribution Clue.
//! <https://hanabi.github.io/level-8/#the-distribution-clue>

use hanabi_core::{Card, PlayerId, Rank};

pub(super) fn recognize(
    context: &crate::h_group::turn_context::HGroupTurnContext<'_>,
    view: &hanabi_core::PlayerView,
    effects: &mut crate::h_group::rule_effects::HGroupRuleEffects<'_>,
) {
    let hanabi_core::ObservedEvent::Clued {
        giver,
        target,
        touched,
        ..
    } = &context.entry.event
    else {
        return;
    };
    if context.before.deck_size > context.before.hands.len() {
        return;
    }
    let forced = &*effects.forced_playable;
    let commitments = context
        .before
        .hands
        .iter()
        .enumerate()
        .flat_map(|(player, hand)| {
            hand.iter().filter_map(move |card| {
                let committed = context.before.already_playing.contains(card)
                    || forced.contains(card)
                    || crate::h_group::was_clued_before(view, context.entry.turn, *card);
                committed
                    .then(|| {
                        context.historical.identity(*card).or_else(|| {
                            crate::IdentitySet::from_facts(context.before.facts[card.index()])
                                .single()
                        })
                    })
                    .flatten()
                    .map(|identity| (PlayerId::from_index(player), identity))
            })
        })
        .collect::<Vec<_>>();
    let hand = &context.before.hands[target.index()];
    let mut gotten = crate::h_group::model::protected_cards(
        effects.explicitly_clued,
        effects.invisibly_clued,
        effects.chop_moved,
    );
    for card in touched {
        if !crate::h_group::was_clued_before(view, context.entry.turn, *card) {
            gotten.remove(card);
        }
    }
    let Some(focus) = crate::h_group::hand::focus(
        hand,
        touched,
        crate::h_group::hand::chop(hand, &gotten),
        &gotten,
    ) else {
        return;
    };
    let identities = context.historical.identity(focus).map_or_else(
        || crate::IdentitySet::from_facts(context.after.facts[focus.index()]),
        crate::IdentitySet::singleton,
    );
    let feasible = identities
        .iter()
        .filter(|identity| {
            timing(
                context.before.hands.len(),
                *giver,
                *target,
                context.before.stack_heights[identity.suit.index()],
                *identity,
                &commitments,
            )
            .is_some()
        })
        .collect::<Vec<_>>();
    let [identity] = feasible.as_slice() else {
        return;
    };
    effects.already_playing.insert(focus);
    crate::h_group::journal::push_signal(
        effects.signals,
        context.entry,
        *giver,
        Some(*target),
        crate::h_group::move_kind::HGroupMoveKind::DistributionClue,
        vec![focus],
        Some(*identity),
    );
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct DistributionTiming {
    pub(super) before: usize,
    pub(super) after: usize,
}

/// Compare the same known stack suffix before and after adding the duplicate.
/// Turn zero belongs to the giver; each play must follow its predecessor.
/// Unknown higher cards are not assigned owners or invented as continuations.
pub(super) fn timing(
    players: usize,
    giver: PlayerId,
    target: PlayerId,
    height: u8,
    identity: Card,
    commitments: &[(PlayerId, Card)],
) -> Option<DistributionTiming> {
    if identity.rank.number() <= height {
        return None;
    }
    let mut owners: [Vec<PlayerId>; 5] = std::array::from_fn(|_| Vec::new());
    for (owner, card) in commitments {
        if card.suit == identity.suit && card.rank.number() > height {
            let list = &mut owners[card.rank.index()];
            if !list.contains(owner) {
                list.push(*owner);
            }
        }
    }
    let rank_index = identity.rank.index();
    if owners[rank_index].contains(&target)
        || !owners[rank_index]
            .iter()
            .any(|owner| owners.iter().filter(|list| list.contains(owner)).count() >= 2)
    {
        return None;
    }
    let end = (usize::from(height)..Rank::ALL.len())
        .take_while(|rank| !owners[*rank].is_empty())
        .last()?;
    if rank_index > end {
        return None;
    }
    let finish = |owners: &[Vec<PlayerId>; 5]| {
        owners[usize::from(height)..=end]
            .iter()
            .fold(0, |turn, choices| {
                choices
                    .iter()
                    .map(|owner| {
                        let seat = giver.seat_distance(*owner, players);
                        let distance = (seat + players - turn % players) % players;
                        turn + if distance == 0 { players } else { distance }
                    })
                    .min()
                    .expect("known suffix has an owner for every rank")
            })
    };
    let before = finish(&owners);
    owners[rank_index].push(target);
    let after = finish(&owners);
    (after < before).then_some(DistributionTiming { before, after })
}

#[cfg(test)]
mod tests {
    use hanabi_core::Suit;

    use super::*;

    #[test]
    fn queued_green_stack_finishes_four_turns_earlier() {
        let bob = PlayerId::new(1);
        let cathy = PlayerId::new(2);
        let donald = PlayerId::new(3);
        let green = |rank| Card::new(Suit::Green, rank);
        let cards = [
            (cathy, green(Rank::Three)),
            (cathy, green(Rank::Four)),
            (bob, green(Rank::Five)),
        ];
        assert_eq!(
            timing(4, bob, donald, 2, green(Rank::Four), &cards),
            Some(DistributionTiming {
                before: 8,
                after: 4
            })
        );
        assert_eq!(timing(4, bob, cathy, 2, green(Rank::Four), &cards), None);
        assert_eq!(
            timing(4, bob, donald, 2, green(Rank::Three), &cards),
            None,
            "duplicating the first play does not accelerate this stack"
        );
        assert_eq!(
            timing(4, bob, donald, 1, green(Rank::Four), &cards),
            None,
            "missing predecessors cannot be assumed"
        );
    }
}
