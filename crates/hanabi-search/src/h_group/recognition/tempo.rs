use super::{
    CardId, CardSet, HGroupConnectionKind, HGroupMoveKind, HGroupProfile, HGroupRuleEffects,
    HGroupRuleId, HGroupTurnContext, IdentitySet, MAX_CLUE_TOKENS, ObservedEvent, PlayerView, Rank,
    chop, focus, is_playable_at, push_signal, rule_enabled, was_clued_before,
};

/// Whether the holder already knew this card was playable before the clue:
/// every identity their facts allow is playable, or an earlier Play clue on
/// it promised only playable identities. This separates a Tempo Clue (the
/// card was not known playable) from a Burn or a Replay Double Ignition (it
/// was). <https://hanabi.github.io/level-6/#the-tempo-clue>
/// <https://hanabi.github.io/level-21/#the-replay-double-ignition-rdi>
pub(in crate::h_group) fn holder_knew_playable(
    context: &HGroupTurnContext<'_>,
    effects: &HGroupRuleEffects<'_>,
    card: CardId,
) -> bool {
    let before = IdentitySet::from_facts(context.before.facts[card.index()]);
    (before.all_nonempty(|identity| is_playable_at(context.before.stack_heights, identity)))
        || effects.clues.iter().any(|interpretation| {
            interpretation.turn < context.entry.turn
                && interpretation.focus == card
                && !interpretation.play_identities.is_empty()
                && interpretation
                    .play_identities
                    .iter()
                    .all(|identity| is_playable_at(context.before.stack_heights, identity))
        })
}

