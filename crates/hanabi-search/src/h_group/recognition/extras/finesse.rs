//! Finesse extras: lie-component repairs, Continuation Clues and Just-in-Time Fixes.

use super::{
    CardId, CardSet, Clue, ConnectionObligation, ConnectionTransitionReason, HGroupConnectionKind,
    HGroupMoveKind, HGroupRuleEffects, HGroupTurnContext, PlayerId, PlayerView, PromiseId,
    push_signal, was_clued_before,
};
use crate::h_group::EffectSource;

use super::lie_component::{apply_lie_component_fix, extended_finesse_plan};

/// Lie-component repairs, Continuation Clues and Just-in-Time Fixes.
#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
pub(super) fn apply_finesse_extras(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
    giver: PlayerId,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) {
    let entry = context.entry;
    let hands = context.after.hands;
    let (giver, target, clue) = (&giver, &target, &clue);
    let repaired_lie = apply_lie_component_fix(context, effects, *giver, *target, *clue, touched);
    if !repaired_lie
        && let Some(plan) =
            extended_finesse_plan(context, view, effects, *giver, *target, *clue, touched)
    {
        if let Some(required) = plan.required_fix {
            effects.required_fixes.insert_unconditional(required);
        }
        for connection in plan.connections {
            let cards = connection.cards.clone();
            let promise = effects.pending.start(entry.turn, connection);
            if promise != PromiseId::UNASSIGNED {
                effects
                    .invisibly_clued
                    .extend_from(EffectSource::Promise(promise), cards.iter().copied());
            }
        }
        push_signal(
            effects.signals,
            entry,
            *giver,
            Some(*target),
            if plan.needs_fix {
                HGroupMoveKind::LieComponentFinesse
            } else {
                HGroupMoveKind::PlayClue
            },
            vec![plan.focus],
            Some(plan.focus_identity),
        );
    }
    let pending_cards = effects
        .pending
        .iter()
        .filter(|connection| {
            connection.actor == *target
                && effects
                    .pending
                    .provenance(connection.promise)
                    .is_some_and(|origin| origin.created_turn < entry.turn)
        })
        .flat_map(|connection| connection.cards.iter().copied())
        .collect::<CardSet>();
    let continuation = touched.iter().any(|card| pending_cards.contains(card))
        && touched
            .iter()
            .any(|card| !was_clued_before(view, entry.turn, *card));
    if continuation {
        // https://hanabi.github.io/extras/play-clues/#the-continuation-clue-touching-both-inside-and-outside-a-layer
        push_signal(
            effects.signals,
            entry,
            *giver,
            Some(*target),
            HGroupMoveKind::ContinuationClue,
            touched.to_vec(),
            None,
        );
    }
    let just_in_time_targets = effects
        .pending
        .iter()
        .filter_map(|connection| {
            let finesse_target = connection
                .cards
                .first()
                .copied()
                .filter(|card| touched.contains(card))?;
            (connection.actor == *target
                && connection.kind == HGroupConnectionKind::Finesse
                && giver.next_player(hands.len()) == *target
                && touched
                    .iter()
                    .all(|card| was_clued_before(view, entry.turn, *card))
                && effects.signals.iter().any(|signal| {
                    signal.turn < entry.turn
                        && matches!(
                            signal.kind,
                            HGroupMoveKind::Finesse
                                | HGroupMoveKind::ReverseFinesse
                                | HGroupMoveKind::SelfFinesse
                                | HGroupMoveKind::LayeredFinesse
                                | HGroupMoveKind::ClandestineFinesse
                                | HGroupMoveKind::QueuedFinesse
                        )
                        && (signal.cards.contains(&connection.focus)
                            || connection
                                .cards
                                .iter()
                                .any(|card| signal.cards.contains(card)))
                }))
            .then_some(finesse_target)
        })
        .collect::<Vec<_>>();
    for finesse_target in just_in_time_targets {
        // https://hanabi.github.io/extras/fix-clues/#the-just-in-time-fix-clue-jit
        // JIT fixes the final card that would otherwise be
        // blind-played, not the separately clued focus at the end of
        // the Finesse. Treating a fill-in on the focus as JIT gives a
        // redundant clue false multi-action value.
        push_signal(
            effects.signals,
            entry,
            *giver,
            Some(*target),
            HGroupMoveKind::JustInTimeFix,
            vec![finesse_target],
            context.historical.identity(finesse_target),
        );
    }
    if !continuation {
        let disproved = |connection: &ConnectionObligation, pending_card: CardId| {
            view.hands[target.index()]
                .iter()
                .find(|card| card.id == pending_card)
                .is_some_and(|card| !card.clues.allows(connection.expected))
        };
        // Excluding a later alternative only narrows the connection:
        // its first candidate still carries the promise. At p4v0s1
        // #20, Cathy's red clue shows Donald's slot 3 is not his
        // fallback purple 3, while his clued 3 still can be.
        // https://hanabi.github.io/level-2/#the-prompt--finesse
        let mut narrowed = effects
            .pending
            .exclude_alternatives(entry.turn, *target, disproved);
        let invalidated = effects
            .pending
            .iter()
            .filter(|connection| connection.actor == *target)
            .filter(|connection| {
                connection
                    .cards
                    .iter()
                    .any(|pending_card| disproved(connection, *pending_card))
            })
            .map(|connection| connection.focus)
            .collect::<CardSet>();
        narrowed.extend(
            effects
                .pending
                .iter()
                .filter(|connection| invalidated.contains(&connection.focus))
                .flat_map(|connection| connection.cards.iter().copied()),
        );
        let released = narrowed.into_iter().collect::<CardSet>();
        effects.pending.cancel_where(
            entry.turn,
            ConnectionTransitionReason::FocusInvalidated,
            |connection| invalidated.contains(&connection.focus),
        );
        // A disproved layered connection must release every candidate
        // that was protected solely by that connection. Keeping its
        // trailing candidates invisibly clued after cancellation
        // changes chop and can make a later 5CM look like a 5 Save.
        for card in released {
            if !effects.explicitly_clued.contains(&card)
                && !effects
                    .pending
                    .iter()
                    .any(|connection| connection.cards.contains(&card))
            {
                effects.invisibly_clued.remove(&card);
            }
        }
    }
}
