//! Charm recognition.
//! <https://hanabi.github.io/level-23/>

use super::extras::lie_component_fix_connection;
use super::{
    Card, CardId, CardSet, Clue, ConnectionManager, ConnectionTransitionReason, ConventionJournal,
    HGroupClueInterpretation, HGroupClueKind, HGroupConnectionKind, HGroupMoveKind,
    HGroupRuleEffects, HGroupTurnContext, IdentitySet, ObservedEvent, ObservedHistoryEntry,
    PlayerView, Rank, card_is_trash, finesse_position_id, is_playable_at, protected_cards,
    push_signal, same_turn_signal, unassigned_finesse_ranks, was_clued_before,
};
use crate::h_group::{FixObligations, ProvenancedCardSet};

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(in crate::h_group) fn apply_charm_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
) {
    // A clue that a Finesse with a Lie Component explains is not a Charm.
    let suppress_charm = match &context.entry.event {
        ObservedEvent::Clued {
            giver,
            target,
            clue,
            touched,
            ..
        } => lie_component_fix_connection(context, effects, *giver, *target, *clue, touched)
            .is_some(),
        _ => false,
    };
    let entry: &ObservedHistoryEntry = context.entry;
    let hands_before: &[Vec<CardId>] = &context.before.hands;
    let hands: &[Vec<CardId>] = context.after.hands;
    let clues: &[HGroupClueInterpretation] = effects.clues;
    let stack_heights: [u8; 5] = context.after.stack_heights;
    let explicitly_clued: &CardSet = effects.explicitly_clued;
    let invisibly_clued: &CardSet = effects.invisibly_clued;
    let chop_moved: &CardSet = effects.chop_moved;
    let required_fixes: &FixObligations = effects.required_fixes;
    let already_playing: &mut ProvenancedCardSet = effects.already_playing;
    let pending: &mut ConnectionManager = effects.pending;
    let forced_playable: &mut CardSet = effects.forced_playable;
    let signals: &mut ConventionJournal = effects.signals;
    // Sources: https://hanabi.github.io/level-23/#the-4-charm
    // https://hanabi.github.io/level-23/#the-blaze-discard
    // https://hanabi.github.io/level-23/#the-hesitation-blind-play
    match &entry.event {
        ObservedEvent::Clued {
            giver,
            target,
            touched,
            ..
        } => {
            let interpretation = clues.iter().rev().find(|clue| clue.turn == entry.turn);
            let charm_focus = interpretation.and_then(|clue| {
                view.identity(clue.focus).filter(|identity| {
                    identity.rank == Rank::Four
                        && stack_heights[identity.suit.index()] == 0
                        && !chop_moved.contains(&clue.focus)
                        && !was_clued_before(view, entry.turn, clue.focus)
                })
            });
            let higher_priority_interpretation = suppress_charm
                || interpretation.is_some_and(|meaning| {
                    meaning.hypotheses.iter().any(|hypothesis| {
                        hypothesis.connection_steps.iter().any(|step| {
                            step.kind == HGroupConnectionKind::Prompt
                                && step
                                    .cards
                                    .iter()
                                    .any(|card| was_clued_before(view, entry.turn, *card))
                        })
                    })
                })
                || same_turn_signal(signals, entry.turn, HGroupMoveKind::FixClue)
                || required_fixes.iter().any(|obligation| {
                    obligation.required.target == *target
                        && touched.contains(&obligation.required.focus)
                })
                || same_turn_signal(signals, entry.turn, HGroupMoveKind::CriticalColorBluff)
                || same_turn_signal(signals, entry.turn, HGroupMoveKind::DoubleBluff);
            if higher_priority_interpretation {
                return;
            }
            if let (Some(interpretation), Some(focus_identity)) = (interpretation, charm_focus) {
                let actor = giver.next_player(hands.len());
                if unassigned_finesse_ranks(
                    view,
                    *giver,
                    actor,
                    focus_identity,
                    stack_heights,
                    explicitly_clued,
                    entry.turn,
                ) < 3
                {
                    // Prompt steps do not count, and an ordinary Finesse of
                    // only one or two blind plays has priority over a Charm.
                    // Source: https://hanabi.github.io/level-23/#the-4-charm
                    return;
                }
                let gotten = explicitly_clued
                    .union(invisibly_clued)
                    .copied()
                    .chain(chop_moved.iter().copied())
                    .collect::<CardSet>();
                let charmed = (actor != *target)
                    .then(|| finesse_position_id(&hands[actor.index()], &gotten, 3))
                    .flatten()
                    .filter(|card| {
                        crate::h_group::sight_of(view, *card)
                            .may_be(|identity| is_playable_at(stack_heights, identity))
                    });
                if let Some(charmed) = charmed {
                    // Only a valid Charm supersedes the apparent ordinary
                    // layered line. Merely focusing an untouched 4 is not
                    // enough: if the next player has no fourth Finesse
                    // Position, the earlier connections remain intact.
                    pending.cancel_where(
                        entry.turn,
                        ConnectionTransitionReason::FocusInvalidated,
                        |connection| connection.focus == interpretation.focus,
                    );
                    pending.cancel_where(
                        entry.turn,
                        ConnectionTransitionReason::Superseded,
                        |connection| connection.actor == actor,
                    );
                    forced_playable.insert(charmed);
                    push_signal(
                        signals,
                        entry,
                        *giver,
                        Some(actor),
                        HGroupMoveKind::Charm,
                        vec![charmed],
                        view.identity(charmed),
                    );
                }
            }
            let _ = touched;
        }
        ObservedEvent::Played {
            player,
            card,
            identity,
            successful: true,
        } => {
            let Some(prior) = clues.iter().rev().find(|clue| {
                clue.turn.saturating_add(1) == entry.turn
                    && clue.giver.next_player(hands_before.len()) == *player
                    && clue.target != *player
            }) else {
                return;
            };
            let Clue::Suit(suit) = prior.clue else {
                return;
            };
            let focus_identity = Card::new(suit, Rank::Four);
            let gotten = protected_cards(explicitly_clued, invisibly_clued, chop_moved);
            let demonstrated_fourth_position =
                finesse_position_id(&hands_before[player.index()], &gotten, 3) == Some(*card);
            if !demonstrated_fourth_position
                || prior.stack_heights[suit.index()] != 0
                || unassigned_finesse_ranks(
                    view,
                    prior.giver,
                    *player,
                    focus_identity,
                    prior.stack_heights,
                    explicitly_clued,
                    prior.turn,
                ) < 3
                || was_clued_before(view, prior.turn, prior.focus)
                || signals.has_at_turn(prior.turn, HGroupMoveKind::Charm)
            {
                return;
            }
            // The blind-play demonstrates the Charm to observers who could
            // not see the clue focus (most importantly, the clue recipient).
            // Retract any provisional direct-play identity before recording
            // the now-proven 4; otherwise the two hard claims conflict and a
            // later Prompt search invents a false Finesse in the owner's hand.
            if let Some(retracted) = signals
                .facts()
                .known_identity(prior.focus)
                .filter(|claimed| *claimed != focus_identity)
            {
                push_signal(
                    signals,
                    entry,
                    prior.giver,
                    Some(prior.target),
                    HGroupMoveKind::Retraction,
                    vec![prior.focus],
                    Some(retracted),
                );
            }
            already_playing.remove(&prior.focus);
            pending.cancel_where(
                entry.turn,
                ConnectionTransitionReason::FocusInvalidated,
                |connection| connection.focus == prior.focus,
            );
            push_signal(
                signals,
                entry,
                prior.giver,
                Some(prior.target),
                HGroupMoveKind::Context,
                vec![prior.focus],
                Some(focus_identity),
            );
            push_signal(
                signals,
                entry,
                prior.giver,
                Some(*player),
                HGroupMoveKind::Charm,
                vec![*card],
                Some(*identity),
            );
        }
        ObservedEvent::Discarded { player, card, .. }
            if !was_clued_before(view, entry.turn, *card)
                && !signals.iter().any(|signal| {
                    signal.turn == entry.turn
                        && matches!(
                            signal.kind,
                            HGroupMoveKind::ScreamDiscard
                                | HGroupMoveKind::ShoutDiscard
                                | HGroupMoveKind::GenerationDiscard
                                | HGroupMoveKind::EchoScreamDiscard
                        )
                }) =>
        {
            let delayed = clues.iter().rev().find(|clue| {
                clue.target == *player
                    && matches!(clue.kind, HGroupClueKind::Play | HGroupClueKind::PlayOrSave)
                    && hands[player.index()].contains(&clue.focus)
                    && !view.history.iter().any(|prior| {
                        prior.turn > clue.turn
                            && prior.turn < entry.turn
                            && prior.event.acting_player() == Some(*player)
                    })
            });
            let Some(delayed) = delayed else {
                return;
            };
            if signals.iter().any(|signal| {
                signal.turn > delayed.turn
                    && signal.turn < entry.turn
                    && signal.kind == HGroupMoveKind::Bluff
                    && signal.cards.contains(&delayed.focus)
            }) {
                // A demonstrated Bluff can leave an unplayable 3 in hand.
                // Discarding then is not hesitation over a Play Clue and
                // cannot promise a missing connector in the next hand.
                // https://hanabi.github.io/level-13/#the-3-bluff
                // https://hanabi.github.io/level-23/#the-hesitation-blind-play
                return;
            }
            if pending
                .iter()
                .any(|connection| connection.focus == delayed.focus && connection.actor == *player)
            {
                // A Self-Finessed player can be waiting on their own layer;
                // their discard does not identify another player's card.
                return;
            }
            let focus_identities = delayed
                .focus_identities
                .union(delayed.play_identities)
                .union(
                    IdentitySet::all()
                        .iter()
                        .filter(|identity| delayed.clue.matches(*identity))
                        .collect(),
                )
                .union(
                    view.identity(delayed.focus)
                        .map_or_else(IdentitySet::default, IdentitySet::singleton),
                );
            // The first missing connector of each delayed focus identity.
            let connectors = focus_identities
                .iter()
                .filter_map(|focus_identity| {
                    focus_identity
                        .connectors(stack_heights[focus_identity.suit.index()])
                        .next()
                })
                .collect::<IdentitySet>();
            let Some(connector) = connectors.single() else {
                // Acting on a hesitation is safe only when exactly one
                // connecting identity explains it.
                return;
            };
            if focus_identities.contains(connector) {
                // Playing another copy of the clued identity would make the
                // focus owner misplay their directly clued card.
                return;
            }
            if pending.identity_is_queued(connector) {
                // Hesitation calls for a genuinely missing connector. The
                // focus owner may discard while an earlier teammate's queued
                // connection is still waiting for its next turn; that does
                // not transfer the connection to the following player.
                // Source: https://hanabi.github.io/level-23/#the-hesitation-blind-play
                return;
            }
            let actor = player.next_player(hands.len());
            let gotten = protected_cards(explicitly_clued, invisibly_clued, chop_moved);
            let clued_connector = hands[actor.index()]
                .iter()
                .any(|card| gotten.contains(card) && view.identity(*card) == Some(connector));
            let hesitation =
                finesse_position_id(&hands[actor.index()], &gotten, 0).filter(|card| {
                    crate::h_group::sight_of(view, *card).may_be(|identity| identity == connector)
                });
            if clued_connector && hesitation.is_some() {
                // A clued connector and a Finesse-Position connector are
                // ambiguous; guessing could misplay a critical card.
                return;
            }
            let creates_self_component = focus_identities.iter().any(|focus_identity| {
                if focus_identity.suit != connector.suit
                    || focus_identity.rank.number() <= connector.rank.number() + 1
                {
                    return false;
                }
                let successor = connector
                    .successor()
                    .expect("a lower rank of the focus's suit follows the connector");
                finesse_position_id(&hands[player.index()], &gotten, 0)
                    .and_then(|card| view.identity(card))
                    == Some(successor)
            });
            if creates_self_component {
                // The blind-play would make the clue look like a Double
                // Finesse with a self component, causing a later misplay.
                return;
            }
            if let Some(hesitation) = hesitation {
                forced_playable.insert(hesitation);
                push_signal(
                    signals,
                    entry,
                    *player,
                    Some(actor),
                    HGroupMoveKind::HesitationBlindPlay,
                    vec![hesitation, delayed.focus],
                    Some(connector),
                );
            }
        }
        ObservedEvent::Discarded {
            player,
            card,
            identity,
        } if was_clued_before(view, entry.turn, *card) && !card_is_trash(view, *identity) => {
            if signals.iter().any(|signal| {
                signal.turn == entry.turn
                    && matches!(
                        signal.kind,
                        HGroupMoveKind::SarcasticDiscard
                            | HGroupMoveKind::LayeredGentlemansDiscard
                            | HGroupMoveKind::ScreamDiscard
                            | HGroupMoveKind::ShoutDiscard
                            | HGroupMoveKind::GenerationDiscard
                    )
            }) {
                // Sarcastic transfer takes precedence, a safe layer is an
                // ordinary Layered Gentleman's Discard, and emergency
                // discards retain their emergency meaning.
                // Source: https://hanabi.github.io/level-23/#the-blaze-discard
                return;
            }
            let gotten = protected_cards(explicitly_clued, invisibly_clued, chop_moved);
            let mut matching = None;
            for (owner, hand) in hands.iter().enumerate() {
                for candidate in hand
                    .iter()
                    .copied()
                    .filter(|candidate| view.identity(*candidate) == Some(*identity))
                {
                    let position = hand
                        .iter()
                        .rev()
                        .filter(|held| !gotten.contains(held))
                        .position(|held| *held == candidate);
                    if let Some(position) = position.filter(|position| *position > 0)
                        && matching.is_none_or(|(best_owner, _, best_position)| {
                            (position, owner) < (best_position, best_owner)
                        })
                    {
                        matching = Some((owner, candidate, position));
                    }
                }
            }
            if let Some((_owner, matching, position)) = matching {
                let actor = player.next_player(hands.len());
                let matching_owner = hands
                    .iter()
                    .position(|hand| hand.contains(&matching))
                    .expect("matching Blaze card remains in a hand");
                let holder_has_layer = (0..position).any(|earlier| {
                    finesse_position_id(&hands[matching_owner], &gotten, earlier)
                        .and_then(|card| view.identity(card))
                        .is_some_and(|identity| is_playable_at(stack_heights, identity))
                });
                let actor_has_layer = (0..position).any(|earlier| {
                    finesse_position_id(&hands[actor.index()], &gotten, earlier)
                        .and_then(|card| view.identity(card))
                        .is_some_and(|identity| is_playable_at(stack_heights, identity))
                });
                if holder_has_layer || actor_has_layer {
                    // Layering either the matching hand or the ignited hand
                    // makes the positional message ambiguous and is illegal.
                    // Source: https://hanabi.github.io/level-23/#the-blaze-discard
                    return;
                }
                if let Some(blaze) = finesse_position_id(&hands[actor.index()], &gotten, position) {
                    forced_playable.insert(blaze);
                    push_signal(
                        signals,
                        entry,
                        *player,
                        Some(actor),
                        HGroupMoveKind::BlazeDiscard,
                        vec![blaze, matching],
                        view.identity(blaze),
                    );
                    return;
                }
            }
            push_signal(
                signals,
                entry,
                *player,
                None,
                HGroupMoveKind::Charm,
                vec![*card],
                Some(*identity),
            );
        }
        _ => {}
    }
}
