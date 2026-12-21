//! Ignition recognition.
//! <https://hanabi.github.io/level-21/>

use super::{
    Card, CardId, HGroupMoveKind, HGroupRuleEffects, HGroupTurnContext, IdentitySet, ObservedEvent,
    PlayerId, PlayerView, finesse_position_id, is_playable_at, is_trash_at, protected_cards,
    push_signal, was_clued_before,
};
use crate::h_group::interpretation_resolution::supersedes;
use hanabi_core::MAX_CLUE_TOKENS;

#[allow(clippy::too_many_lines)]
pub(in crate::h_group) fn apply_ignition_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
) {
    // Sources:
    // - https://hanabi.github.io/level-21/#double-ignition-di
    // - https://hanabi.github.io/level-21/#the-replay-double-ignition-rdi
    // - https://hanabi.github.io/level-21/#the-trash-double-ignition-tdi
    // - https://hanabi.github.io/level-21/#the-poke-double-ignition-pdi
    // - https://hanabi.github.io/level-21/#the-chop-move-ignition-cmi-with-1-card-chop-moved
    // - https://hanabi.github.io/level-21/#the-chop-move-ignition-cmi-with-2-cards-chop-moved
    // - https://hanabi.github.io/level-21/#bomb-double-ignition
    // - https://hanabi.github.io/level-21/#bomb-triple-ignition
    let entry = context.entry;
    let (giver, target, touched) = match &entry.event {
        ObservedEvent::Played {
            player,
            card,
            identity,
            successful: true,
        } => {
            apply_chop_move_ignition_response(context, view, effects, *player, *card, *identity);
            return;
        }
        ObservedEvent::Played {
            player,
            card,
            identity,
            successful: false,
        } => {
            apply_bomb_ignition(context, effects, *player, *card, *identity);
            return;
        }
        ObservedEvent::Clued {
            giver,
            target,
            touched,
            ..
        } => (giver, target, touched),
        ObservedEvent::Discarded { .. } | ObservedEvent::Drew { .. } => return,
    };
    if touched.is_empty() {
        return;
    }

    let stack_heights = context.before.stack_heights;
    let gotten = protected_cards(
        effects.explicitly_clued,
        effects.invisibly_clued,
        effects.chop_moved,
    );
    let all_previously_touched = touched
        .iter()
        .all(|card| was_clued_before(view, entry.turn, *card));
    let touched_identities = touched
        .iter()
        .map(|card| context.historical.identity(*card))
        .collect::<Option<Vec<_>>>();
    // A Replay Double Ignition re-clues a *globally known* playable card.
    // Seeing that a card is playable is not enough: Donald's 3-clued red 3
    // at p4v0s1 #26 is not known to him as red 3, so red is a Tempo Clue.
    // https://hanabi.github.io/level-21/#the-replay-double-ignition-rdi
    let globally_playable = touched_identities.as_ref().is_some_and(|identities| {
        identities
            .iter()
            .all(|identity| is_playable_at(stack_heights, *identity))
    }) && touched
        .iter()
        .all(|card| super::tempo::holder_knew_playable(context, effects, *card));
    let globally_trash = touched_identities.as_ref().is_some_and(|identities| {
        identities
            .iter()
            .all(|identity| is_trash_at(stack_heights, *identity))
    });

    let actor_locked = !context.before.hands[giver.index()].is_empty()
        && context.before.hands[giver.index()]
            .iter()
            .all(|card| gotten.contains(card));
    let end_game = context.before.deck_size <= context.before.hands.len();
    let stalling = actor_locked
        || context.before.clue_tokens == MAX_CLUE_TOKENS
        || end_game
        || effects.signals.iter().any(|signal| {
            signal.turn == entry.turn
                && matches!(
                    signal.kind,
                    HGroupMoveKind::Stall | HGroupMoveKind::FiveStall
                )
        });

    let same_turn_chop_move = effects
        .signals
        .iter()
        .find(|signal| signal.turn == entry.turn && signal.kind == HGroupMoveKind::ChopMove)
        .and_then(|signal| {
            signal.cards.iter().copied().find(|card| {
                context
                    .historical
                    .identity(*card)
                    .is_some_and(|identity| is_playable_at(stack_heights, identity))
            })
        });
    if let Some(chop_moved_playable) = same_turn_chop_move {
        let actor = giver.next_player(context.after.hands.len());
        let actor_is_occupied = effects
            .pending
            .iter()
            .any(|connection| connection.actor == actor)
            || context.after.hands[actor.index()].iter().any(|card| {
                effects.already_playing.contains(card) || effects.forced_playable.contains(card)
            });
        // A Chop Move Ignition promises an immediate blind play to the next
        // player. It has no Minimum Clue Value when that player already has a
        // pending connection or another promised play.
        if actor_is_occupied {
            return;
        }
        if let Some(ignited) = finesse_position_id(&context.after.hands[actor.index()], &gotten, 0)
        {
            effects.forced_playable.insert(ignited);
            push_signal(
                effects.signals,
                entry,
                *giver,
                Some(actor),
                HGroupMoveKind::ChopMoveIgnition,
                vec![ignited, chop_moved_playable],
                context.historical.identity(ignited),
            );
            push_signal(
                effects.signals,
                entry,
                *giver,
                Some(actor),
                HGroupMoveKind::Ignition,
                vec![ignited, chop_moved_playable],
                None,
            );
        }
        return;
    }

    let primitive_same_turn = |kind| {
        effects
            .signals
            .iter()
            .any(|signal| signal.turn == entry.turn && signal.kind == kind)
    };
    let kind = if all_previously_touched && globally_playable && !stalling {
        Some(HGroupMoveKind::ReplayDoubleIgnition)
    } else if all_previously_touched && globally_trash && !stalling {
        Some(HGroupMoveKind::PokeDoubleIgnition)
    } else if !all_previously_touched
        && globally_trash
        && end_game
        && !primitive_same_turn(HGroupMoveKind::ChopMove)
        && !primitive_same_turn(HGroupMoveKind::TrashPush)
    {
        Some(HGroupMoveKind::TrashDoubleIgnition)
    } else {
        None
    };
    let Some(kind) = kind else {
        return;
    };

    // Ignition is the complete meaning of this otherwise-useless clue. Any
    // provisional Ejection/Discharge scheduled by an earlier rule pass is an
    // apparent interpretation, not an additional play layered on top of the
    // Ignition line.
    for superseded in effects
        .signals
        .iter()
        .filter(|signal| signal.turn == entry.turn && supersedes(kind, signal.kind))
    {
        effects
            .forced_playable
            .retain(|card| !superseded.cards.contains(card));
    }

    let player_count = context.after.hands.len();
    let ordered_players = giver.players_after(player_count).collect::<Vec<_>>();
    let known_playable = |player: PlayerId| {
        context.after.hands[player.index()].iter().any(|card| {
            let identities = IdentitySet::from_facts(context.after.facts[card.index()]);
            identities.all_nonempty(|identity| is_playable_at(stack_heights, identity))
        })
    };
    let first = ordered_players
        .iter()
        .copied()
        .find(|player| !known_playable(*player));
    let Some(first) = first else {
        return;
    };
    let first_card = finesse_position_id(&context.after.hands[first.index()], &gotten, 0);
    let second = ordered_players.iter().rev().copied().find_map(|player| {
        if player == first {
            return None;
        }
        let card = finesse_position_id(&context.after.hands[player.index()], &gotten, 0)?;
        let is_playable = context
            .historical
            .identity(card)
            .is_some_and(|identity| is_playable_at(stack_heights, identity));
        (is_playable || player == view.observer).then_some((player, card))
    });
    let (Some(first_card), Some((_, second_card))) = (first_card, second) else {
        return;
    };
    // An observer cannot interpret this as two successful blind plays when
    // the mandatory first card is visibly trash. In particular, an ordinary
    // endgame trash clue must not invent a second hidden playable identity
    // merely because the second target happens to be the observer.
    if context
        .historical
        .identity(first_card)
        .is_some_and(|identity| is_trash_at(stack_heights, identity))
    {
        return;
    }

    effects.forced_playable.insert(first_card);
    effects.forced_playable.insert(second_card);
    push_signal(
        effects.signals,
        entry,
        *giver,
        Some(*target),
        kind,
        vec![first_card, second_card],
        None,
    );
    push_signal(
        effects.signals,
        entry,
        *giver,
        Some(*target),
        HGroupMoveKind::Ignition,
        vec![first_card, second_card],
        None,
    );
}
/// The Chop Moved player cannot see whether their Chop Moved card is
/// playable, so they learn of a Chop Move Ignition from its blind-play: the
/// giver's next player blind-plays an unclued card that nothing else about the
/// clue explains. The leftmost Chop Moved card is then playable.
/// <https://hanabi.github.io/level-21/#the-chop-move-ignition-cmi-with-1-card-chop-moved>
fn apply_chop_move_ignition_response(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
    player: PlayerId,
    card: CardId,
    identity: Card,
) {
    let entry = context.entry;
    let Some(clue_turn) = entry.turn.checked_sub(1) else {
        return;
    };
    let Some(ObservedEvent::Clued { giver, target, .. }) = view
        .history
        .iter()
        .find(|earlier| earlier.turn == clue_turn)
        .map(|earlier| &earlier.event)
    else {
        return;
    };
    if giver.next_player(context.after.hands.len()) != player
        || *target == player
        || effects.explicitly_clued.contains(&card)
        || effects.invisibly_clued.contains(&card)
        || effects.already_playing.contains(&card)
        || effects.forced_playable.contains(&card)
        || effects
            .pending
            .iter()
            .any(|connection| connection.cards.contains(&card) || connection.expected == identity)
    {
        return;
    }
    // An Ignition is answered from Finesse Position. A blind-play from the
    // Second Finesse Position is an Ejection, which promises nothing about
    // the Chop Moved card (p4v0s2 #35: a Trash Ejection on Bob).
    // https://hanabi.github.io/level-16/#ejections
    if finesse_position_id(
        &context.before.hands[player.index()],
        effects.explicitly_clued,
        0,
    ) != Some(card)
    {
        return;
    }
    // In a modelled perspective, a clued card the real observer would see
    // may be unknown here, hiding the promise the blind-play completes.
    let hidden_clued_card = context.after.hands.iter().enumerate().any(|(owner, hand)| {
        owner != view.observer.index()
            && hand.iter().any(|candidate| {
                effects.explicitly_clued.contains(candidate)
                    && context.historical.identity(*candidate).is_none()
            })
    });
    if hidden_clued_card {
        return;
    }
    // A blind-play that completes an earlier Finesse, Bluff, or other
    // promise is explained by that clue, not by this one.
    let explained = effects.signals.iter().any(|signal| {
        signal.turn <= clue_turn
            && signal.cards.contains(&card)
            && !matches!(
                signal.kind,
                HGroupMoveKind::ChopMoveIgnition | HGroupMoveKind::Ignition
            )
    });
    if explained {
        return;
    }
    let Some(chop_move) = effects
        .signals
        .iter()
        .find(|signal| signal.turn == clue_turn && signal.kind == HGroupMoveKind::ChopMove)
    else {
        return;
    };
    let Some(moved) = context.after.hands[target.index()]
        .iter()
        .copied()
        .find(|candidate| chop_move.cards.contains(candidate))
    else {
        return;
    };
    effects.forced_playable.insert(moved);
    push_signal(
        effects.signals,
        entry,
        *giver,
        Some(*target),
        HGroupMoveKind::ChopMoveIgnition,
        vec![card, moved],
        None,
    );
}

