//! Intermediate Bluff recognition.
//! <https://hanabi.github.io/level-13/>

use super::{
    BluffTargetKind, Card, Clue, ConnectionTransitionReason, HGroupMoveKind, HGroupRuleEffects,
    HGroupTurnContext, ObservedEvent, PlayerView, Rank, bluff_play_connects, bluff_target_kind_at,
    bluff_target_order_is_legal, finesse_position_id, is_critical_save_identity, is_playable_at,
    push_signal, same_turn_signal, was_clued_before,
};

#[allow(clippy::too_many_lines)]
pub(in crate::h_group) fn apply_intermediate_bluff_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
) {
    // Sources: https://hanabi.github.io/level-13/#the-3-bluff
    // https://hanabi.github.io/level-13/#the-critical-color-bluff-ccb
    // https://hanabi.github.io/level-13/#the-hard-bluff
    // https://hanabi.github.io/level-13/#the-good-touch-bluff
    let entry = context.entry;
    let hands = context.after.hands;
    let stack_heights = context.after.stack_heights;
    let ObservedEvent::Clued {
        giver,
        target,
        clue,
        ..
    } = &entry.event
    else {
        return;
    };
    let actor = giver.next_player(hands.len());
    if !bluff_target_order_is_legal(*clue, actor, *target) {
        return;
    }
    let Some(interpretation) = effects
        .clues
        .iter()
        .rev()
        .find(|candidate| candidate.turn == entry.turn)
    else {
        return;
    };
    // Intermediate Bluff types refine a Play Clue; Save precedence rules
    // them out. Without this shared-meaning guard, a critical color Save was
    // independently reclassified as a CCB and forced a trash blind play.
    if !same_turn_signal(effects.signals, entry.turn, HGroupMoveKind::PlayClue) {
        return;
    }
    let focus = interpretation.focus;
    // A complete two-step connection is a Double Finesse, not a 3 Bluff.
    // The 3 Bluff remains the fallback when the recipient cannot see that
    // full chain.
    // Sources:
    // - https://hanabi.github.io/level-2/#the-reverse-finesse
    // - https://hanabi.github.io/level-13/#the-3-bluff
    // The reactor acts first and cannot see a chain that runs through their
    // own blind cards. From their seat a 3 clue is a 3 Bluff, so they
    // blind-play Finesse Position at once, and a 1 never connects to a
    // number 3: nothing further is promised.
    // https://hanabi.github.io/level-13/#example-5---number-3-with-suit-connect-valid
    let hidden_from_reactor = |hypothesis: &crate::h_group::ClueInterpretationHypothesis| {
        actor != view.observer
            && hypothesis.connection_steps.iter().any(|step| {
                step.actor == actor && step.kind == crate::HGroupConnectionKind::Finesse
            })
    };
    let complete_double_finesse = interpretation.hypotheses.iter().any(|hypothesis| {
        hypothesis.connection_steps.len() > 1 && !hidden_from_reactor(hypothesis)
    });
    let chain_hidden_from_reactor = interpretation.hypotheses.iter().any(hidden_from_reactor);
    let special_three = !complete_double_finesse
        && interpretation.focus_identities.all_nonempty(|identity| {
            bluff_target_kind_at(stack_heights, *clue, identity) == Some(BluffTargetKind::Three)
        });
    let impossible_new_connections = effects
        .pending
        .iter()
        .filter(|connection| {
            connection.actor == actor
                && actor == view.observer
                && connection.focus == focus
                && effects
                    .pending
                    .provenance(connection.promise)
                    .is_some_and(|origin| origin.created_turn == entry.turn)
                && !context
                    .historical
                    .has_unseen_copy(connection.expected, hands)
        })
        .map(|connection| connection.promise)
        .collect::<Vec<_>>();
    let ruled_out_finesse_bluff = !complete_double_finesse
        && !impossible_new_connections.is_empty()
        && !interpretation.focus_identities.is_empty()
        && interpretation
            .focus_identities
            .iter()
            .all(|identity| bluff_target_kind_at(stack_heights, *clue, identity).is_some());
    // The chain the reactor cannot see is the reading the 3 Bluff replaces,
    // not an older play obligation.
    let superseded_new_connections = if special_three && chain_hidden_from_reactor {
        effects
            .pending
            .iter()
            .filter(|connection| {
                connection.focus == focus && effects.pending.was_created_on(connection, entry.turn)
            })
            .map(|connection| connection.promise)
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    if effects.pending.active().any(|connection| {
        connection.actor == actor
            && !impossible_new_connections.contains(&connection.promise)
            && !superseded_new_connections.contains(&connection.promise)
    }) {
        // A loaded player must perform the play already promised to them.
        // The same guard is used by the ordinary Bluff rule; omitting it here
        // made a direct clue to a later player look like an Intermediate Bluff.
        return;
    }
    let Some(bluff_card) = finesse_position_id(&hands[actor.index()], effects.explicitly_clued, 0)
    else {
        return;
    };
    let bluff_identity = view.identity(bluff_card);
    // Only the Bluffed player may take their own unseen card on trust.
    if bluff_identity.is_none() && view.observer != actor {
        return;
    }
    if bluff_identity.is_some_and(|identity| {
        !is_playable_at(stack_heights, identity) || bluff_play_connects(*clue, identity)
    }) {
        return;
    }
    let focus_identity = view.identity(focus);
    if focus_identity.is_some_and(|identity| is_playable_at(stack_heights, identity)) {
        // A clue on a currently playable focus is a direct Play interpretation
        // (or, when that identity is already promised elsewhere, a Trash Chop
        // Move). It cannot simultaneously manufacture a Critical Color Bluff.
        return;
    }
    let critical_color = matches!(clue, Clue::Suit(_))
        && !was_clued_before(view, entry.turn, focus)
        && focus_identity.is_some_and(|identity| {
            identity.rank != Rank::Five && is_critical_save_identity(view, identity)
        });
    let connecting_identity = bluff_identity.and_then(Card::successor);
    let hard = connecting_identity.is_some_and(|connecting| {
        connecting != focus_identity.unwrap_or(connecting)
            && clue.matches(connecting)
            && context.before.facts[focus.index()].allows(connecting)
    });
    let good_touch = connecting_identity.is_some_and(|connecting| {
        clue.matches(connecting)
            && hands.iter().flatten().copied().any(|card| {
                card != focus
                    && effects.explicitly_clued.contains(&card)
                    && view.identity(card) == Some(connecting)
            })
    });
    if !(special_three || critical_color || hard || good_touch || ruled_out_finesse_bluff) {
        return;
    }
    // An impossible same-clue Finesse is not an older play obligation.
    // With every connecting copy visible, the reactor can establish the
    // available Bluff without pretending to hold that connecting identity.
    // https://hanabi.github.io/level-13/#the-3-bluff
    effects.pending.cancel_where(
        entry.turn,
        ConnectionTransitionReason::Superseded,
        |connection| {
            impossible_new_connections.contains(&connection.promise)
                || superseded_new_connections.contains(&connection.promise)
        },
    );
    effects.forced_playable.insert(bluff_card);
    push_signal(
        effects.signals,
        entry,
        *giver,
        Some(actor),
        HGroupMoveKind::Bluff,
        vec![bluff_card, focus],
        bluff_identity,
    );
    for exact in [
        special_three.then_some(HGroupMoveKind::ThreeBluff),
        critical_color.then_some(HGroupMoveKind::CriticalColorBluff),
        hard.then_some(HGroupMoveKind::HardBluff),
        good_touch.then_some(HGroupMoveKind::GoodTouchBluff),
    ]
    .into_iter()
    .flatten()
    {
        push_signal(
            effects.signals,
            entry,
            *giver,
            Some(actor),
            exact,
            vec![bluff_card, focus],
            bluff_identity,
        );
    }
}
