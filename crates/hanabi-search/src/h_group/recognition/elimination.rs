//! Elimination recognition.
//! <https://hanabi.github.io/level-18/>

use super::{
    Card, CardId, ConventionJournal, HGroupMoveKind, HGroupRuleEffects, HGroupTurnContext,
    ObservedEvent, ObservedHistoryEntry, PlayerView, Rank, chop, is_playable_at, is_trash_at,
    push_signal, was_clued_before,
};

pub(in crate::h_group) fn apply_elimination_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
) {
    let entry: &ObservedHistoryEntry = context.entry;
    let hands: &[Vec<CardId>] = context.after.hands;
    let stack_heights: [u8; 5] = context.after.stack_heights;
    let clue_tokens: u8 = context.before.clue_tokens;
    let signals: &mut ConventionJournal = effects.signals;
    // Sources: https://hanabi.github.io/level-18/#elimination--elimination-notes
    // https://hanabi.github.io/level-18/#the-elimination-blind-play
    // https://hanabi.github.io/level-18/#the-elimination-play-clue
    // https://hanabi.github.io/level-18/#the-elimination-finesse
    match &entry.event {
        ObservedEvent::Discarded {
            player,
            card,
            identity,
        } if clue_tokens > 0
            && !is_trash_at(stack_heights, *identity)
            && (identity.rank == Rank::Two || is_playable_at(stack_heights, *identity))
            && another_copy_survives_discard(view, entry.turn, *identity)
            && !hands.iter().enumerate().any(|(owner, hand)| {
                owner != player.index()
                    && hand.iter().any(|candidate| {
                        view.identity(*candidate).or_else(|| {
                            signals
                                .facts()
                                .known_identity_before(*candidate, entry.turn)
                        }) == Some(*identity)
                    })
            }) =>
        {
            push_signal(
                signals,
                entry,
                *player,
                Some(*player),
                HGroupMoveKind::Elimination,
                hands[player.index()].clone(),
                Some(*identity),
            );
            let _ = card;
        }
        ObservedEvent::Clued {
            giver,
            target,
            touched,
            untouched,
            ..
        } => {
            let has_notes = signals.iter().any(|signal| {
                signal.kind == HGroupMoveKind::Elimination
                    && signal.target == Some(*target)
                    && signal.identity.is_some()
            });
            let singled_out = touched.len() == 1 || untouched.len() == 1;
            if has_notes
                && singled_out
                && touched
                    .iter()
                    .all(|card| was_clued_before(view, entry.turn, *card))
            {
                let cards = if touched.len() == 1 {
                    touched.clone()
                } else {
                    untouched.clone()
                };
                push_signal(
                    signals,
                    entry,
                    *giver,
                    Some(*target),
                    HGroupMoveKind::Elimination,
                    cards.clone(),
                    None,
                );
                push_signal(
                    signals,
                    entry,
                    *giver,
                    Some(*target),
                    if touched.iter().all(|card| {
                        crate::h_group::sight_of(view, *card)
                            .is_seen_as(|identity| is_trash_at(stack_heights, identity))
                    }) {
                        HGroupMoveKind::TrashTouchElimination
                    } else {
                        HGroupMoveKind::EliminationPlayClue
                    },
                    cards,
                    None,
                );
            }
        }
        ObservedEvent::Played { .. }
        | ObservedEvent::Drew { .. }
        | ObservedEvent::Discarded { .. } => {}
    }
}

fn another_copy_survives_discard(view: &PlayerView, turn: u32, identity: Card) -> bool {
    view.copies_removed_before(turn, identity) + 1 < identity.rank.copies()
}

