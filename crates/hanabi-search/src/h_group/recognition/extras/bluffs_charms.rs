//! Bluff and Charm extras: Fake Saves, Self Color Bluffs, trash Charms and the Trash Pull.

use super::{
    CardId, Clue, ConnectionTransitionReason, HGroupClueKind, HGroupMoveKind, HGroupRuleEffects,
    HGroupTurnContext, PlayerId, PlayerView, Rank, finesse_position_id, five_pulled_card,
    is_playable_at, is_trash_at, playable_at_finesse_position, push_signal,
};
use crate::h_group::interpretation_resolution::is_ignition;
use hanabi_core::MAX_CLUE_TOKENS;

/// Fake Saves, Self Color Bluffs, the trash Charms and the Trash Pull.
#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
pub(super) fn apply_bluff_and_charm_extras(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
    giver: PlayerId,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) {
    let entry = context.entry;
    let hands = context.after.hands;
    let (giver, target, clue) = (&giver, &target, &clue);
    // Sources:
    // - https://hanabi.github.io/extras/charms/#the-unknown-trash-charm-utc
    // - https://hanabi.github.io/extras/charms/#the-junk-charm-for-1s
    let current_interpretation = effects.clue_at(entry.turn);
    let fake_save = context.before.clue_tokens == 1
        && matches!(clue, Clue::Suit(_))
        && current_interpretation.is_some_and(|meaning| {
            meaning.focus_was_chop
                && !meaning.save_identities.is_empty()
                && touched
                    .iter()
                    .filter(|card| {
                        context.historical.identity(**card).is_some_and(|identity| {
                            identity.rank == Rank::Five || {
                                view.copies_removed_before(entry.turn, identity) + 1
                                    == identity.rank.copies()
                            }
                        })
                    })
                    .count()
                    >= 2
        });
    if fake_save {
        // https://hanabi.github.io/extras/save-clues/#the-fake-save
        push_signal(
            effects.signals,
            entry,
            *giver,
            Some(*target),
            HGroupMoveKind::FakeSave,
            touched.to_vec(),
            None,
        );
    }
    let gotten_for_self_bluff = effects.gotten();
    let self_color_bluff = if matches!(clue, Clue::Suit(_))
        && *target == giver.next_player(hands.len())
        && !context.after.early_game
        && context.before.clue_tokens < MAX_CLUE_TOKENS
    {
        current_interpretation
            .filter(|meaning| meaning.kind == HGroupClueKind::Play)
            .and_then(|meaning| {
                context
                    .historical
                    .identity(meaning.focus)
                    .map(|identity| (meaning, identity))
            })
            .and_then(|(meaning, identity)| {
                let distance = usize::from(identity.rank.number()).saturating_sub(
                    usize::from(context.before.stack_heights[identity.suit.index()]) + 1,
                );
                let blind = finesse_position_id(&hands[target.index()], &gotten_for_self_bluff, 0)?;
                let blind_identity = context.historical.identity(blind)?;
                (distance >= 1
                    && is_playable_at(context.before.stack_heights, blind_identity)
                    && !clue.matches(blind_identity)
                    && !effects.pending.iter().any(|connection| {
                        connection.focus == meaning.focus && connection.actor != *target
                    }))
                .then_some((meaning.focus, blind, distance))
            })
    } else {
        None
    };
    if let Some((focus, blind, distance)) = self_color_bluff {
        effects.pending.cancel_where(
            entry.turn,
            ConnectionTransitionReason::Superseded,
            |connection| connection.focus == focus,
        );
        effects.forced_playable.insert(blind);
        let mut cards = vec![blind];
        let kind = if distance >= 2 {
            let second = target.next_player(hands.len());
            if let Some(second_blind) =
                finesse_position_id(&hands[second.index()], &gotten_for_self_bluff, 0).filter(
                    |card| {
                        context.historical.identity(*card).is_some_and(|identity| {
                            is_playable_at(context.before.stack_heights, identity)
                        })
                    },
                )
            {
                effects.forced_playable.insert(second_blind);
                cards.push(second_blind);
            }
            HGroupMoveKind::SelfColorDoubleBluff
        } else {
            HGroupMoveKind::SelfColorBluff
        };
        push_signal(
            effects.signals,
            entry,
            *giver,
            Some(*target),
            kind,
            cards,
            context.historical.identity(blind),
        );
    }
    let non_focus = current_interpretation.map_or_default(|meaning| {
        touched
            .iter()
            .copied()
            .filter(|card| *card != meaning.focus)
            .collect::<Vec<_>>()
    });
    let non_focus_all_trash = !non_focus.is_empty()
        && non_focus.iter().all(|card| {
            context
                .historical
                .identity(*card)
                .is_some_and(|identity| is_trash_at(context.before.stack_heights, identity))
        });
    let ignition_already_recognized = effects
        .signals
        .iter()
        .any(|signal| signal.turn == entry.turn && is_ignition(signal.kind));
    let unknown_trash_charm = !ignition_already_recognized
        && non_focus_all_trash
        && effects.signals.iter().any(|signal| {
            signal.turn == entry.turn && signal.kind == HGroupMoveKind::UnknownTrashDischarge
        });
    let junk_charm = !ignition_already_recognized
        && non_focus_all_trash
        && *clue == Clue::Rank(Rank::One)
        && current_interpretation.is_some_and(|meaning| {
            context
                .historical
                .identity(meaning.focus)
                .is_some_and(|identity| {
                    is_playable_at(context.before.stack_heights, identity)
                        && touched
                            .iter()
                            .filter(|card| {
                                context
                                    .historical
                                    .identity(**card)
                                    .is_some_and(|other| other.suit == identity.suit)
                            })
                            .count()
                            == 1
                })
        });
    if unknown_trash_charm || junk_charm {
        for prior in effects.signals.iter().filter(|signal| {
            signal.turn == entry.turn
                && matches!(
                    signal.kind,
                    HGroupMoveKind::UnknownTrashDischarge | HGroupMoveKind::UnknownDupeDischarge
                )
        }) {
            if let Some(previous_forced) = prior.cards.first() {
                effects.forced_playable.remove(previous_forced);
            }
        }
        let gotten = effects.gotten();
        let actor = giver.next_player(hands.len());
        if let Some(charmed) = playable_at_finesse_position(
            context,
            &hands[actor.index()],
            &gotten,
            3,
            context.before.stack_heights,
            true,
        ) {
            effects.forced_playable.insert(charmed);
            push_signal(
                effects.signals,
                entry,
                *giver,
                Some(actor),
                if unknown_trash_charm {
                    HGroupMoveKind::UnknownTrashCharm
                } else {
                    HGroupMoveKind::JunkCharm
                },
                vec![charmed],
                context.historical.identity(charmed),
            );
        }
    }

    // https://hanabi.github.io/extras/pushes-pulls/#the-trash-pull
    // It is the last remaining interpretation of a known-trash clue:
    // ordinary TCM and Trash Double Ignition both take precedence.
    let all_touched_trash = !touched.is_empty()
        && touched.iter().all(|card| {
            context
                .historical
                .identity(*card)
                .is_some_and(|identity| is_trash_at(context.before.stack_heights, identity))
        });
    if all_touched_trash
        && !effects
            .signals
            .has_at_turn(entry.turn, HGroupMoveKind::TrashChopMove)
        && !effects
            .signals
            .has_at_turn(entry.turn, HGroupMoveKind::TrashDoubleIgnition)
        && !effects
            .signals
            .has_at_turn(entry.turn, HGroupMoveKind::Stall)
    {
        let gotten = effects.gotten();
        if let Some(pulled) =
            five_pulled_card(&hands[target.index()], touched, &gotten).filter(|card| {
                context
                    .historical
                    .identity(*card)
                    .is_some_and(|identity| is_playable_at(context.before.stack_heights, identity))
            })
        {
            effects.forced_playable.insert(pulled);
            push_signal(
                effects.signals,
                entry,
                *giver,
                Some(*target),
                HGroupMoveKind::TrashPull,
                vec![pulled],
                context.historical.identity(pulled),
            );
        }
    }
}