#[allow(clippy::too_many_lines)]
pub(in crate::h_group) fn apply_tempo_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
    profile: HGroupProfile,
) {
    let extras_enabled = rule_enabled(profile, HGroupRuleId::Extras);
    // Sources:
    // - https://hanabi.github.io/level-6/#the-tempo-clue
    // - https://hanabi.github.io/level-6/#the-valuable-tempo-clue
    // - https://hanabi.github.io/level-6/#the-tempo-clue-stall-a-non-valuable-tempo-clue
    // - https://hanabi.github.io/level-6/#the-tempo-clue-chop-move-tccm
    // - https://hanabi.github.io/level-6/#chop-moves--tempo-clues
    let entry = context.entry;
    if [
        HGroupMoveKind::FiveStall,
        HGroupMoveKind::FixClue,
        HGroupMoveKind::Elimination,
    ]
    .into_iter()
    .any(|kind| effects.signals.has_at_turn(entry.turn, kind))
    {
        return;
    }
    let ObservedEvent::Clued {
        giver,
        target,
        clue,
        touched,
        ..
    } = &entry.event
    else {
        return;
    };
    if touched.is_empty()
        || touched
            .iter()
            .any(|card| !was_clued_before(view, entry.turn, *card))
    {
        // A Tempo Clue gets no new cards. In particular, an invisible Chop
        // Move does not make a card "already clued" for this definition; its
        // first physical Play Clue is still an ordinary Play Clue.
        return;
    }

    let adds_information = touched
        .iter()
        .any(|card| !context.before.facts[card.index()].has_positive_clue(*clue));
    if !adds_information {
        // A literal reclue supplies no information. Level 9 may admit it as a
        // Burn in a permitted stall situation, but it is never Tempo.
        return;
    }

    let prior_gotten = context
        .before
        .hands
        .iter()
        .flatten()
        .copied()
        .filter(|card| {
            was_clued_before(view, entry.turn, *card)
                || effects.invisibly_clued.contains(card)
                || effects.chop_moved.contains(card)
        })
        .collect::<CardSet>();
    let target_hand = &context.before.hands[target.index()];
    let Some(tempo_focus) = focus(
        target_hand,
        touched,
        chop(target_hand, &prior_gotten),
        &prior_gotten,
    ) else {
        return;
    };
    let focus_possibilities = IdentitySet::from_facts(context.after.facts[tempo_focus.index()]);
    let recipient_already_knew_playable = holder_knew_playable(context, effects, tempo_focus);
    if recipient_already_knew_playable
        || super::super::primary::prior_play_is_ready(
            tempo_focus,
            context.before.facts[tempo_focus.index()],
            context.before.stack_heights,
            effects.clues.iter().filter(|clue| clue.turn < entry.turn),
        )
    {
        // Level 6 names this a Burn, not a Tempo Clue. The Level 9 stall
        // recognizer decides whether the Burn was legal in this context.
        return;
    }
    let gets_focus_to_play = focus_possibilities
        .all_nonempty(|identity| is_playable_at(context.before.stack_heights, identity));
    if !gets_focus_to_play {
        return;
    }

    push_signal(
        effects.signals,
        entry,
        *giver,
        Some(*target),
        HGroupMoveKind::TempoClue,
        vec![tempo_focus],
        None,
    );

    let immediately_playable_clued = effects
        .already_playing
        .iter()
        .copied()
        .filter(|card| !context.before.already_playing.contains(card))
        .filter(|card| was_clued_before(view, entry.turn, *card))
        .count();
    let focus_position = target_hand
        .iter()
        .rev()
        .position(|card| *card == tempo_focus);
    let focus_cannot_be_prompted = focus_possibilities
        .iter()
        .all(|identity| identity.rank != Rank::Five)
        && focus_position.is_some_and(|position| {
            target_hand.iter().rev().take(position).any(|card| {
                was_clued_before(view, entry.turn, *card) && {
                    // A card whose identity a pending Prompt already fixes
                    // cannot take another suit's Prompt first. User ruling,
                    // p4v0s1 #20: Donald's slot-2 3 is exactly purple 3, so
                    // his red 3 can be Prompted directly.
                    let promised = effects
                        .pending
                        .iter()
                        .find(|connection| {
                            connection.actor == *target
                                && connection.kind == HGroupConnectionKind::Prompt
                                && connection.cards.first() == Some(card)
                        })
                        .map(|connection| connection.expected);
                    let possibilities = promised.map_or_else(
                        || IdentitySet::from_facts(context.before.facts[card.index()]),
                        IdentitySet::singleton,
                    );
                    !possibilities.is_empty()
                        && possibilities
                            .iter()
                            .any(|identity| !is_playable_at(context.before.stack_heights, identity))
                        && promised.is_none_or(|identity| focus_possibilities.contains(identity))
                }
            })
        });
    // Only a Locked Hand (every card clued and none known to play) is
    // unlocked; a gotten hand with a pending connection already has plays.
    // https://hanabi.github.io/level-9/#the-locked-hand-save-lhs
    let unlocks_hand = target_hand.iter().all(|card| prior_gotten.contains(card))
        && !effects
            .pending
            .iter()
            .any(|connection| connection.actor == *target && connection.focus != tempo_focus)
        && !target_hand
            .iter()
            .any(|card| *card != tempo_focus && context.before.already_playing.contains(card));
    let valuable = immediately_playable_clued >= 2 || focus_cannot_be_prompted || unlocks_hand;

    let giver_locked = context.before.hands[giver.index()]
        .iter()
        .all(|card| prior_gotten.contains(card));
    let valid_stall = effects.must_clue.contains(giver)
        || giver_locked
        || (context.before.clue_tokens == MAX_CLUE_TOKENS && entry.turn > 0)
        || context.before.deck_size <= context.before.hands.len();
    let record = |reading| crate::h_group::facts::TempoRecord {
        turn: entry.turn,
        target: *target,
        focus: tempo_focus,
        reading,
    };
    if valuable {
        effects
            .signals
            .record_tempo(record(crate::h_group::facts::TempoReading::Valuable));
    } else if valid_stall {
        effects
            .signals
            .record_tempo(record(crate::h_group::facts::TempoReading::Stall));
    }
    if !valuable && !valid_stall {
        // A receiver with every card gotten has no chop: the Chop Move skips
        // to the next player. User ruling, p4v0s1 #20.
        // https://hanabi.github.io/extras/chop-moves/#spillover-chop-move
        let spillover = extras_enabled && chop(target_hand, &prior_gotten).is_none();
        let moved_player = if spillover {
            target.next_player(context.before.hands.len())
        } else {
            *target
        };
        let moved = chop(&context.before.hands[moved_player.index()], &prior_gotten);
        effects
            .signals
            .record_tempo(record(crate::h_group::facts::TempoReading::ChopMove {
                player: moved_player,
                card: moved,
                spillover,
            }));
        if let Some(card) = moved {
            effects.chop_moved.insert(card);
            push_signal(
                effects.signals,
                entry,
                *giver,
                Some(moved_player),
                HGroupMoveKind::ChopMove,
                vec![card],
                None,
            );
            push_signal(
                effects.signals,
                entry,
                *giver,
                Some(moved_player),
                if spillover {
                    HGroupMoveKind::SpilloverChopMove
                } else {
                    HGroupMoveKind::TempoClueChopMove
                },
                vec![card],
                None,
            );
        }
    }
}
