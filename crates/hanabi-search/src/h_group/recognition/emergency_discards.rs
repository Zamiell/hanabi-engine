//! Emergency Discard recognition.
//! <https://hanabi.github.io/level-7/>

use super::{
    CardId, CardSet, HGroupMoveKind, HGroupProfile, HGroupRuleEffects, HGroupRuleId,
    HGroupTurnContext, IdentitySet, ObservedEvent, PlayerId, PlayerView, Rank, chop,
    is_playable_at, is_trash_at, protected_cards, push_signal, rule_enabled,
};

#[allow(clippy::too_many_lines)]
pub(in crate::h_group) fn apply_emergency_discard_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
    profile: HGroupProfile,
) {
    let trash_order_enabled = rule_enabled(profile, HGroupRuleId::TrashMoves);
    // Sources:
    // - https://hanabi.github.io/level-7/#the-scream-discard-chop-move-sdcm
    // - https://hanabi.github.io/level-7/#the-scream-discard-chop-move-with-known-trash
    // - https://hanabi.github.io/level-7/#the-shout-discard-chop-move
    // - https://hanabi.github.io/level-7/#the-generation-discard
    // - https://hanabi.github.io/level-14/#the-trash-order-chop-move-tocm
    // - https://hanabi.github.io/level-14/#the-shout-discard-order-chop-move
    let entry = context.entry;
    let ObservedEvent::Discarded {
        player,
        card,
        identity: discarded_identity,
    } = &entry.event
    else {
        return;
    };
    let hands_before = &context.before.hands;
    let hands_after = context.after.hands;
    let facts = &context.before.facts;
    let stack_heights = context.before.stack_heights;
    let explicitly_clued = effects.explicitly_clued;
    let pending_connections = &*effects.pending;
    // Emergency-discard interpretation must be reproducible from public
    // knowledge available to the discarder. Looking at convention identities
    // recovered from visible simulator truth made other players see a Scream
    // Discard that the discarder themselves could not know they performed.
    let actor_hand = &hands_before[player.index()];
    let known_playable = actor_hand.iter().any(|candidate| {
        pending_connections
            .active()
            .any(|connection| connection.actor == *player && connection.cards.contains(candidate))
            || {
                let identities = IdentitySet::from_facts(facts[candidate.index()]);
                let live_identities = identities
                    .iter()
                    .filter(|identity| !is_trash_at(stack_heights, *identity))
                    .collect::<Vec<_>>();
                let has_useful_touch = explicitly_clued.contains(candidate)
                    && !effects.signals.iter().any(|signal| {
                        signal.turn < entry.turn
                            && matches!(
                                signal.kind,
                                HGroupMoveKind::TrashPush
                                    | HGroupMoveKind::Discharge
                                    | HGroupMoveKind::UnknownTrashDischarge
                                    | HGroupMoveKind::UnknownDupeDischarge
                            )
                            && signal.cards.contains(candidate)
                    });
                identities
                    .single()
                    .is_some_and(|identity| is_playable_at(stack_heights, identity))
                    || (has_useful_touch
                        && !live_identities.is_empty()
                        && live_identities
                            .iter()
                            .all(|identity| is_playable_at(stack_heights, *identity)))
            }
    });
    let known_trash_order = actor_hand
        .iter()
        // Storage is oldest first; count skips from the leftmost (newest).
        // https://hanabi.github.io/level-14/#known-trash-discard-order
        .rev()
        .copied()
        .filter(|candidate| {
            let possibilities = IdentitySet::from_facts(facts[candidate.index()]);
            explicitly_clued.contains(candidate)
                && possibilities.all_nonempty(|identity| is_trash_at(stack_heights, identity))
        })
        .collect::<Vec<_>>();
    let known_trash_cards = known_trash_order.iter().copied().collect::<CardSet>();
    let discarded_known_trash = known_trash_cards.contains(card);
    let discarded_was_chop = context.actor_before.normal_chop_discard;
    let trash_skip = known_trash_order
        .iter()
        .position(|candidate| candidate == card)
        .filter(|skip| {
            *skip > 0
                && known_trash_order[..*skip]
                    .iter()
                    .all(|skipped| facts[skipped.index()] == facts[card.index()])
        });

    let gotten = protected_cards(
        effects.explicitly_clued,
        effects.invisibly_clued,
        effects.chop_moved,
    );
    let player_after = |distance: usize| player.seat_after(distance, hands_after.len());
    if trash_order_enabled
        && discarded_known_trash
        && !known_playable
        && let Some(skip) = trash_skip
    {
        let target = player_after(skip);
        if let Some(target_chop) = chop(&hands_after[target.index()], &gotten) {
            effects.chop_moved.insert(target_chop);
            push_signal(
                effects.signals,
                entry,
                *player,
                Some(target),
                HGroupMoveKind::TrashOrderChopMove,
                vec![target_chop],
                context.historical.identity(target_chop),
            );
        }
        return;
    }

    let shout = discarded_known_trash && known_playable;
    let scream = discarded_was_chop
        && ((known_playable && known_trash_cards.is_empty())
            || (!known_playable && !known_trash_cards.is_empty()));
    if !shout && !scream {
        return;
    }

    let next = player.next_player(hands_after.len());
    let after_next = next.next_player(hands_after.len());
    let target_chop = |target: PlayerId| chop(&hands_after[target.index()], &gotten);
    let historically_important = |candidate: CardId| {
        context
            .historical
            .identity(candidate)
            .is_none_or(|identity| {
                if is_playable_at(stack_heights, identity) {
                    return true;
                }
                let critical =
                    view.copies_removed_before(entry.turn, identity) + 1 == identity.rank.copies();
                let needed_two = identity.rank == Rank::Two
                    && !hands_after.iter().flatten().copied().any(|other| {
                        other != candidate && context.historical.identity(other) == Some(identity)
                    });
                critical || needed_two
            })
    };

    // A Generation Discard gains the only clue Bob can use to save Cathy's
    // endangered chop. It does not Chop Move Bob. This takes precedence over
    // the superficially similar Scream interpretation.
    let has_safe_action = |actor: PlayerId| {
        hands_after[actor.index()].iter().any(|candidate| {
            let possibilities = IdentitySet::from_facts(facts[candidate.index()]);
            !possibilities.is_empty()
                && (possibilities
                    .iter()
                    .all(|identity| is_playable_at(stack_heights, identity))
                    || (explicitly_clued.contains(candidate)
                        && possibilities
                            .iter()
                            .all(|identity| is_trash_at(stack_heights, identity))))
        }) || pending_connections.actor_has_active(actor)
    };
    let next_has_safe_action = has_safe_action(next);
    let after_next_has_safe_action = has_safe_action(after_next);
    let after_next_chop = target_chop(after_next);
    let after_next_is_important = after_next_chop.is_some_and(&historically_important);

    if known_playable
        && context.before.clue_tokens == 0
        && !next_has_safe_action
        && !after_next_has_safe_action
        && after_next_is_important
    {
        effects.must_clue.insert(next);
        push_signal(
            effects.signals,
            entry,
            *player,
            Some(after_next),
            HGroupMoveKind::GenerationDiscard,
            after_next_chop.into_iter().collect(),
            Some(*discarded_identity),
        );
        let cautious = after_next_chop
            .and_then(|endangered| context.historical.identity(endangered))
            .is_some_and(|endangered_identity| {
                hands_after[player.index()].iter().any(|candidate| {
                    let possibilities = IdentitySet::from_facts(facts[candidate.index()]);
                    explicitly_clued.contains(candidate)
                        && possibilities.len() > 1
                        && possibilities.contains(endangered_identity)
                })
            });
        if cautious {
            // https://hanabi.github.io/extras/discards-misplays/#the-cautious-generation-discard
            push_signal(
                effects.signals,
                entry,
                *player,
                Some(after_next),
                HGroupMoveKind::CautiousGenerationDiscard,
                after_next_chop.into_iter().collect(),
                None,
            );
        }
        return;
    }

    // An ordinary Scream is a zero-clue last resort. At one clue it is only
    // legal when the next player is locked and therefore could not safely
    // discard after receiving the warning.
    let next_locked = !hands_after[next.index()].is_empty()
        && hands_after[next.index()]
            .iter()
            .all(|candidate| gotten.contains(candidate));
    if scream && context.before.clue_tokens > 0 && !(context.before.clue_tokens == 1 && next_locked)
    {
        return;
    }

    let emergency_target = if shout && trash_order_enabled {
        trash_skip.map_or(next, |skip| player_after(skip + 1))
    } else {
        next
    };
    if let Some(target_chop) = target_chop(emergency_target)
        .filter(|candidate| shout || historically_important(*candidate))
    {
        effects.chop_moved.insert(target_chop);
        effects.must_clue.insert(emergency_target);
        push_signal(
            effects.signals,
            entry,
            *player,
            Some(emergency_target),
            if shout && trash_skip.is_some() && trash_order_enabled {
                HGroupMoveKind::TrashOrderChopMove
            } else if shout {
                HGroupMoveKind::ShoutDiscard
            } else {
                HGroupMoveKind::ScreamDiscard
            },
            vec![target_chop],
            context.historical.identity(target_chop),
        );
    }
}
