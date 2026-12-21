//! Chop Move extras: Transfer and Negative Self Chop Moves and the Promise Clue.

use super::{
    CardId, HGroupMoveKind, HGroupRuleEffects, HGroupTurnContext, IdentitySet, PlayerId, Rank,
    chop, is_trash_at, protected_cards, push_signal,
};

/// Transfer and Negative Self Chop Moves and the Promise Clue.
#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
pub(super) fn apply_chop_move_and_promise_extras(
    context: &HGroupTurnContext<'_>,
    effects: &mut HGroupRuleEffects<'_>,
    giver: PlayerId,
    target: PlayerId,
    touched: &[CardId],
) {
    let entry = context.entry;
    let hands = context.after.hands;
    let (giver, target) = (&giver, &target);
    // Source: https://hanabi.github.io/extras/chop-moves/#the-transfer-chop-move
    let clue_focus = effects
        .clues
        .iter()
        .rev()
        .find(|clue| clue.turn == entry.turn)
        .map(|clue| clue.focus);
    let transferred = touched.iter().copied().find(|card| {
        clue_focus == Some(*card)
            && effects.chop_moved.contains(card)
            && context.historical.identity(*card).is_some_and(|identity| {
                is_trash_at(context.before.stack_heights, identity)
                    || hands.iter().flatten().copied().any(|other| {
                        other != *card
                            && effects.explicitly_clued.contains(&other)
                            && context.historical.identity(other) == Some(identity)
                    })
            })
    });
    if let Some(card) = transferred {
        effects.chop_moved.remove(&card);
        if !effects.discard_now.contains(&card) {
            effects.discard_now.push(card);
        }
        let gotten = protected_cards(
            effects.explicitly_clued,
            effects.invisibly_clued,
            effects.chop_moved,
        );
        if let Some(new_chop) = chop(&hands[target.index()], &gotten) {
            effects.chop_moved.insert(new_chop);
            push_signal(
                effects.signals,
                entry,
                *giver,
                Some(*target),
                HGroupMoveKind::TransferChopMove,
                vec![card, new_chop],
                context.historical.identity(card),
            );
        }
    }

    // Source: https://hanabi.github.io/extras/chop-moves/#the-negative-self-chop-move
    for (player_index, hand) in hands.iter().enumerate() {
        for card in hand {
            if effects.explicitly_clued.contains(card) || effects.chop_moved.contains(card) {
                continue;
            }
            let identities = IdentitySet::from_facts(context.after.facts[card.index()]);
            if identities.all_nonempty(|identity| identity.rank == Rank::Five) {
                effects.chop_moved.insert(*card);
                push_signal(
                    effects.signals,
                    entry,
                    *giver,
                    Some(PlayerId::from_index(player_index)),
                    HGroupMoveKind::NegativeSelfChopMove,
                    vec![*card],
                    None,
                );
            }
        }
    }

    // Source: https://hanabi.github.io/extras/discards-misplays/#the-promise-clue--the-promise-discard
    if touched.len() >= 2 {
        let promised = effects.pending.iter().find_map(|connection| {
            // A Promise Clue duplicates an earlier Finesse. A
            // connection created by this clue cannot establish its
            // own prior promise and cancel the newly requested play.
            if effects
                .pending
                .provenance(connection.promise)
                .is_none_or(|origin| origin.created_turn >= entry.turn)
            {
                return None;
            }
            let duplicate_touched = touched
                .iter()
                .copied()
                .any(|card| context.historical.identity(card) == Some(connection.expected));
            (connection.actor != *target && duplicate_touched)
                .then(|| connection.cards.first().copied())
                .flatten()
        });
        if let Some(promised) = promised {
            if !effects.discard_now.contains(&promised) {
                effects.discard_now.push(promised);
            }
            push_signal(
                effects.signals,
                entry,
                *giver,
                Some(*target),
                HGroupMoveKind::PromiseClue,
                vec![promised],
                context.historical.identity(promised),
            );
        }
    }
}
