//! Phantom Playable recognition.
//! <https://hanabi.github.io/level-22/>

use super::{
    CardId, HGroupMoveKind, HGroupRuleEffects, HGroupTurnContext, IdentitySet, ObservedEvent,
    PlayerId, PlayerView, Rank, chop, finesse_position_id, is_playable_at, is_trash_at,
    protected_cards, push_signal,
};

#[allow(clippy::too_many_lines)]
pub(in crate::h_group) fn apply_phantom_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
) {
    // Sources:
    // - https://hanabi.github.io/level-22/#phantom-playable-cards
    // - https://hanabi.github.io/level-22/#the-scream-discard-for-a-phantom-playable-card
    // - https://hanabi.github.io/level-22/#the-sacrifice-discard
    // - https://hanabi.github.io/level-22/#the-echo-scream-discard-chop-move-esdcm
    // - https://hanabi.github.io/level-22/#the-composition-discard
    // - https://hanabi.github.io/level-22/#the-rebellious-discard
    let entry = context.entry;
    let ObservedEvent::Discarded {
        player,
        card,
        identity,
    } = &entry.event
    else {
        return;
    };
    let hands = context.after.hands;
    let stack_heights = context.before.stack_heights;
    let gotten = protected_cards(
        effects.explicitly_clued,
        effects.invisibly_clued,
        effects.chop_moved,
    );
    let safe_action = |actor: PlayerId| {
        hands[actor.index()].iter().any(|candidate| {
            let identities = IdentitySet::from_facts(context.after.facts[candidate.index()]);
            !identities.is_empty()
                && (identities
                    .iter()
                    .all(|candidate| is_playable_at(stack_heights, candidate))
                    || (effects.explicitly_clued.contains(candidate)
                        && identities
                            .iter()
                            .all(|candidate| is_trash_at(stack_heights, candidate))))
        })
    };
    let important = |candidate: CardId| {
        context
            .historical
            .identity(candidate)
            .is_none_or(|candidate| {
                if is_playable_at(stack_heights, candidate) {
                    return true;
                }
                view.copies_removed_before(entry.turn, candidate) + 1 == candidate.rank.copies()
                    || candidate.rank == Rank::Two
            })
    };
    let phantom = |candidate: CardId| {
        let Some(candidate_identity) = context.historical.identity(candidate) else {
            return false;
        };
        let height = stack_heights[candidate_identity.suit.index()];
        if candidate_identity.rank.number() <= height + 1 {
            return false;
        }
        let mut has_unaccounted_connector = false;
        for connector in candidate_identity.connectors(height) {
            let Some((owner, connector_card)) =
                hands.iter().enumerate().find_map(|(owner, hand)| {
                    hand.iter()
                        .copied()
                        .find(|card| context.historical.identity(*card) == Some(connector))
                        .map(|card| (owner, card))
                })
            else {
                return false;
            };
            let finesse = finesse_position_id(&hands[owner], &gotten, 0);
            if !gotten.contains(&connector_card) && finesse != Some(connector_card) {
                has_unaccounted_connector = true;
            }
        }
        has_unaccounted_connector
    };

    let same_turn_scream = effects
        .signals
        .iter()
        .find(|signal| signal.turn == entry.turn && signal.kind == HGroupMoveKind::ScreamDiscard)
        .cloned();
    if let Some(scream) = same_turn_scream {
        if scream.cards.iter().copied().any(&phantom) {
            push_signal(
                effects.signals,
                entry,
                *player,
                scream.target,
                HGroupMoveKind::PhantomPlayable,
                scream.cards.clone(),
                None,
            );
        }

        let next = player.next_player(hands.len());
        let after_next = next.next_player(hands.len());
        let after_next_chop = chop(&hands[after_next.index()], &gotten);
        if safe_action(next) && !safe_action(after_next) && after_next_chop.is_some_and(&important)
        {
            let bounced = after_next_chop.expect("checked above");
            effects.chop_moved.insert(bounced);
            effects.must_clue.insert(after_next);
            push_signal(
                effects.signals,
                entry,
                *player,
                Some(after_next),
                HGroupMoveKind::EchoScreamDiscard,
                scream
                    .cards
                    .iter()
                    .copied()
                    .chain(core::iter::once(bounced))
                    .collect(),
                None,
            );
        } else if hands.len() >= 4 && safe_action(next) && safe_action(after_next) {
            let fourth = after_next.next_player(hands.len());
            if let Some(fourth_chop) =
                chop(&hands[fourth.index()], &gotten).filter(|card| important(*card))
            {
                effects.must_clue.insert(after_next);
                push_signal(
                    effects.signals,
                    entry,
                    *player,
                    Some(after_next),
                    HGroupMoveKind::CompositionDiscard,
                    scream
                        .cards
                        .iter()
                        .copied()
                        .chain(core::iter::once(fourth_chop))
                        .collect(),
                    None,
                );
            }
        }
    }

    let previously_screamed = effects
        .signals
        .iter()
        .rev()
        .find(|signal| {
            signal.turn < entry.turn
                && signal.target == Some(*player)
                && matches!(
                    signal.kind,
                    HGroupMoveKind::ScreamDiscard | HGroupMoveKind::EchoScreamDiscard
                )
        })
        .cloned();
    if previously_screamed.as_ref().is_some_and(|previous| {
        !view.history.iter().any(|history| {
            history.turn > previous.turn
                && history.turn < entry.turn
                && matches!(
                    history.event,
                    ObservedEvent::Played { player: actor, .. }
                        | ObservedEvent::Discarded { player: actor, .. }
                        | ObservedEvent::Clued { giver: actor, .. } if actor == *player
                )
        })
    }) {
        let target = player.next_player(hands.len());
        push_signal(
            effects.signals,
            entry,
            *player,
            Some(target),
            HGroupMoveKind::RebelliousDiscard,
            vec![*card],
            Some(*identity),
        );
    }

    let before_hand = &context.before.hands[player.index()];
    // A discard cannot make itself a Sacrifice by chop-moving the actor's
    // last unprotected card during this same event. Locked-hand status is a
    // precondition, not a consequence of interpreting the discard.
    // https://hanabi.github.io/level-22/#the-sacrifice-discard
    let locked = !before_hand.is_empty()
        && before_hand
            .iter()
            .all(|held| context.before.protected.contains(held));
    let discarded_was_clued = effects.explicitly_clued.contains(card);
    let non_critical =
        view.copies_removed_before(entry.turn, *identity) + 1 < identity.rank.copies();
    let not_generation = !effects.signals.iter().any(|signal| {
        signal.turn == entry.turn && signal.kind == HGroupMoveKind::GenerationDiscard
    });
    // A Sacrifice gives up an unplayable future card to escape a locked
    // hand. A known playable card can instead leave by playing; voluntarily
    // discarding it retains its ordinary transfer meaning. Use the owner's
    // pre-discard knowledge, never the identity revealed by this discard.
    let known_playable = context
        .actor_before
        .discarded_identity
        .is_some_and(|known| is_playable_at(stack_heights, known));
    if locked
        && discarded_was_clued
        && non_critical
        && !is_trash_at(stack_heights, *identity)
        && not_generation
        && !known_playable
    {
        push_signal(
            effects.signals,
            entry,
            *player,
            None,
            HGroupMoveKind::SacrificeDiscard,
            vec![*card],
            Some(*identity),
        );
    }
}