#[allow(clippy::too_many_lines)]
pub(in crate::h_group) fn apply_elimination_resolution_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
) {
    // Sources:
    // - https://hanabi.github.io/level-18/#the-elimination-blind-play
    // - https://hanabi.github.io/level-18/#the-elimination-riding-deduction
    // - https://hanabi.github.io/level-18/#the-elimination-self-chop-move
    let entry = context.entry;
    let claims = effects
        .signals
        .facts()
        .identity_claims()
        .iter()
        .filter(|claim| claim.target.is_some())
        .filter(|claim| {
            matches!(
                claim.source,
                HGroupMoveKind::Elimination | HGroupMoveKind::EliminationRewrite
            )
        })
        .cloned()
        .collect::<Vec<_>>();
    for claim in claims {
        let target = claim
            .target
            .expect("only targeted Elimination claims are selected");
        let candidates_after =
            remaining_elimination_candidates(context, view, target, &claim.cards, claim.identity);
        // Elimination is an inference about the remaining hand, not a rule
        // that can overrule later literal clues. If every original slot has
        // left the hand or been explicitly ruled out, retire the claim rather
        // than passing an impossible existential constraint to world building.
        if candidates_after.is_empty() {
            push_signal(
                effects.signals,
                entry,
                claim.actor,
                Some(target),
                HGroupMoveKind::Retraction,
                claim.cards.clone(),
                Some(claim.identity),
            );
            continue;
        }
        if is_trash_at(context.after.stack_heights, claim.identity) {
            for card in &claim.cards {
                effects.forced_playable.remove(card);
                effects.chop_moved.remove(card);
            }
            continue;
        }
        if candidates_after.len() == 1
            && !effects.explicitly_clued.contains(&candidates_after[0])
            && !effects.signals.iter().any(|signal| {
                signal.turn < entry.turn
                    && signal.kind == HGroupMoveKind::EliminationSelfChopMove
                    && signal.cards == candidates_after
            })
        {
            let card = candidates_after[0];
            effects.chop_moved.insert(card);
            if is_playable_at(context.after.stack_heights, claim.identity) {
                effects.forced_playable.insert(card);
            }
            push_signal(
                effects.signals,
                entry,
                claim.actor,
                Some(target),
                HGroupMoveKind::EliminationSelfChopMove,
                vec![card],
                None,
            );
        }

        let ObservedEvent::Played {
            player,
            card,
            successful: true,
            ..
        } = entry.event
        else {
            continue;
        };
        if player != target || !claim.cards.contains(&card) {
            continue;
        }
        let candidates_before = compatible_elimination_candidates(
            &context.before.hands[target.index()],
            &context.before.facts,
            &claim.cards,
            claim.identity,
        );
        let kind = if candidates_before.len() == 1 {
            Some(HGroupMoveKind::EliminationBlindPlay)
        } else if candidates_before.len() == 2
            && chop(&context.before.hands[target.index()], effects.chop_moved) != Some(card)
        {
            Some(HGroupMoveKind::EliminationRiding)
        } else {
            None
        };
        if let Some(kind) = kind {
            push_signal(
                effects.signals,
                entry,
                player,
                Some(target),
                kind,
                vec![card],
                None,
            );
        }
    }
}

fn remaining_elimination_candidates(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    target: hanabi_core::PlayerId,
    cards: &[CardId],
    identity: Card,
) -> Vec<CardId> {
    if known_copies_outside_hand(context, view, identity, target)
        >= usize::from(identity.rank.copies())
    {
        return Vec::new();
    }
    compatible_elimination_candidates(
        &context.after.hands[target.index()],
        context.after.facts,
        cards,
        identity,
    )
}

fn compatible_elimination_candidates(
    hand: &[CardId],
    facts: &[hanabi_core::ClueFacts],
    cards: &[CardId],
    identity: Card,
) -> Vec<CardId> {
    hand.iter()
        .copied()
        .filter(|card| cards.contains(card) && facts[card.index()].allows(identity))
        .collect()
}

fn known_copies_outside_hand(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    identity: Card,
    target: hanabi_core::PlayerId,
) -> usize {
    let removed = view.history.iter().filter(|entry| entry.turn <= context.entry.turn)
        .filter(|entry| matches!(entry.event,
            ObservedEvent::Played { identity: card, .. } | ObservedEvent::Discarded { identity: card, .. } if card == identity
        )).count();
    let historical = crate::h_group::HistoricalView::new(view, context.entry.turn + 1);
    removed
        + context
            .after
            .hands
            .iter()
            .enumerate()
            .filter(|(owner, _)| *owner != target.index())
            .flat_map(|(_, hand)| hand.iter())
            .filter(|card| historical.identity(**card) == Some(identity))
            .count()
}
