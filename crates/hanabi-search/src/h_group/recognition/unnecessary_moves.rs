//! Unnecessary Move recognition.
//! <https://hanabi.github.io/level-24/>

use super::{
    Clue, HGroupMoveKind, HGroupRuleEffects, HGroupTurnContext, IdentitySet, ObservedEvent,
    PlayerView, chop, finesse_position_id, focus, is_playable_at, is_trash_at, protected_cards,
    push_signal, same_turn_signal, was_clued_before,
};
use crate::h_group::interpretation_resolution::supersedes;

#[allow(clippy::too_many_lines)]
/// Resolve the extra Ignition immediately: it can precede the Trash Push.
/// <https://hanabi.github.io/level-24/#unnecessary-moves-with-known-trash--ignition>
fn apply_unnecessary_trash_push_at_clue(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
) {
    let entry = context.entry;
    let ObservedEvent::Clued {
        giver,
        target,
        touched,
        ..
    } = &entry.event
    else {
        return;
    };
    if !same_turn_signal(effects.signals, entry.turn, HGroupMoveKind::TrashPush)
        || !touched.iter().all(|card| {
            IdentitySet::from_facts(context.after.facts[card.index()])
                .iter()
                .all(|identity| is_trash_at(context.before.stack_heights, identity))
        })
        || touched
            .iter()
            .any(|card| was_clued_before(view, entry.turn, *card))
        || same_turn_signal(effects.signals, entry.turn, HGroupMoveKind::FixClue)
    {
        return;
    }
    let hand = &context.after.hands[target.index()];
    let Some(last) = hand.iter().rposition(|card| touched.contains(card)) else {
        return;
    };
    let Some(pushed) = hand[last + 1..].iter().copied().find(|card| {
        !effects.explicitly_clued.contains(card) && !effects.invisibly_clued.contains(card)
    }) else {
        return;
    };
    let Some(identity) = context
        .historical
        .identity(pushed)
        .filter(|identity| is_playable_at(context.before.stack_heights, *identity))
    else {
        return;
    };
    let mut gotten = protected_cards(
        effects.explicitly_clued,
        effects.invisibly_clued,
        effects.chop_moved,
    );
    gotten.remove(&pushed);
    for card in touched {
        gotten.remove(card);
    }
    let direct_available = [Clue::Suit(identity.suit), Clue::Rank(identity.rank)]
        .iter()
        .any(|clue| {
            let direct_touched = hand
                .iter()
                .copied()
                .filter(|card| {
                    context
                        .historical
                        .identity(*card)
                        .is_some_and(|known| clue.matches(known))
                })
                .collect::<Vec<_>>();
            focus(hand, &direct_touched, chop(hand, &gotten), &gotten) == Some(pushed)
                && direct_touched.iter().all(|card| {
                    context
                        .historical
                        .identity(*card)
                        .is_some_and(|known| !is_trash_at(context.before.stack_heights, known))
                })
        });
    if !direct_available {
        return;
    }
    let first = giver.next_player(context.after.hands.len());
    let first_loaded = context.before.hands[first.index()].iter().any(|card| {
        context.before.already_playing.contains(card)
            && context
                .historical
                .identity(*card)
                .is_some_and(|known| is_playable_at(context.before.stack_heights, known))
    });
    let ignited_player = if first == *target || first_loaded {
        giver
            .players_after(context.after.hands.len())
            .rev()
            .find_map(|player| {
                if player == *target {
                    return None;
                }
                let card = finesse_position_id(&context.after.hands[player.index()], &gotten, 0)?;
                context
                    .historical
                    .identity(card)
                    .is_some_and(|known| is_playable_at(context.before.stack_heights, known))
                    .then_some(player)
            })
    } else {
        Some(first)
    };
    let Some(player) = ignited_player else {
        return;
    };
    let Some(card) = finesse_position_id(&context.after.hands[player.index()], &gotten, 0) else {
        return;
    };
    if context
        .historical
        .identity(card)
        .is_some_and(|identity| !is_playable_at(context.before.stack_heights, identity))
    {
        return;
    }
    for superseded in effects.signals.iter().filter(|signal| {
        signal.turn == entry.turn && supersedes(HGroupMoveKind::UnnecessaryIgnition, signal.kind)
    }) {
        effects
            .forced_playable
            .retain(|card| !superseded.cards.contains(card));
    }
    effects.forced_playable.insert(card);
    push_signal(
        effects.signals,
        entry,
        *giver,
        Some(player),
        HGroupMoveKind::UnnecessaryIgnition,
        vec![card],
        None,
    );
    push_signal(
        effects.signals,
        entry,
        *giver,
        Some(*target),
        HGroupMoveKind::UnnecessaryMove,
        vec![pushed],
        Some(identity),
    );
}

