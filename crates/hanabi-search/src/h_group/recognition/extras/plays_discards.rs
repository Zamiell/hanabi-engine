//! Extras carried by plays and discards.

use super::{
    Card, CardId, CardSet, Clue, HGroupMoveKind, HGroupRuleEffects, HGroupTurnContext,
    ObservedEvent, PlayerId, PlayerView, Rank, chop, finesse_position_id, focus, is_playable_at,
    protected_cards, push_signal, same_turn_signal, was_clued_before,
};

/// Extras a play can carry.
#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
pub(super) fn apply_extra_play_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
    player: PlayerId,
    card: CardId,
    identity: Card,
    successful: bool,
) {
    let entry = context.entry;
    let hands = context.after.hands;
    let (player, card, identity, successful) = (&player, &card, &identity, &successful);
    if *successful && same_turn_signal(effects.signals, entry.turn, HGroupMoveKind::Priority) {
        let gotten = protected_cards(
            effects.explicitly_clued,
            effects.invisibly_clued,
            effects.chop_moved,
        );
        let next = player.next_player(hands.len());
        let next_blind =
            finesse_position_id(&hands[next.index()], &gotten, 0).filter(|candidate| {
                context
                    .historical
                    .identity(*candidate)
                    .is_some_and(|known| is_playable_at(context.after.stack_heights, known))
            });
        let held_connector = identity.successor().is_some_and(|connector| {
            context.before.hands[player.index()]
                .iter()
                .any(|candidate| {
                    *candidate != *card
                        && effects.explicitly_clued.contains(candidate)
                        && context.historical.identity(*candidate) == Some(connector)
                })
        });
        if held_connector {
            if let Some(blind) = next_blind {
                // https://hanabi.github.io/extras/special-bluffs/#the-known-priority-bluff
                effects.forced_playable.insert(blind);
                push_signal(
                    effects.signals,
                    entry,
                    *player,
                    Some(next),
                    HGroupMoveKind::KnownPriorityBluff,
                    vec![blind],
                    context.historical.identity(blind),
                );
            }
        } else {
            let declined_free_finesse = context.before.hands[player.index()]
                .iter()
                .copied()
                .filter(|candidate| *candidate != *card)
                .filter_map(|candidate| {
                    let candidate_identity = context.historical.identity(candidate)?;
                    is_playable_at(context.before.stack_heights, candidate_identity)
                        .then_some(candidate_identity)
                })
                .any(|candidate_identity| {
                    let Some(connector) = candidate_identity.successor() else {
                        return false;
                    };
                    player.players_after(hands.len()).any(|target| {
                        finesse_position_id(&hands[target.index()], &gotten, 0).is_some_and(
                            |candidate| context.historical.identity(candidate) == Some(connector),
                        )
                    })
                });
            if declined_free_finesse && let Some(blind) = next_blind {
                // https://hanabi.github.io/extras/special-finesses/#inverted-priority-finesse
                effects.forced_playable.insert(blind);
                push_signal(
                    effects.signals,
                    entry,
                    *player,
                    Some(next),
                    HGroupMoveKind::InvertedPriorityFinesse,
                    vec![blind],
                    context.historical.identity(blind),
                );
            }
        }
    }
    if *successful && !was_clued_before(view, entry.turn, *card) {
        effects.forced_playable.remove(card);
        // Source: https://hanabi.github.io/extras/ejection-extensions/#the-double-ejection
        let ejection = effects.signals.iter().rev().any(|signal| {
            signal.turn < entry.turn
                && signal.cards.first() == Some(card)
                && matches!(
                    signal.kind,
                    HGroupMoveKind::Ejection
                        | HGroupMoveKind::FiveColorEjection
                        | HGroupMoveKind::OutOfPositionEjection
                        | HGroupMoveKind::StackedEjection
                )
        });
        if ejection {
            let target = player.next_player(hands.len());
            let gotten = protected_cards(
                effects.explicitly_clued,
                effects.invisibly_clued,
                effects.chop_moved,
            );
            let direct_was_available = [Clue::Suit(identity.suit), Clue::Rank(identity.rank)]
                .into_iter()
                .any(|direct| {
                    let touched = context.before.hands[player.index()]
                        .iter()
                        .copied()
                        .filter(|candidate| {
                            context
                                .historical
                                .identity(*candidate)
                                .is_some_and(|known| direct.matches(known))
                        })
                        .collect::<Vec<_>>();
                    focus(
                        &context.before.hands[player.index()],
                        &touched,
                        chop(&context.before.hands[player.index()], &gotten),
                        &gotten,
                    ) == Some(*card)
                });
            if direct_was_available
                && let Some(second) = finesse_position_id(&hands[target.index()], &gotten, 1)
            {
                effects.forced_playable.insert(second);
                push_signal(
                    effects.signals,
                    entry,
                    *player,
                    Some(target),
                    HGroupMoveKind::DoubleEjection,
                    vec![second],
                    context.historical.identity(second),
                );
            }
        }
    } else if !successful {
        // Source: https://hanabi.github.io/extras/chop-moves/#the-misplay-chop-move
        let origin = effects
            .clues
            .iter()
            .rev()
            .find(|clue| clue.target == *player && clue.focus == *card);
        if let Some(origin) = origin {
            let hand = &context.before.hands[player.index()];
            if let Some(position) = hand.iter().position(|candidate| *candidate == *card) {
                let kept = origin
                    .new_non_focus
                    .iter()
                    .copied()
                    .chain(core::iter::once(origin.focus))
                    .collect::<CardSet>();
                let moved = hand[..position]
                    .iter()
                    .rev()
                    .copied()
                    .filter(|candidate| !kept.contains(candidate))
                    .collect::<Vec<_>>();
                effects.chop_moved.extend(moved.iter().copied());
                if !moved.is_empty() {
                    push_signal(
                        effects.signals,
                        entry,
                        *player,
                        Some(*player),
                        HGroupMoveKind::MisplayChopMove,
                        moved,
                        None,
                    );
                }
            }
        }
    }
}

/// Extras a discard can carry.
pub(super) fn apply_extra_discard_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
    player: PlayerId,
    card: CardId,
    identity: Card,
) {
    let entry = context.entry;
    let (player, card, identity) = (&player, &card, &identity);
    let prior_same_one = identity.rank == Rank::One
        && is_playable_at(context.before.stack_heights, *identity)
        && view.history.iter().any(|prior| {
            prior.turn < entry.turn
                && matches!(
                    prior.event,
                    ObservedEvent::Discarded {
                        player: prior_player,
                        identity: prior_identity,
                        ..
                    } if prior_player == *player && prior_identity == *identity
                )
        });
    if prior_same_one {
        // https://hanabi.github.io/extras/miscellaneous/#the-elimination-rewrite-for-1s
        push_signal(
            effects.signals,
            entry,
            *player,
            Some(*player),
            HGroupMoveKind::EliminationRewrite,
            context.after.hands[player.index()].clone(),
            Some(*identity),
        );
    }
    if effects.signals.iter().any(|signal| {
        signal.turn < entry.turn
            && signal.kind == HGroupMoveKind::PromiseClue
            && signal.cards.contains(card)
    }) {
        push_signal(
            effects.signals,
            entry,
            *player,
            Some(*player),
            HGroupMoveKind::PromiseDiscard,
            vec![*card],
            context.historical.identity(*card),
        );
    }
}
