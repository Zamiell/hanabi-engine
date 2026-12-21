use super::{
    HGroupConnectionKind, HGroupMoveKind, HGroupRuleEffects, HGroupTurnContext, IdentitySet,
    ObservedEvent, PlayerId, PlayerView, chop, is_playable_at, is_trash_at, protected_cards,
    push_signal, same_turn_signal, was_clued_before,
};

pub(in crate::h_group) fn apply_trash_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
) {
    // Sources: https://hanabi.github.io/level-14/#the-trash-push
    // https://hanabi.github.io/level-14/#the-trash-finesse
    // https://hanabi.github.io/level-14/#the-reverse-trash-finesse
    // https://hanabi.github.io/level-14/#the-trash-bluff
    let entry = context.entry;
    let hands = context.after.hands;
    let stack_heights = context.after.stack_heights;
    match &entry.event {
        ObservedEvent::Clued {
            giver,
            target,
            clue,
            touched,
            ..
        } if !touched.is_empty()
            && touched.iter().all(|card| {
                let identities = IdentitySet::from_facts(context.after.facts[card.index()]);
                crate::h_group::sight_of(view, *card)
                    .is_seen_as(|identity| is_trash_at(stack_heights, identity))
                    || identities.all_nonempty(|identity| is_trash_at(stack_heights, identity))
            }) =>
        {
            let hand = &hands[target.index()];
            // Post-event rule dispatch runs after the physical clue has added
            // every touched card to `explicitly_clued`. Trash Push semantics,
            // however, depend on whether the trash was chop immediately
            // before the clue. Reconstruct that prior protected set without
            // erasing cards that were already explicitly or invisibly gotten.
            let mut explicitly_clued_before = effects.explicitly_clued.clone();
            for card in touched {
                if !was_clued_before(view, entry.turn, *card) {
                    explicitly_clued_before.remove(card);
                }
            }
            let gotten_before = protected_cards(
                &explicitly_clued_before,
                effects.invisibly_clued,
                effects.chop_moved,
            );
            let last_touch = hand.iter().rposition(|card| touched.contains(card));
            let focus = chop(hand, &gotten_before).filter(|card| touched.contains(card));
            let no_intervening_chop_move = last_touch.is_some_and(|last| {
                hand[..=last]
                    .iter()
                    .all(|card| gotten_before.contains(card) || touched.contains(card))
            });
            if let Some(focus) = focus.filter(|_| no_intervening_chop_move) {
                // A known-trash clue is a Trash Push only when the trash
                // itself is on chop. Off-chop trash retains the lower-level
                // Trash Chop Move meaning and moves every intervening card.
                // Sources:
                // - https://hanabi.github.io/level-4/#the-trash-chop-move-tcm
                // - https://hanabi.github.io/level-14/#the-trash-push
                push_signal(
                    effects.signals,
                    entry,
                    *giver,
                    Some(*target),
                    HGroupMoveKind::TrashPush,
                    vec![focus],
                    view.identity(focus),
                );
                if let Some(position) = last_touch
                    && let Some(pushed) = hand[position + 1..]
                        .iter()
                        .copied()
                        .find(|card| !gotten_before.contains(card))
                {
                    effects.chop_moved.insert(pushed);
                    if touched.iter().all(|card| {
                        IdentitySet::from_facts(context.after.facts[card.index()])
                            .iter()
                            .all(|identity| is_trash_at(stack_heights, identity))
                    }) && crate::h_group::sight_of(view, pushed)
                        .may_be(|identity| is_playable_at(stack_heights, identity))
                    {
                        effects.forced_playable.insert(pushed);
                    }
                }
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_lines)]
pub(in crate::h_group) fn apply_trash_connection_refinements(
    context: &HGroupTurnContext<'_>,
    effects: &mut HGroupRuleEffects<'_>,
) {
    // Sources:
    // - https://hanabi.github.io/level-14/#the-trash-push-prompt--the-trash-push-finesse
    // - https://hanabi.github.io/level-14/#the-trash-finesse
    // - https://hanabi.github.io/level-14/#the-reverse-trash-finesse
    // - https://hanabi.github.io/level-14/#the-forced-gentlemans-discard-chop-move
    // - https://hanabi.github.io/level-14/#the-trash-bluff
    let entry = context.entry;
    if let ObservedEvent::Discarded {
        player,
        card,
        identity,
    } = entry.event
    {
        let forced_gentleman = is_playable_at(context.before.stack_heights, identity)
            && effects
                .signals
                .of_kind(HGroupMoveKind::ReverseTrashFinesse)
                .rev()
                .any(|signal| {
                    signal.turn < entry.turn
                        && signal.target == Some(player)
                        && signal.cards.contains(&card)
                });
        if forced_gentleman {
            if let Some(position) = context.before.hands[player.index()]
                .iter()
                .position(|candidate| *candidate == card)
            {
                effects.chop_moved.extend(
                    context.before.hands[player.index()][..position]
                        .iter()
                        .copied(),
                );
            }
            push_signal(
                effects.signals,
                entry,
                player,
                Some(player),
                HGroupMoveKind::ForcedGentlemansDiscardChopMove,
                vec![card],
                None,
            );
        }
        return;
    }
    let ObservedEvent::Clued {
        giver,
        target,
        touched,
        ..
    } = &entry.event
    else {
        return;
    };
    let Some(trash_focus) = effects
        .signals
        .iter()
        .rev()
        .find(|signal| signal.turn == entry.turn && signal.kind == HGroupMoveKind::TrashPush)
        .and_then(|signal| signal.cards.first())
        .copied()
    else {
        return;
    };
    let connection = effects
        .pending
        .iter()
        .find(|connection| connection.focus == trash_focus || touched.contains(&connection.focus));
    let Some(connection) = connection else {
        return;
    };
    let player_count = context.after.hands.len();
    let distance = |player: PlayerId| giver.seat_distance(player, player_count);
    let reverse = distance(connection.actor) > distance(*target);
    let bluff = same_turn_signal(effects.signals, entry.turn, HGroupMoveKind::Bluff);
    let exact_connection = match connection.kind {
        HGroupConnectionKind::Prompt => HGroupMoveKind::TrashPushPrompt,
        HGroupConnectionKind::Finesse => HGroupMoveKind::TrashPushFinesse,
    };
    for kind in [
        Some(HGroupMoveKind::TrashFinesse),
        Some(exact_connection),
        reverse.then_some(HGroupMoveKind::ReverseTrashFinesse),
        bluff.then_some(HGroupMoveKind::TrashBluff),
    ]
    .into_iter()
    .flatten()
    {
        push_signal(
            effects.signals,
            entry,
            *giver,
            Some(connection.actor),
            kind,
            connection
                .cards
                .iter()
                .copied()
                .chain(core::iter::once(trash_focus))
                .collect(),
            None,
        );
    }
    if reverse && !effects.discard_now.contains(&trash_focus) {
        effects.discard_now.push(trash_focus);
    }
    if let Some(position) = context.before.hands[target.index()]
        .iter()
        .position(|card| *card == trash_focus)
    {
        effects.chop_moved.extend(
            context.before.hands[target.index()][..position]
                .iter()
                .copied(),
        );
    }
}
