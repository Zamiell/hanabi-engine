//! End-game positional recognition.
//! <https://hanabi.github.io/level-8/>

use super::{
    ConnectionObligation, HGroupConnectionKind, HGroupMoveKind, HGroupRuleEffects,
    HGroupTurnContext, ObservedEvent, PlayerView, PromiseId, chop, is_playable_at, protected_cards,
    push_signal, was_clued_before,
};

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(in crate::h_group) fn apply_positional_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
) {
    // Sources: https://hanabi.github.io/level-8/#the-positional-discard-indicating-a-play-with-a-discard
    // https://hanabi.github.io/level-8/#the-positional-misplay-indicating-a-play-with-a-misplay
    // https://hanabi.github.io/level-8/#the-double-positional-misplay-indicating-two-plays-with-a-misplay
    let entry = context.entry;
    let hands = context.after.hands;
    let historical_deck_size = context.after.deck_size;
    let stack_heights = context.after.stack_heights;
    let explicitly_clued = effects.explicitly_clued;
    let invisibly_clued = &*effects.invisibly_clued;
    let chop_moved = &*effects.chop_moved;
    let actor_saw_normal_discard = context.actor_before.normal_chop_discard;
    let pending = &mut *effects.pending;
    let forced_playable = &mut *effects.forced_playable;
    let signals = &mut *effects.signals;
    if matches!(entry.event, ObservedEvent::Clued { .. }) {
        crate::h_group::distribution::recognize(context, view, effects);
        return;
    }
    let (player, card, is_misplay) = match &entry.event {
        ObservedEvent::Discarded { player, card, .. } => (*player, *card, false),
        ObservedEvent::Played {
            player,
            card,
            successful: false,
            ..
        } => (*player, *card, true),
        _ => return,
    };
    if historical_deck_size > view.hands.len()
        || context.before.already_playing.contains(&card)
        || context.before.forced_playable.contains(&card)
        || was_clued_before(view, entry.turn, card)
        || invisibly_clued.contains(&card)
        || chop_moved.contains(&card)
        || actor_saw_normal_discard
    {
        // A Positional Discard has to be an otherwise-unexplained discard
        // from an ordinary unknown slot. Discarding a directly clued,
        // conventionally clued, or formerly chop-moved card already has a
        // natural interpretation (most commonly, disposing of known trash).
        // It therefore cannot also promise a matching-slot blind play.
        return;
    }
    let gotten = protected_cards(explicitly_clued, invisibly_clued, chop_moved);
    let ordinary_chop = chop(&context.before.hands[player.index()], &gotten) == Some(card);
    if !is_misplay && ordinary_chop {
        // An expected chop discard is ordinary; it cannot simultaneously
        // communicate a Positional Discard to the matching slot.
        return;
    }
    let indicated_slot = hands[player.index()]
        .iter()
        .filter(|candidate| candidate.index() < card.index())
        .count();
    let visible_targets = player
        .players_after(hands.len())
        .filter_map(|target| {
            let card = hands[target.index()].get(indicated_slot).copied()?;
            let playable = crate::h_group::sight_of(view, card)
                .is_seen_as(|identity| is_playable_at(stack_heights, identity));
            playable.then_some((target, card))
        })
        .collect::<Vec<_>>();
    // If another player's matching card is visibly playable, that public
    // recipient resolves the positional message. An observer cannot promote
    // their own hidden matching slot past that known target merely because it
    // might also be playable. Only infer the hidden observer as the target
    // when no visible matching play exists.
    let hidden_observer = hands[view.observer.index()]
        .get(indicated_slot)
        .copied()
        .map(|card| (view.observer, card));
    let double = is_misplay && !ordinary_chop;
    let mut targets = if double {
        visible_targets
            .into_iter()
            .rev()
            .take(2)
            .collect::<Vec<_>>()
    } else {
        visible_targets
            .into_iter()
            .next_back()
            .into_iter()
            .collect::<Vec<_>>()
    };
    if targets.is_empty() {
        targets.extend(hidden_observer);
    }
    if targets.is_empty() {
        return;
    }
    let indicated_cards = targets.iter().map(|(_, card)| *card).collect::<Vec<_>>();
    for (target, indicated) in &targets {
        forced_playable.insert(*indicated);
        if let Some(identity) = view.identity(*indicated) {
            pending.start(
                entry.turn,
                ConnectionObligation {
                    promise: PromiseId::UNASSIGNED,
                    actor: *target,
                    cards: vec![*indicated],
                    expected: identity,
                    focus_identity: identity,
                    kind: HGroupConnectionKind::Finesse,
                    focus: *indicated,
                    step: 0,
                },
            );
        }
    }
    push_signal(
        signals,
        entry,
        player,
        targets.first().map(|(target, _)| *target),
        if double {
            HGroupMoveKind::DoublePositionalMisplay
        } else if is_misplay {
            HGroupMoveKind::PositionalMisplay
        } else {
            HGroupMoveKind::PositionalDiscard
        },
        indicated_cards,
        targets
            .first()
            .and_then(|(_, indicated)| view.identity(*indicated)),
    );
}
