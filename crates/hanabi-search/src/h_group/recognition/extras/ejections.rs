//! Ejection and Discharge extras.

use super::{
    CardId, Clue, HGroupMoveKind, HGroupRuleEffects, HGroupTurnContext, PlayerId, PlayerView, Rank,
    chop, finesse_position_id, focus, is_playable_at, is_trash_at, protected_cards, push_signal,
    same_turn_signal, was_clued_before,
};

/// The Ejection and Discharge extensions.
#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
pub(super) fn apply_ejection_extensions(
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
    let has_ignition_or_ejection = effects.signals.iter().any(|signal| {
        signal.turn == entry.turn
            && matches!(
                signal.kind,
                HGroupMoveKind::ReplayDoubleIgnition
                    | HGroupMoveKind::UnnecessaryIgnition
                    | HGroupMoveKind::TrashDoubleIgnition
                    | HGroupMoveKind::PokeDoubleIgnition
                    | HGroupMoveKind::ChopMoveIgnition
                    | HGroupMoveKind::TempoClue
                    | HGroupMoveKind::TempoClueChopMove
                    | HGroupMoveKind::FiveColorEjection
                    | HGroupMoveKind::UnknownTrashDischarge
                    | HGroupMoveKind::UnknownDupeDischarge
                    | HGroupMoveKind::OutOfPositionEjection
                    | HGroupMoveKind::StackedEjection
                    | HGroupMoveKind::TrashPull
            )
    });
    if !has_ignition_or_ejection {
        let interpretation = effects
            .clues
            .iter()
            .rev()
            .find(|candidate| candidate.turn == entry.turn);
        let all_previous = touched
            .iter()
            .all(|card| was_clued_before(view, entry.turn, *card));
        let all_playable = touched.iter().all(|card| {
            context
                .historical
                .identity(*card)
                .is_some_and(|known| is_playable_at(context.before.stack_heights, known))
        });
        let all_trash = touched.iter().all(|card| {
            context
                .historical
                .identity(*card)
                .is_some_and(|known| is_trash_at(context.before.stack_heights, known))
        });
        let rank_choice = matches!(clue, Clue::Rank(Rank::Two | Rank::Five))
            && interpretation.is_some_and(|meaning| {
                if !meaning.focus_was_chop {
                    return false;
                }
                // RCE relies on choosing a Save that delays the play
                // instead of a color clue that gets it played now.
                // A rank Save whose whole surviving domain is already
                // playable loses no tempo and cannot signal an Ejection.
                // Reviewed p4v0s415 turn 34: Alice's 5 is g5 or b5;
                // both are playable, so Cathy must not eject her y1.
                // https://hanabi.github.io/extras/ejections/#the-rank-choice-ejection-with-a-number-2-or-a-number-5-rce
                let possibilities = meaning.play_identities.union(meaning.save_identities);
                if possibilities
                    .all_nonempty(|identity| is_playable_at(context.before.stack_heights, identity))
                {
                    return false;
                }
                let Some(known) = context.historical.identity(meaning.focus) else {
                    return false;
                };
                if !is_playable_at(context.before.stack_heights, known) {
                    return false;
                }
                let gotten = protected_cards(
                    effects.explicitly_clued,
                    effects.invisibly_clued,
                    effects.chop_moved,
                );
                let color_touched = hands[target.index()]
                    .iter()
                    .copied()
                    .filter(|card| {
                        context
                            .historical
                            .identity(*card)
                            .is_some_and(|identity| identity.suit == known.suit)
                    })
                    .collect::<Vec<_>>();
                color_touched.len() == 1
                    && focus(
                        &hands[target.index()],
                        &color_touched,
                        chop(&hands[target.index()], &gotten),
                        &gotten,
                    ) == Some(meaning.focus)
            });
        let bad_chop_move =
            (!same_turn_signal(effects.signals, entry.turn, HGroupMoveKind::PlayClue))
                .then(|| {
                    effects.signals.iter().find(|signal| {
                        signal.turn == entry.turn
                            && signal.kind == HGroupMoveKind::ChopMove
                            && signal.cards.iter().all(|card| {
                                context.historical.identity(*card).is_some_and(|known| {
                                    is_trash_at(context.before.stack_heights, known)
                                })
                            })
                    })
                })
                .flatten();
        let trash_push = effects
            .signals
            .iter()
            .find(|signal| signal.turn == entry.turn && signal.kind == HGroupMoveKind::TrashPush);
        let pushed_identity = trash_push.and_then(|signal| {
            let focus = *signal.cards.first()?;
            let hand = &hands[target.index()];
            let position = hand.iter().position(|candidate| *candidate == focus)?;
            hand.get(position + 1)
                .and_then(|pushed| context.historical.identity(*pushed))
        });
        let trash_finesse =
            effects.signals.iter().any(|signal| {
                signal.turn == entry.turn
                    && matches!(
                        signal.kind,
                        HGroupMoveKind::Finesse
                            | HGroupMoveKind::ReverseFinesse
                            | HGroupMoveKind::LayeredFinesse
                            | HGroupMoveKind::Bluff
                    )
            }) && !same_turn_signal(effects.signals, entry.turn, HGroupMoveKind::TrashChopMove);
        let special = if rank_choice {
            Some((HGroupMoveKind::RankChoiceEjection, 1))
        } else if bad_chop_move.is_some() {
            Some((HGroupMoveKind::BadChopMoveEjection, 1))
        } else if trash_finesse
            && pushed_identity.is_some_and(|known| is_trash_at(context.before.stack_heights, known))
        {
            // https://hanabi.github.io/extras/ejections/#the-bad-trash-finesse-ejection--the-bad-trash-bluff-ejection
            Some((HGroupMoveKind::BadTrashFinesseEjection, 1))
        } else if trash_finesse
            && pushed_identity.is_some_and(|known| {
                usize::from(known.rank.number())
                    > usize::from(context.before.stack_heights[known.suit.index()]) + 2
            })
        {
            // https://hanabi.github.io/extras/ejections/#the-trash-finesse-push-ejection--the-trash-bluff-push-ejection
            Some((HGroupMoveKind::TrashFinessePushEjection, 1))
        } else if pushed_identity
            .is_some_and(|known| is_trash_at(context.before.stack_heights, known))
        {
            Some((HGroupMoveKind::TrashPushDischarge, 2))
        } else if pushed_identity.is_some_and(|known| {
            usize::from(known.rank.number())
                > usize::from(context.before.stack_heights[known.suit.index()]) + 2
        }) {
            Some((HGroupMoveKind::TrashPushEjection, 1))
        } else if all_previous
            && all_playable
            && !same_turn_signal(effects.signals, entry.turn, HGroupMoveKind::Stall)
        {
            Some((HGroupMoveKind::ReplayEjection, 1))
        } else if all_previous
            && all_trash
            && !same_turn_signal(effects.signals, entry.turn, HGroupMoveKind::Stall)
        {
            Some((HGroupMoveKind::PokeEjection, 1))
        } else if !all_previous
            && all_trash
            && !same_turn_signal(effects.signals, entry.turn, HGroupMoveKind::ChopMove)
            && !same_turn_signal(effects.signals, entry.turn, HGroupMoveKind::TrashPush)
        {
            Some((HGroupMoveKind::TrashEjection, 1))
        } else {
            None
        };
        if let Some((kind, position)) = special {
            let gotten = protected_cards(
                effects.explicitly_clued,
                effects.invisibly_clued,
                effects.chop_moved,
            );
            let actor = giver.next_player(hands.len());
            if let Some(ejected) = finesse_position_id(&hands[actor.index()], &gotten, position)
                && context
                    .historical
                    .identity(ejected)
                    .is_none_or(|known| is_playable_at(context.before.stack_heights, known))
            {
                effects.forced_playable.insert(ejected);
                let mut affected = vec![ejected];
                affected.extend(touched.iter().copied());
                push_signal(
                    effects.signals,
                    entry,
                    *giver,
                    Some(actor),
                    kind,
                    affected,
                    context.historical.identity(ejected),
                );
            }
        }
    }
}
