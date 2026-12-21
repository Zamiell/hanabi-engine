//! Extras recognizers, grouped by family behind the Extras rule entry points.
//! <https://hanabi.github.io/extras/>

use super::{
    Card, CardId, CardSet, Clue, ConnectionObligation, ConnectionTransitionReason, HGroupClueKind,
    HGroupConnectionKind, HGroupMoveKind, HGroupRuleEffects, HGroupTurnContext, IdentitySet,
    ObservedEvent, PlayerId, PlayerView, PromiseId, Rank, RequiredFix, chop, finesse_position_id,
    five_pulled_card, focus, is_critical_save_identity, is_playable_at, is_trash_at,
    protected_cards, push_signal, same_turn_signal, was_clued_before,
};

mod bluffs_charms;
mod chop_moves;
mod ejections;
mod finesse;
mod lie_component;
mod plays_discards;
mod special;

use bluffs_charms::apply_bluff_and_charm_extras;
use chop_moves::apply_chop_move_and_promise_extras;
use ejections::apply_ejection_extensions;
use finesse::apply_finesse_extras;
pub(in crate::h_group) use lie_component::lie_component_fix_connection;
use plays_discards::{apply_extra_discard_effects, apply_extra_play_effects};
pub(in crate::h_group) use special::apply_max_special_effects;

#[allow(clippy::too_many_lines)]
pub(in crate::h_group) fn apply_extra_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
) {
    let entry = context.entry;
    match &entry.event {
        ObservedEvent::Clued {
            giver,
            target,
            clue,
            touched,
            ..
        } => apply_extra_clue_effects(context, view, effects, *giver, *target, *clue, touched),
        ObservedEvent::Played {
            player,
            card,
            identity,
            successful,
        } => apply_extra_play_effects(
            context,
            view,
            effects,
            *player,
            *card,
            *identity,
            *successful,
        ),
        ObservedEvent::Discarded {
            player,
            card,
            identity,
        } => apply_extra_discard_effects(context, view, effects, *player, *card, *identity),
        ObservedEvent::Drew { .. } => {}
    }

    // https://hanabi.github.io/extras/miscellaneous/#the-negative-blind-play
    // A card whose remaining public clue domain contains only currently
    // playable, non-duplicated identities is as safe to play as an explicit
    // Play Clue. Keep this rule in the observer reducer so it cannot inspect
    // the observer's hidden identity.
    let observer = view.observer;
    for card in &context.after.hands[observer.index()] {
        if effects.explicitly_clued.contains(card)
            || effects.invisibly_clued.contains(card)
            || effects.forced_playable.contains(card)
        {
            continue;
        }
        let possibilities = IdentitySet::from_facts(context.after.facts[card.index()]);
        let negatively_playable = possibilities.all_nonempty(|identity| {
            is_playable_at(context.after.stack_heights, identity)
                && !context.after.hands.iter().flatten().copied().any(|other| {
                    other != *card
                        && (effects.explicitly_clued.contains(&other)
                            || effects.invisibly_clued.contains(&other))
                        && context.historical.identity(other) == Some(identity)
                })
        });
        if negatively_playable {
            effects.forced_playable.insert(*card);
            if !effects.signals.iter().any(|signal| {
                signal.kind == HGroupMoveKind::NegativeBlindPlay && signal.cards.contains(card)
            }) {
                push_signal(
                    effects.signals,
                    entry,
                    observer,
                    Some(observer),
                    HGroupMoveKind::NegativeBlindPlay,
                    vec![*card],
                    None,
                );
            }
        }
    }
    // Extras refine or compose the numbered primitives. Preserve an explicit
    // marker when a single turn already matched two or more primitive effects;
    // consumers can inspect the preceding same-turn signals to recover the
    // exact composition without a parallel hierarchy of bespoke state types.
    let same_turn = effects
        .signals
        .iter()
        .filter(|signal| {
            signal.turn == entry.turn
                && !matches!(
                    signal.kind,
                    HGroupMoveKind::Extra | HGroupMoveKind::Retraction
                )
        })
        .count();
    if same_turn >= 2 {
        let actor = entry.event.actor();
        let cards = match &entry.event {
            ObservedEvent::Clued { touched, .. } => touched.clone(),
            ObservedEvent::Played { card, .. }
            | ObservedEvent::Discarded { card, .. }
            | ObservedEvent::Drew { card, .. } => vec![*card],
        };
        push_signal(
            effects.signals,
            entry,
            actor,
            None,
            HGroupMoveKind::Extra,
            cards,
            None,
        );
    }
}

/// Extras a clue can carry.
#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
fn apply_extra_clue_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
    giver: PlayerId,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) {
    let (giver, target, clue) = (&giver, &target, &clue);
    apply_finesse_extras(context, view, effects, *giver, *target, *clue, touched);
    apply_chop_move_and_promise_extras(context, effects, *giver, *target, touched);
    apply_bluff_and_charm_extras(context, view, effects, *giver, *target, *clue, touched);
    apply_ejection_extensions(context, view, effects, *giver, *target, *clue, touched);
}
