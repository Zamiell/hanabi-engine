//! Max-level special recognizers.

use super::{
    Clue, HGroupClueKind, HGroupConnectionKind, HGroupMoveKind, HGroupRuleEffects,
    HGroupTurnContext, ObservedEvent, PlayerView, Rank, finesse_position_id,
    is_critical_save_identity, is_playable_at, protected_cards, push_signal, same_turn_signal,
};

#[allow(clippy::too_many_lines)]
pub(in crate::h_group) fn apply_max_special_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
) {
    let entry = context.entry;
    let hands = context.after.hands;
    let gotten = protected_cards(
        effects.explicitly_clued,
        effects.invisibly_clued,
        effects.chop_moved,
    );
    match &entry.event {
        ObservedEvent::Clued {
            giver,
            target,
            clue,
            touched,
            ..
        } => {
            if same_turn_signal(
                effects.signals,
                entry.turn,
                HGroupMoveKind::EliminationFinesse,
            ) && same_turn_signal(effects.signals, entry.turn, HGroupMoveKind::Bluff)
            {
                // https://hanabi.github.io/extras/special-bluffs/#the-elimination-bluff--the-elimination-layered-finesse
                push_signal(
                    effects.signals,
                    entry,
                    *giver,
                    Some(*target),
                    HGroupMoveKind::EliminationBluff,
                    touched.clone(),
                    None,
                );
            }

            if hands.len() == 5
                && same_turn_signal(
                    effects.signals,
                    entry.turn,
                    HGroupMoveKind::PestilentDoubleBluff,
                )
            {
                let third = giver.seat_after(3, hands.len());
                if let Some(card) =
                    finesse_position_id(&hands[third.index()], &gotten, 0).filter(|card| {
                        context.historical.identity(*card).is_none_or(|identity| {
                            is_playable_at(context.before.stack_heights, identity)
                        })
                    })
                {
                    // https://hanabi.github.io/extras/special-bluffs/#the-pestilent-triple-bluff
                    effects.forced_playable.insert(card);
                    push_signal(
                        effects.signals,
                        entry,
                        *giver,
                        Some(third),
                        HGroupMoveKind::PestilentTripleBluff,
                        vec![card],
                        None,
                    );
                }
            }

            if matches!(clue, Clue::Rank(_)) {
                // Only a blind-play can catch later non-connecting cards up
                // in the Finesse; a Prompted (already-clued) connector
                // cannot. https://hanabi.github.io/extras/special-finesses/#the-surreptitious-finesse
                let current_connections = effects
                    .pending
                    .iter()
                    .filter(|connection| touched.contains(&connection.focus))
                    .filter(|connection| connection.kind == HGroupConnectionKind::Finesse)
                    .cloned()
                    .collect::<Vec<_>>();
                for connection in current_connections {
                    let Some(first) = connection.cards.first() else {
                        continue;
                    };
                    let Some(position) = hands[connection.actor.index()]
                        .iter()
                        .position(|card| card == first)
                    else {
                        continue;
                    };
                    let extras = hands[connection.actor.index()][position + 1..]
                        .iter()
                        .copied()
                        .filter(|card| !gotten.contains(card))
                        .filter(|card| {
                            context.historical.identity(*card).is_some_and(|identity| {
                                identity.rank.number()
                                    < match clue {
                                        Clue::Rank(rank) => rank.number(),
                                        Clue::Suit(_) => unreachable!("rank clue checked above"),
                                    }
                                    && is_playable_at(context.before.stack_heights, identity)
                            })
                        })
                        .collect::<Vec<_>>();
                    if !extras.is_empty() {
                        // https://hanabi.github.io/extras/special-finesses/#the-surreptitious-finesse
                        effects.forced_playable.extend(extras.iter().copied());
                        push_signal(
                            effects.signals,
                            entry,
                            *giver,
                            Some(connection.actor),
                            HGroupMoveKind::SurreptitiousFinesse,
                            extras,
                            None,
                        );
                    }
                }
            }

            let current_meaning = effects
                .clues
                .iter()
                .rev()
                .find(|meaning| meaning.turn == entry.turn);
            let declined_five = touched.len() == 1
                && current_meaning.is_some_and(|meaning| {
                    meaning.focus_was_chop
                        && matches!(meaning.kind, HGroupClueKind::Save(_))
                        && context
                            .historical
                            .identity(meaning.focus)
                            .is_some_and(|identity| {
                                identity.rank != Rank::Five
                                    && is_critical_save_identity(view, identity)
                            })
                        && hands[target.index()].iter().copied().any(|card| {
                            card != meaning.focus
                                && context
                                    .historical
                                    .identity(card)
                                    .is_some_and(|identity| identity.rank == Rank::Five)
                        })
                });
            if declined_five {
                let actor = giver.next_player(hands.len());
                if let Some(card) =
                    finesse_position_id(&hands[actor.index()], &gotten, 0).filter(|card| {
                        context.historical.identity(*card).is_none_or(|identity| {
                            is_playable_at(context.before.stack_heights, identity)
                        })
                    })
                {
                    // https://hanabi.github.io/extras/special-finesses/#the-declined-5s-finesse
                    effects.forced_playable.insert(card);
                    push_signal(
                        effects.signals,
                        entry,
                        *giver,
                        Some(actor),
                        HGroupMoveKind::DeclinedFiveFinesse,
                        vec![card, touched[0]],
                        None,
                    );
                }
            }
            if matches!(clue, Clue::Rank(_))
                && current_meaning
                    .is_some_and(|meaning| matches!(meaning.kind, HGroupClueKind::Save(_)))
                && current_meaning.is_some_and(|meaning| {
                    let Some(identity) = context.historical.identity(meaning.focus) else {
                        return false;
                    };
                    let color_touched = hands[target.index()]
                        .iter()
                        .copied()
                        .filter(|card| {
                            context
                                .historical
                                .identity(*card)
                                .is_some_and(|candidate| candidate.suit == identity.suit)
                        })
                        .collect::<Vec<_>>();
                    color_touched == vec![meaning.focus]
                        && context.after.facts[meaning.focus.index()].pins(identity)
                })
            {
                // https://hanabi.github.io/extras/special-finesses/#the-rank-choice-save-finesse--the-rank-choice-save-bluff
                let actor = giver.next_player(hands.len());
                if let Some(card) =
                    finesse_position_id(&hands[actor.index()], &gotten, 0).filter(|card| {
                        context.historical.identity(*card).is_none_or(|identity| {
                            is_playable_at(context.before.stack_heights, identity)
                        })
                    })
                {
                    effects.forced_playable.insert(card);
                    push_signal(
                        effects.signals,
                        entry,
                        *giver,
                        Some(actor),
                        HGroupMoveKind::RankChoiceSaveFinesse,
                        vec![card],
                        None,
                    );
                }
            }

            let previous_tempo =
                effects
                    .signals
                    .latest(HGroupMoveKind::TempoClue)
                    .filter(|signal| {
                        signal.turn < entry.turn
                            && entry.turn.saturating_sub(signal.turn)
                                < u32::try_from(hands.len()).unwrap_or(u32::MAX)
                    });
            if same_turn_signal(effects.signals, entry.turn, HGroupMoveKind::PlayClue)
                && previous_tempo.is_some_and(|tempo| {
                    effects.pending.iter().any(|connection| {
                        Some(connection.actor) == tempo.target
                            && touched.contains(&connection.focus)
                    })
                })
            {
                // https://hanabi.github.io/extras/save-clues/#saving-playable-cards-when-the-preceding-cards-are-not-promptable
                push_signal(
                    effects.signals,
                    entry,
                    *giver,
                    Some(*target),
                    HGroupMoveKind::UnpromptablePredecessorSave,
                    touched.clone(),
                    None,
                );
            }

            if same_turn_signal(effects.signals, entry.turn, HGroupMoveKind::FixClue)
                && effects.signals.iter().any(|signal| {
                    signal.turn < entry.turn
                        && matches!(
                            signal.kind,
                            HGroupMoveKind::OutOfOrderFinesse
                                | HGroupMoveKind::SuboptimalConnection
                        )
                        && signal.target == Some(*target)
                })
            {
                // https://hanabi.github.io/extras/special-finesses/#finesses-with-a-lie-component
                push_signal(
                    effects.signals,
                    entry,
                    *giver,
                    Some(*target),
                    HGroupMoveKind::LieComponentFinesse,
                    touched.clone(),
                    None,
                );
            }
        }
        ObservedEvent::Played {
            player,
            card,
            identity,
            successful: true,
        } => {
            if same_turn_signal(effects.signals, entry.turn, HGroupMoveKind::Priority)
                && context.before.hands[player.index()]
                    .iter()
                    .copied()
                    .any(|candidate| {
                        candidate != *card
                            && effects.explicitly_clued.contains(&candidate)
                            && context.historical.identity(candidate).is_some_and(|known| {
                                known.suit == identity.suit
                                    && known.rank.number() == identity.rank.number() + 1
                            })
                    })
            {
                // https://hanabi.github.io/extras/special-finesses/#potential-priority-duplication--the-certain-priority-finesse-or-priority-certain-finesse
                push_signal(
                    effects.signals,
                    entry,
                    *player,
                    Some(*player),
                    HGroupMoveKind::CertainPriorityFinesse,
                    vec![*card],
                    None,
                );
            }

            let patch = effects.pending.iter().find_map(|connection| {
                let first = connection.cards.first().copied()?;
                let first_identity = context.historical.identity(first)?;
                (first_identity.suit == identity.suit
                    && first_identity.rank.number() == identity.rank.number() + 1
                    && is_playable_at(context.after.stack_heights, first_identity))
                .then_some((connection.actor, first))
            });
            if let Some((actor, patched)) = patch {
                // https://hanabi.github.io/extras/special-finesses/#the-patch-finesse
                effects.forced_playable.insert(patched);
                push_signal(
                    effects.signals,
                    entry,
                    *player,
                    Some(actor),
                    HGroupMoveKind::PatchFinesse,
                    vec![*card, patched],
                    None,
                );
            }
        }
        ObservedEvent::Discarded { player, card, .. } => {
            let passed = effects
                .pending
                .iter()
                .find(|connection| connection.actor == *player && !connection.cards.contains(card));
            if let Some(passed) = passed {
                let next = player.next_player(hands.len());
                if let Some(blind) =
                    finesse_position_id(&hands[next.index()], &gotten, 0).filter(|candidate| {
                        context
                            .historical
                            .identity(*candidate)
                            .is_some_and(|identity| {
                                is_playable_at(context.before.stack_heights, identity)
                            })
                    })
                {
                    // https://hanabi.github.io/extras/special-bluffs/#the-pass-bluff
                    effects.forced_playable.insert(blind);
                    push_signal(
                        effects.signals,
                        entry,
                        *player,
                        Some(next),
                        HGroupMoveKind::PassBluff,
                        vec![blind],
                        None,
                    );
                    if effects.signals.iter().any(|signal| {
                        signal.turn < entry.turn
                            && signal.kind == HGroupMoveKind::AmbiguousFinesse
                            && signal
                                .cards
                                .iter()
                                .any(|candidate| passed.cards.contains(candidate))
                    }) {
                        // https://hanabi.github.io/extras/special-finesses/#the-ambiguous-finesse-pass-back-afpb
                        push_signal(
                            effects.signals,
                            entry,
                            *player,
                            Some(passed.actor),
                            HGroupMoveKind::AmbiguousFinessePassBack,
                            passed.cards.clone(),
                            None,
                        );
                    }
                }
            }
        }
        ObservedEvent::Drew { .. }
        | ObservedEvent::Played {
            successful: false, ..
        } => {}
    }

    if hands.len() == 3 {
        for connection in effects.pending.iter() {
            let purge = hands[connection.actor.index()]
                .iter()
                .copied()
                .filter(|card| !gotten.contains(card))
                .collect::<Vec<_>>();
            if purge.len() >= 2
                && purge.iter().all(|card| {
                    context.historical.identity(*card).is_some_and(|identity| {
                        is_playable_at(context.after.stack_heights, identity)
                    })
                })
            {
                // https://hanabi.github.io/extras/special-bluffs/#the-purge-bluff-layered-bluff
                effects.forced_playable.extend(purge.iter().copied());
                push_signal(
                    effects.signals,
                    entry,
                    connection.actor,
                    Some(connection.actor),
                    HGroupMoveKind::PurgeBluff,
                    purge,
                    None,
                );
                break;
            }
        }
    }
}
