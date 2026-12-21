//! Context recognition.
//! <https://hanabi.github.io/level-12/>

use super::{
    CardSet, Clue, ConnectionTransitionReason, HGroupClueKind, HGroupMoveKind, HGroupRuleEffects,
    HGroupTurnContext, IdentitySet, ObservedEvent, PlayerView, Rank, chop, focus, is_playable_at,
    is_trash_at, push_signal, same_turn_signal, was_clued_before,
};

#[allow(clippy::too_many_lines)]
pub(in crate::h_group) fn apply_context_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
) {
    // Sources: https://hanabi.github.io/level-12/#the-selfish-clue
    // https://hanabi.github.io/level-12/#the-stale-1s-clue
    // https://hanabi.github.io/level-12/#focus-inversion
    let entry = context.entry;
    let hands = context.after.hands;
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
    if effects
        .signals
        .has_at_turn(entry.turn, HGroupMoveKind::FixClue)
    {
        // https://hanabi.github.io/level-3/#the-fix-clue
        // A Fix retracts an earlier identity promise; it does not establish
        // the touched card as the delayed focus of a new Context clue.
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
    let old_focus = focus(
        &context.before.hands[target.index()],
        touched,
        chop(&context.before.hands[target.index()], &prior_gotten),
        &prior_gotten,
    );
    let newest_touched = context.before.hands[target.index()]
        .iter()
        .rev()
        .copied()
        .find(|card| touched.contains(card));
    let previous_action = view
        .history
        .iter()
        .rev()
        .find(|prior| prior.turn < entry.turn && prior.event.acting_player().is_some());
    let stale_ones = *clue == Clue::Rank(Rank::One)
        && touched.len() >= 2
        && old_focus != newest_touched
        && previous_action.is_some_and(|prior| {
            matches!(prior.event, ObservedEvent::Discarded { .. }) && prior.turn + 1 == entry.turn
        })
        && old_focus.is_some_and(|card| {
            context
                .historical
                .identity(card)
                .is_some_and(|identity| is_trash_at(context.before.stack_heights, identity))
        })
        && newest_touched.is_some_and(|card| {
            context
                .historical
                .identity(card)
                .is_some_and(|identity| is_playable_at(context.before.stack_heights, identity))
        });
    let directly_impossible_focus = old_focus.is_some_and(|old_focus| {
        !IdentitySet::all().iter().any(|identity| {
            clue.matches(identity)
                && context.before.facts[old_focus.index()].allows(identity)
                && is_playable_at(context.before.stack_heights, identity)
        })
    });
    // https://hanabi.github.io/level-12/#focus-inversion
    // A physically playable newly touched card does not invert focus when the
    // ordinary focus already has a valid Prompt/Finesse chain. For example,
    // a clue can touch green 3 while focusing green 5 through green 4: green
    // 3 starts the line, but green 5 remains its focus.
    let old_focus_has_executable_connection = old_focus.is_some_and(|old_focus| {
        effects.pending.iter().any(|connection| {
            connection.focus == old_focus && effects.pending.was_created_on(connection, entry.turn)
        })
    });
    let primary_is_play = effects
        .clues
        .iter()
        .rev()
        .find(|interpretation| interpretation.turn == entry.turn)
        .is_some_and(|interpretation| {
            matches!(
                interpretation.kind,
                HGroupClueKind::Play | HGroupClueKind::PlayOrSave
            )
        });
    let focus_inversion = primary_is_play
        && touched.len() >= 2
        && old_focus.is_some_and(|card| {
            chop(&context.before.hands[target.index()], &prior_gotten) == Some(card)
        })
        && old_focus != newest_touched
        && directly_impossible_focus
        && !old_focus_has_executable_connection
        && newest_touched.is_some_and(|card| {
            IdentitySet::all().iter().any(|identity| {
                clue.matches(identity)
                    && context.before.facts[card.index()].allows(identity)
                    && is_playable_at(context.before.stack_heights, identity)
            })
        });
    if let (true, Some(old_focus), Some(new_focus)) =
        (stale_ones || focus_inversion, old_focus, newest_touched)
    {
        effects.already_playing.remove(&old_focus);
        effects.forced_playable.remove(&old_focus);
        effects.pending.cancel_where(
            entry.turn,
            ConnectionTransitionReason::FocusInvalidated,
            |connection| connection.focus == old_focus,
        );
        effects.forced_playable.insert(new_focus);
        if stale_ones && !effects.discard_now.contains(&old_focus) {
            effects.discard_now.push(old_focus);
        }
        push_signal(
            effects.signals,
            entry,
            *giver,
            Some(*target),
            if stale_ones {
                HGroupMoveKind::StaleOnesClue
            } else {
                HGroupMoveKind::FocusInversion
            },
            vec![old_focus, new_focus],
            None,
        );
        return;
    }

    let Some(focus) = touched.last().copied() else {
        return;
    };
    let Some(identity) = view.identity(focus) else {
        return;
    };
    // The first missing connector, if the focus is delayed.
    let Some(connector) = identity
        .connectors(view.stack_heights()[identity.suit.index()])
        .next()
    else {
        return;
    };
    let selfish = hands[giver.index()].iter().any(|card| {
        effects.explicitly_clued.contains(card) && view.identity(*card) == Some(connector)
    });
    push_signal(
        effects.signals,
        entry,
        *giver,
        Some(*target),
        if selfish {
            HGroupMoveKind::SelfishClue
        } else {
            HGroupMoveKind::Context
        },
        vec![focus],
        Some(identity),
    );
    if selfish
        && [
            HGroupMoveKind::Finesse,
            HGroupMoveKind::ReverseFinesse,
            HGroupMoveKind::SelfFinesse,
            HGroupMoveKind::LayeredFinesse,
        ]
        .into_iter()
        .any(|kind| same_turn_signal(effects.signals, entry.turn, kind))
    {
        push_signal(
            effects.signals,
            entry,
            *giver,
            Some(*target),
            HGroupMoveKind::SelfishFinesse,
            vec![focus],
            None,
        );
    }
}
