//! Double Bluff recognition.
//! <https://hanabi.github.io/level-15/>

use super::{
    Clue, ConnectionTransitionReason, HGroupMoveKind, HGroupRuleEffects, HGroupTurnContext,
    ObservedEvent, PlayerView, Rank, bluff_play_connects, bluff_target_kind_at,
    finesse_position_id, is_playable_at, is_trash_at, push_signal, was_clued_before,
};

pub(in crate::h_group) fn apply_double_bluff_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
) {
    // Sources: https://hanabi.github.io/level-15/#the-double-bluff
    // https://hanabi.github.io/level-15/#the-hard-double-bluff
    let entry = context.entry;
    let hands = context.after.hands;
    if matches!(entry.event, ObservedEvent::Played { .. }) {
        apply_demonstrated_double_bluff(context, view, effects);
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
    let Some(identity) = touched.last().and_then(|card| view.identity(*card)) else {
        return;
    };
    let distance = usize::from(identity.rank.number())
        .saturating_sub(usize::from(context.after.stack_heights[identity.suit.index()]) + 1);
    if distance < 2 {
        return;
    }
    let first = giver.next_player(hands.len());
    let second = first.next_player(hands.len());
    if second.next_player(hands.len()) != *target {
        return;
    }
    let interpretation = effects.clues.iter().rev().find(|c| c.turn == entry.turn);
    let first_blind_plays = interpretation.and_then(|clue| clue.blind_plays_for(first, identity));
    // The first reactor must actually read a Play/Finesse, not a Save or a
    // 5 Color Ejection. A Double Bluff need not already be an ordinary Bluff:
    // its defining case is precisely a non-ordinary Bluff target.
    if bluff_target_kind_at(context.after.stack_heights, *clue, identity).is_some()
        || super::super::bluff::bluff_through_clued_cards(
            usize::from(context.after.stack_heights[identity.suit.index()]),
            identity,
            |needed| {
                hands.iter().flatten().any(|card| {
                    effects.explicitly_clued.contains(card)
                        && super::super::bluff::connector_identity_before(
                            view,
                            effects.signals.facts(),
                            *card,
                            entry.turn,
                        ) == Some(needed)
                })
            },
        )
        || interpretation.is_none_or(|clue| clue.connects_without(second, identity))
        // A Double Bluff starts with the first player's immediate blind play.
        // When that play must wait behind a Prompt on the second player, the
        // clue is an ordinary Prompt + Finesse: Donald's 4 to Cathy at p4v0s1
        // #5 Prompts Bob's blue 2, then Finesses Alice's blue 3.
        || interpretation
            .is_some_and(|clue| clue.blind_play_waits_for_prompt(first, second, identity))
        || first_blind_plays.is_none_or(|count| count == 0)
        || (matches!(clue, Clue::Suit(_))
            && identity.rank == Rank::Five
            && first_blind_plays.is_some_and(|count| count >= 2))
    {
        return;
    }
    let first_play = finesse_position_id(&hands[first.index()], effects.explicitly_clued, 0)
        .filter(|card| {
            crate::h_group::sight_of(view, *card)
                .may_be(|identity| is_playable_at(context.after.stack_heights, identity))
        });
    let second_play = finesse_position_id(&hands[second.index()], effects.explicitly_clued, 0)
        .filter(|card| {
            let mut after_first = context.after.stack_heights;
            if let Some(played) = first_play.and_then(|first| view.identity(first)) {
                after_first[played.suit.index()] = played.rank.number();
            }
            crate::h_group::sight_of(view, *card)
                .may_be(|identity| is_playable_at(after_first, identity))
        });
    if let (Some(first_play), Some(second_play)) = (first_play, second_play) {
        effects.forced_playable.insert(first_play);
        // The second player learns that their blind play is required only
        // when the first play demonstrates this clue on the following turn.
        let first_identity = view.identity(first_play);
        let second_identity = view.identity(second_play);
        let hard = first_identity
            .is_some_and(|first_identity| first_identity.suit == identity.suit)
            && second_identity.is_some_and(|second_identity| second_identity.suit == identity.suit);
        let cards = vec![first_play, second_play, touched[touched.len() - 1]];
        push_signal(
            effects.signals,
            entry,
            *giver,
            Some(*target),
            HGroupMoveKind::DoubleBluff,
            cards.clone(),
            None,
        );
        if hard {
            push_signal(
                effects.signals,
                entry,
                *giver,
                Some(*target),
                HGroupMoveKind::HardDoubleBluff,
                cards.clone(),
                None,
            );
        }
    }
}

/// Two immediate first-position plays resolve the Bluff; no third blind play
/// remains owed. Reconstruct the public evidence, not the simulator's future
/// identities. The second reactor can see the non-ordinary target after the
/// first play even when the recipient cannot yet distinguish it from a Bluff.
/// <https://hanabi.github.io/level-15/#the-double-bluff>
fn apply_demonstrated_double_bluff(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
) {
    let ObservedEvent::Played {
        player,
        card,
        identity,
        successful: true,
    } = context.entry.event
    else {
        return;
    };
    if context.before.older_play_obligations.contains(&card)
        || was_clued_before(view, context.entry.turn, card)
    {
        return;
    }
    let Some(clue) = effects.clues.iter().rev().find(|clue| {
        let offset = context.entry.turn.saturating_sub(clue.turn);
        (offset == 1 && player == clue.giver.next_player(view.hands.len()))
            || (offset == 2 && player == clue.giver.seat_after(2, view.hands.len()))
    }) else {
        return;
    };
    let first = clue.giver.next_player(view.hands.len());
    let second = first.next_player(view.hands.len());
    if second.next_player(view.hands.len()) != clue.target
        || !clue.save_identities.is_empty()
        || finesse_position_id(
            &context.before.hands[player.index()],
            effects.explicitly_clued,
            0,
        ) != Some(card)
    {
        return;
    }
    let offset = context.entry.turn - clue.turn;
    let cards = if offset == 1 {
        let facts = effects.signals.facts();
        let Some(focus_identity) = view.identity(clue.focus) else {
            return;
        };
        if is_trash_at(clue.stack_heights, focus_identity)
            || is_playable_at(clue.stack_heights, focus_identity)
            || bluff_target_kind_at(clue.stack_heights, clue.clue, focus_identity).is_some()
            || super::super::bluff::bluff_through_clued_cards(
                usize::from(clue.stack_heights[focus_identity.suit.index()]),
                focus_identity,
                |needed| {
                    context.before.hands.iter().flatten().any(|candidate| {
                        was_clued_before(view, clue.turn, *candidate)
                            && super::super::bluff::connector_identity_before(
                                view, facts, *candidate, clue.turn,
                            ) == Some(needed)
                    })
                },
            )
            || bluff_play_connects(clue.clue, identity)
        {
            return;
        }
        let Some(next_card) = finesse_position_id(
            &context.after.hands[second.index()],
            effects.explicitly_clued,
            0,
        ) else {
            return;
        };
        effects.forced_playable.insert(next_card);
        vec![card, next_card, clue.focus]
    } else {
        let Some(first_card) = effects.signals.iter().find_map(|signal| {
            // Reuse the first play's demonstrated causal link. Two unrelated
            // plays are not evidence of a Double Bluff.
            (signal.turn == clue.turn + 1
                && matches!(
                    signal.kind,
                    HGroupMoveKind::Bluff | HGroupMoveKind::DoubleBluff
                )
                && signal.cards.len() >= 2
                && signal.cards.last() == Some(&clue.focus))
            .then(|| signal.cards[0])
        }) else {
            return;
        };
        vec![first_card, card, clue.focus]
    };
    effects.pending.cancel_where(
        context.entry.turn,
        ConnectionTransitionReason::FocusInvalidated,
        |connection| connection.focus == clue.focus,
    );
    effects.already_playing.remove(&clue.focus);
    effects.forced_playable.remove(&clue.focus);
    push_signal(
        effects.signals,
        context.entry,
        clue.giver,
        Some(clue.target),
        HGroupMoveKind::DoubleBluff,
        cards,
        None,
    );
}