/// A bomb of globally known trash while cards remain in the deck is a
/// Bomb Double or Triple Ignition.
/// <https://hanabi.github.io/level-21/#bomb-double-ignition>
/// <https://hanabi.github.io/level-21/#bomb-triple-ignition>
fn apply_bomb_ignition(
    context: &HGroupTurnContext<'_>,
    effects: &mut HGroupRuleEffects<'_>,
    player: PlayerId,
    card: CardId,
    identity: Card,
) {
    let entry = context.entry;
    let globally_known_trash = is_trash_at(context.before.stack_heights, identity)
        && (effects.explicitly_clued.contains(&card) || effects.invisibly_clued.contains(&card));
    // Positional Misplays are the ordinary end-game meaning. A known-trash
    // bomb while cards remain in the deck is instead the explicit
    // Double/Triple Ignition message.
    if !globally_known_trash || context.before.deck_size == 0 {
        return;
    }
    let gotten = protected_cards(
        effects.explicitly_clued,
        effects.invisibly_clued,
        effects.chop_moved,
    );
    let clue_form_available = context.before.clue_tokens > 0
        && context
            .before
            .hands
            .iter()
            .flatten()
            .copied()
            .any(|candidate| {
                candidate != card
                    && effects.explicitly_clued.contains(&candidate)
                    && context.historical.identity(candidate).is_some_and(|known| {
                        is_playable_at(context.before.stack_heights, known)
                            || is_trash_at(context.before.stack_heights, known)
                    })
            });
    let requested = if clue_form_available { 3 } else { 2 };
    let mut ignited = player
        .players_after(context.after.hands.len())
        .filter_map(|target| {
            let candidate = finesse_position_id(&context.after.hands[target.index()], &gotten, 0)?;
            context
                .historical
                .identity(candidate)
                .is_some_and(|known| is_playable_at(context.before.stack_heights, known))
                .then_some(candidate)
        })
        .collect::<Vec<_>>();
    if ignited.len() < requested {
        return;
    }
    ignited.truncate(requested);
    effects.forced_playable.extend(ignited.iter().copied());
    let exact = if requested == 3 {
        HGroupMoveKind::BombTripleIgnition
    } else {
        HGroupMoveKind::BombDoubleIgnition
    };
    push_signal(
        effects.signals,
        entry,
        player,
        None,
        exact,
        ignited.clone(),
        None,
    );
    push_signal(
        effects.signals,
        entry,
        player,
        None,
        HGroupMoveKind::Ignition,
        ignited,
        None,
    );
}