#[allow(clippy::too_many_lines)]
pub(in crate::h_group) fn apply_unnecessary_move_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
) {
    if matches!(context.entry.event, ObservedEvent::Clued { .. }) {
        apply_unnecessary_trash_push_at_clue(context, view, effects);
        return;
    }
    // Sources:
    // - https://hanabi.github.io/level-24/#trash-finesses-and-trash-bluffs-are-always-unnecessary
    // - https://hanabi.github.io/level-24/#unnecessary-moves-with-known-trash--ignition
    // - https://hanabi.github.io/level-24/#unnecessary-moves-with-unknown-trash-off-chop--chop-move
    // - https://hanabi.github.io/level-24/#unnecessary-moves-with-unknown-trash-on-chop--trash-push
    let entry = context.entry;
    let ObservedEvent::Played {
        player,
        card,
        identity,
        successful: true,
    } = &entry.event
    else {
        return;
    };
    if was_clued_before(view, entry.turn, *card) {
        return;
    }
    let Some(connection) = effects.signals.iter().rev().find(|signal| {
        (signal.turn < entry.turn
            || (signal.turn == entry.turn && signal.kind == HGroupMoveKind::UnknownTrashDischarge))
            && signal.cards.contains(card)
            && matches!(
                signal.kind,
                HGroupMoveKind::Finesse
                    | HGroupMoveKind::ReverseFinesse
                    | HGroupMoveKind::SelfFinesse
                    | HGroupMoveKind::LayeredFinesse
                    | HGroupMoveKind::Bluff
                    | HGroupMoveKind::Discharge
                    | HGroupMoveKind::UnknownTrashDischarge
                    | HGroupMoveKind::UnknownDupeDischarge
                    | HGroupMoveKind::Ejection
                    | HGroupMoveKind::FiveColorEjection
            )
    }) else {
        return;
    };
    let Some(origin) = effects
        .clues
        .iter()
        .rev()
        .find(|clue| {
            clue.turn == connection.turn
                || (connection.turn == entry.turn
                    && connection.kind == HGroupMoveKind::UnknownTrashDischarge
                    && clue.turn.saturating_add(1) == entry.turn)
        })
        .cloned()
    else {
        return;
    };
    let side_benefit = origin.new_non_focus.iter().copied().any(|extra| {
        context
            .historical
            .identity(extra)
            .is_some_and(|known| !is_trash_at(origin.stack_heights, known))
    }) || effects.signals.iter().any(|signal| {
        signal.turn == origin.turn
            && matches!(
                signal.kind,
                HGroupMoveKind::FixClue
                    | HGroupMoveKind::DuplicitousValue
                    | HGroupMoveKind::DuplicitousTempo
            )
    });
    if side_benefit {
        return;
    }

    let gotten = protected_cards(
        effects.explicitly_clued,
        effects.invisibly_clued,
        effects.chop_moved,
    );
    let direct_play_available = [Clue::Suit(identity.suit), Clue::Rank(identity.rank)]
        .into_iter()
        .any(|direct| {
            let hand = &context.before.hands[player.index()];
            let touched = hand
                .iter()
                .copied()
                .filter(|candidate| {
                    context
                        .historical
                        .identity(*candidate)
                        .is_some_and(|known| direct.matches(known))
                })
                .collect::<Vec<_>>();
            focus(hand, &touched, chop(hand, &gotten), &gotten) == Some(*card)
        });
    // Only Trash Finesses/Bluffs are automatically unnecessary. A Discharge
    // also has a trash focus, but still needs the direct-clue alternative.
    let trash_finesse_or_bluff = matches!(
        connection.kind,
        HGroupMoveKind::Finesse
            | HGroupMoveKind::ReverseFinesse
            | HGroupMoveKind::SelfFinesse
            | HGroupMoveKind::LayeredFinesse
            | HGroupMoveKind::Bluff
    ) && context
        .historical
        .identity(origin.focus)
        .is_some_and(|known| is_trash_at(origin.stack_heights, known));
    let discharge_or_ejection = matches!(
        connection.kind,
        HGroupMoveKind::Discharge
            | HGroupMoveKind::UnknownTrashDischarge
            | HGroupMoveKind::UnknownDupeDischarge
            | HGroupMoveKind::Ejection
            | HGroupMoveKind::FiveColorEjection
    );
    // An ordinary Finesse is the direct meaning of its Play Clue; the Level
    // 24 transform applies to fancy trash moves and discharge/ejection
    // substitutes, not to every connection whose card could be clued later.
    if !(trash_finesse_or_bluff || discharge_or_ejection && direct_play_available) {
        return;
    }

    let recipient_knew_trash = effects.signals.iter().any(|signal| {
        signal.turn == origin.turn
            && signal.kind == HGroupMoveKind::TrashPush
            && signal.cards.contains(&origin.focus)
    });
    let (kind, affected) = if recipient_knew_trash {
        let actor = origin.giver.next_player(context.after.hands.len());
        let target = if actor == *player {
            origin
                .giver
                .players_after(context.after.hands.len())
                .rev()
                .find_map(|candidate| {
                    let card =
                        finesse_position_id(&context.after.hands[candidate.index()], &gotten, 0)?;
                    context
                        .historical
                        .identity(card)
                        .is_some_and(|known| is_playable_at(context.before.stack_heights, known))
                        .then_some(card)
                })
        } else {
            finesse_position_id(&context.after.hands[actor.index()], &gotten, 0)
        };
        let Some(ignited) = target else {
            return;
        };
        effects.forced_playable.insert(ignited);
        (HGroupMoveKind::UnnecessaryIgnition, vec![ignited])
    } else {
        let hand = &context.before.hands[origin.target.index()];
        let Some(position) = hand.iter().position(|candidate| *candidate == origin.focus) else {
            return;
        };
        if origin.focus_was_chop {
            let Some(pushed) = hand.get(position + 1).copied() else {
                return;
            };
            // Level 24 adds the Trash Push response before disposal of the
            // discharged focus. Its Level-16 discard instruction must not
            // preempt the extra blind play and consume this turn instead.
            effects.discard_now.retain(|card| *card != origin.focus);
            effects.forced_playable.insert(pushed);
            (HGroupMoveKind::UnnecessaryTrashPush, vec![pushed])
        } else {
            let moved = hand[..position]
                .iter()
                .rev()
                .copied()
                .filter(|candidate| !gotten.contains(candidate))
                .collect::<Vec<_>>();
            if moved.is_empty() {
                return;
            }
            effects.chop_moved.extend(moved.iter().copied());
            (HGroupMoveKind::UnnecessaryChopMove, moved)
        }
    };
    push_signal(
        effects.signals,
        entry,
        *player,
        Some(origin.target),
        kind,
        affected,
        // These are the newly pushed/ignited/chop-moved cards, not the
        // card that was just played. Its revealed identity must not become
        // an exact identity claim on these different, still-unknown cards.
        // https://hanabi.github.io/level-24/
        None,
    );
    push_signal(
        effects.signals,
        entry,
        *player,
        Some(origin.target),
        HGroupMoveKind::UnnecessaryMove,
        vec![origin.focus],
        None,
    );
}
