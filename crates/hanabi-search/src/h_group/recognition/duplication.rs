//! Duplication recognition.
//! <https://hanabi.github.io/level-17/>

use super::{
    ConnectionTransitionReason, HGroupMoveKind, HGroupRuleEffects, HGroupTurnContext, IdentitySet,
    ObservedEvent, PlayerView, is_trash_at, push_signal, was_clued_before,
};

#[expect(clippy::too_many_lines)]
pub(in crate::h_group) fn apply_duplication_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
) {
    // Sources:
    // - https://hanabi.github.io/level-17/#the-duplicitous-value-clue
    // - https://hanabi.github.io/level-17/#the-duplicitous-blind-play
    // - https://hanabi.github.io/level-17/#the-duplicitous-tempo-clue
    // - https://hanabi.github.io/level-17/#the-assisted-trash-chop-move
    // - https://hanabi.github.io/level-17/#the-time-travel-chop-move-direct-form
    // - https://hanabi.github.io/level-17/#the-time-travel-chop-move-blind-play-form
    let entry = context.entry;
    match &entry.event {
        ObservedEvent::Clued {
            giver,
            target,
            touched,
            ..
        } => {
            let duplicated = touched.iter().find_map(|card| {
                let identity = context.historical.identity(*card)?;
                context
                    .after
                    .hands
                    .iter()
                    .flatten()
                    .copied()
                    .any(|other| {
                        other != *card
                            && effects.explicitly_clued.contains(&other)
                            && context.historical.identity(other) == Some(identity)
                    })
                    .then_some((*card, identity))
            });
            if let Some((card, identity)) = duplicated {
                push_signal(
                    effects.signals,
                    entry,
                    *giver,
                    Some(*target),
                    HGroupMoveKind::Duplication,
                    vec![card],
                    Some(identity),
                );
            }
        }
        ObservedEvent::Played {
            player,
            card,
            identity,
            successful: true,
        } => {
            let direct = effects.clues.iter().rev().find(|clue| clue.focus == *card);
            let blind_signal = effects.signals.iter().rev().find(|signal| {
                let kind_matches = if signal.turn < entry.turn {
                    signal.kind.is_bluff()
                        || matches!(
                            signal.kind,
                            HGroupMoveKind::Finesse
                                | HGroupMoveKind::ReverseFinesse
                                | HGroupMoveKind::SelfFinesse
                                | HGroupMoveKind::LayeredFinesse
                        )
                } else {
                    // The clue's recipient may only read the Bluff now that
                    // this play reveals it.
                    signal.kind == HGroupMoveKind::Bluff
                };
                kind_matches && signal.cards.contains(card)
            });
            let origin = direct.or_else(|| {
                let signal = blind_signal?;
                if signal.turn < entry.turn {
                    effects.clue_at(signal.turn)
                } else {
                    effects
                        .clues
                        .iter()
                        .rev()
                        .find(|clue| signal.cards.contains(&clue.focus))
                }
            });
            let Some(origin) = origin.cloned() else {
                return;
            };

            let gotten = effects.gotten();
            let duplicate_is_gotten = context.after.hands.iter().flatten().copied().any(|other| {
                let is_trash_chop_move_focus = effects.clues.iter().any(|clue| {
                    clue.focus == other
                        && effects.signals.iter().any(|signal| {
                            signal.turn == clue.turn && signal.kind == HGroupMoveKind::TrashChopMove
                        })
                });
                other != *card
                    // A connector hypothesized by this very clue is not an
                    // older secured duplicate. Its alternative branch cannot
                    // make the clue retroactively zero-value when the direct
                    // focus plays (and trigger a Time Travel Chop Move).
                    && origin.previously_gotten.contains(&other)
                    && (effects.explicitly_clued.contains(&other)
                        || effects.invisibly_clued.contains(&other))
                    && (context.historical.identity(other) == Some(*identity)
                        || context.after.facts[other.index()].pins(*identity)
                        // The holder knows it from a completed connection
                        // (p4v0s2 #18: Donald's red 3 showed Cathy her red 4).
                        || effects.pending.demonstrated_focus_identity(other) == Some(*identity)
                        || (is_trash_chop_move_focus
                            && context.after.facts[other.index()].allows(*identity)
                            && IdentitySet::from_facts(context.after.facts[other.index()])
                            .iter()
                            .filter(|candidate| *candidate != *identity)
                            .all(|candidate| {
                                is_trash_at(context.before.stack_heights, candidate)
                                    || context.after.hands.iter().flatten().copied().any(
                                        |duplicate| {
                                            duplicate != other
                                                && gotten.contains(&duplicate)
                                                && context.historical.identity(duplicate)
                                                    == Some(candidate)
                                        },
                                    )
                            })))
            });
            if !duplicate_is_gotten {
                return;
            }

            // For a blind play the clued focus is also an extra card: it is
            // distinct from the duplicated card that just played. Level 17's
            // Duplicitous Blind-Play explicitly values saving that focus.
            // Only direct plays consume the focus itself. Reviewed p4v0s415
            // turn 31: duplicated g4 still secures Donald's newly clued p3.
            let newly_secured_focus = (direct.is_none()
                && !origin.previously_gotten.contains(&origin.focus))
            .then_some(origin.focus);
            let valuable_extra = origin
                .new_non_focus
                .iter()
                .copied()
                .chain(newly_secured_focus)
                .any(|extra| {
                    context.historical.identity(extra).map_or_else(
                        || {
                            extra == origin.focus
                                && origin
                                    .play_identities
                                    .union(origin.save_identities)
                                    .iter()
                                    .any(|candidate| !is_trash_at(origin.stack_heights, candidate))
                        },
                        |candidate| !is_trash_at(origin.stack_heights, candidate),
                    )
                });
            let filled_in = view
                .history
                .iter()
                .find_map(|history| {
                    (history.turn == origin.turn).then(|| match &history.event {
                        ObservedEvent::Clued { touched, .. } => touched.iter().any(|touched| {
                            *touched != origin.focus
                                && !origin.new_non_focus.contains(touched)
                                && was_clued_before(view, origin.turn, *touched)
                        }),
                        _ => false,
                    })
                })
                .unwrap_or(false);

            let assisted_trash = direct.is_none()
                && context
                    .historical
                    .identity(origin.focus)
                    .is_some_and(|focus_identity| {
                        is_trash_at(origin.stack_heights, focus_identity)
                    })
                && origin.new_non_focus.is_empty();
            let kind = if assisted_trash {
                HGroupMoveKind::AssistedTrashChopMove
            } else if valuable_extra {
                if direct.is_some() {
                    HGroupMoveKind::DuplicitousValue
                } else {
                    HGroupMoveKind::DuplicitousBlindPlay
                }
            } else if filled_in {
                HGroupMoveKind::DuplicitousTempo
            } else {
                HGroupMoveKind::TimeTravelChopMove
            };

            let mut affected = vec![*card];
            if matches!(
                kind,
                HGroupMoveKind::TimeTravelChopMove | HGroupMoveKind::AssistedTrashChopMove
            ) {
                let (owner, anchor) = if kind == HGroupMoveKind::AssistedTrashChopMove {
                    (origin.target, origin.focus)
                } else {
                    (*player, *card)
                };
                let hand = &context.before.hands[owner.index()];
                if let Some(position) = hand.iter().position(|candidate| *candidate == anchor) {
                    let moved = hand[..position]
                        .iter()
                        .rev()
                        .copied()
                        .filter(|candidate| !gotten.contains(candidate))
                        .collect::<Vec<_>>();
                    effects.chop_moved.extend(moved.iter().copied());
                    affected.extend(moved);
                }
            }

            effects.pending.cancel_where(
                entry.turn,
                ConnectionTransitionReason::IdentitySatisfiedElsewhere,
                |connection| connection.focus == origin.focus,
            );
            effects.already_playing.remove(&origin.focus);
            push_signal(
                effects.signals,
                entry,
                *player,
                Some(origin.target),
                kind,
                affected,
                Some(*identity),
            );
        }
        ObservedEvent::Played { .. }
        | ObservedEvent::Discarded { .. }
        | ObservedEvent::Drew { .. } => {}
    }
}
