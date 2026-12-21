//! Out-of-Order Play recognition.
//! <https://hanabi.github.io/level-20/>

use super::{
    CardId, CardSet, ConnectionManager, ConventionJournal, HGroupClueInterpretation,
    HGroupClueKind, HGroupConnectionKind, HGroupMoveKind, HGroupRuleEffects, HGroupTurnContext,
    ObservedEvent, ObservedHistoryEntry, PlayerView, Rank, RequiredFix, finesse_position_id,
    is_playable_at, protected_cards, push_signal, same_turn_signal, unassigned_finesse_ranks,
    was_clued_before,
};
use crate::h_group::model::FixObligations;

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(in crate::h_group) fn apply_out_of_order_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
) {
    let entry: &ObservedHistoryEntry = context.entry;
    let hands: &[Vec<CardId>] = context.after.hands;
    let clues: &[HGroupClueInterpretation] = effects.clues;
    let stack_heights: [u8; 5] = context.after.stack_heights;
    let explicitly_clued: &CardSet = effects.explicitly_clued;
    let invisibly_clued: &CardSet = effects.invisibly_clued;
    let chop_moved: &CardSet = effects.chop_moved;
    let pending: &mut ConnectionManager = effects.pending;
    let required_fixes: &mut FixObligations = effects.required_fixes;
    let signals: &mut ConventionJournal = effects.signals;
    // Sources: https://hanabi.github.io/level-20/#the-occupied-play-clue--the-occupied-finesse-opc
    // https://hanabi.github.io/level-20/#the-out-of-order-play-clue-triple-o--ooo
    // https://hanabi.github.io/level-20/#the-out-of-order-finesse
    // https://hanabi.github.io/level-20/#the-suboptimal-prompt--the-suboptimal-finesse--the-suboptimal-bluff
    // https://hanabi.github.io/level-20/#the-no-information-finesse
    // https://hanabi.github.io/level-20/#the-no-information-double-bluff-nidb
    let ObservedEvent::Clued {
        giver,
        target,
        touched,
        ..
    } = &entry.event
    else {
        return;
    };
    let interpretation = clues
        .iter()
        .rev()
        .find(|clue| clue.turn == entry.turn)
        .filter(|clue| {
            matches!(clue.kind, HGroupClueKind::Play)
                || (clue.kind == HGroupClueKind::Unrecognized && clue.save_identities.is_empty())
        });
    let four_charm = interpretation.is_some_and(|meaning| {
        if meaning.hypotheses.iter().any(|hypothesis| {
            hypothesis.connection_steps.iter().any(|step| {
                step.kind == HGroupConnectionKind::Prompt
                    && step
                        .cards
                        .iter()
                        .any(|card| was_clued_before(view, entry.turn, *card))
            })
        }) {
            return false;
        }
        if *target == giver.next_player(hands.len())
            || was_clued_before(view, entry.turn, meaning.focus)
        {
            return false;
        }
        let Some(focus_identity) = view.identity(meaning.focus) else {
            return false;
        };
        if focus_identity.rank != Rank::Four || stack_heights[focus_identity.suit.index()] != 0 {
            return false;
        }
        if same_turn_signal(signals, entry.turn, HGroupMoveKind::CriticalColorBluff)
            || same_turn_signal(signals, entry.turn, HGroupMoveKind::DoubleBluff)
        {
            return false;
        }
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
            return false;
        }
        let gotten = protected_cards(explicitly_clued, invisibly_clued, chop_moved);
        let charmed = finesse_position_id(&hands[actor.index()], &gotten, 3).is_some_and(|card| {
            view.identity(card)
                .map_or(actor == view.observer, |identity| {
                    is_playable_at(stack_heights, identity)
                })
        });
        let double_bluff_actor = actor.next_player(hands.len());
        let double_bluff_available =
            finesse_position_id(&hands[double_bluff_actor.index()], &gotten, 0)
                .and_then(|card| view.identity(card))
                .is_some_and(|identity| is_playable_at(stack_heights, identity));
        charmed && !double_bluff_available
    });
    if four_charm {
        // A 4 Charm replaces the apparent multi-card Out-of-Order Play. It
        // must not manufacture a Fix obligation for the focused 4.
        // Source: https://hanabi.github.io/level-23/#the-4-charm
        return;
    }
    if let Some(card) = interpretation.map(|clue| clue.focus).filter(|card| {
        crate::h_group::sight_of(view, *card).is_seen_as(|identity| {
            identity.rank.number() > stack_heights[identity.suit.index()] + 1
                && touched.iter().any(|candidate| {
                    candidate != card
                        && interpretation
                            .is_some_and(|clue| !clue.previously_gotten.contains(candidate))
                        && crate::h_group::sight_of(view, *candidate).is_seen_as(|lower| {
                            lower.suit == identity.suit
                                && lower.rank.number() < identity.rank.number()
                                && lower.rank.number() > stack_heights[identity.suit.index()]
                        })
                })
        })
    }) {
        let focus = card;
        let focus_identity = view.identity(focus);
        if let Some(identity) = focus_identity {
            required_fixes.insert_unconditional(RequiredFix {
                actor: giver.next_player(view.hands.len()),
                target: *target,
                focus,
                identity,
            });
        }
        push_signal(
            signals,
            entry,
            *giver,
            Some(*target),
            HGroupMoveKind::OccupiedPlay,
            vec![focus],
            focus_identity,
        );
        push_signal(
            signals,
            entry,
            *giver,
            Some(*target),
            if pending.iter().any(|connection| connection.focus == focus) {
                HGroupMoveKind::OutOfOrderFinesse
            } else {
                HGroupMoveKind::OutOfOrderPlay
            },
            vec![focus],
            focus_identity,
        );
    }
    let current_connections = pending
        .iter()
        .filter(|connection| {
            interpretation.is_some_and(|meaning| connection.focus == meaning.focus)
        })
        .collect::<Vec<_>>();
    let no_information = !touched.is_empty()
        && touched
            .iter()
            .all(|card| was_clued_before(view, entry.turn, *card));
    let suboptimal = current_connections.iter().any(|connection| {
        connection.cards.len() > 1
            || connection
                .cards
                .first()
                .is_some_and(|card| hands[connection.actor.index()].last() != Some(card))
    });
    if suboptimal {
        push_signal(
            signals,
            entry,
            *giver,
            Some(*target),
            HGroupMoveKind::SuboptimalConnection,
            current_connections
                .iter()
                .flat_map(|connection| connection.cards.iter().copied())
                .collect(),
            None,
        );
    }
    if no_information && !current_connections.is_empty() {
        push_signal(
            signals,
            entry,
            *giver,
            Some(*target),
            HGroupMoveKind::NoInformationFinesse,
            current_connections
                .iter()
                .flat_map(|connection| connection.cards.iter().copied())
                .collect(),
            None,
        );
    }
    if no_information && same_turn_signal(signals, entry.turn, HGroupMoveKind::DoubleBluff) {
        push_signal(
            signals,
            entry,
            *giver,
            Some(*target),
            HGroupMoveKind::NoInformationDoubleBluff,
            touched.clone(),
            None,
        );
    }
}
