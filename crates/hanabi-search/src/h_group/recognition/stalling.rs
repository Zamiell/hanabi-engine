//! Stalling recognition.
//! <https://hanabi.github.io/level-9/>

use super::{
    CardSet, HGroupClueKind, HGroupMoveKind, HGroupRuleEffects, HGroupTurnContext, IdentitySet,
    MAX_CLUE_TOKENS, ObservedEvent, PlayerView, chop, focus, is_trash_at, push_signal,
    same_turn_signal, was_clued_before,
};

#[allow(clippy::too_many_lines)]
pub(in crate::h_group) fn apply_stall_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
) {
    // Sources:
    // - https://hanabi.github.io/level-9/#allowable-stall-clues-stall-table
    // - https://hanabi.github.io/level-9/#the-early-game-severity-1-stalling
    // - https://hanabi.github.io/level-9/#double-discard-situations--double-discard-avoidance-dda-severity-2-stalling
    // - https://hanabi.github.io/level-9/#the-fill-in-clue
    // - https://hanabi.github.io/level-9/#the-locked-hand-save-lhs
    // - https://hanabi.github.io/level-9/#the-anxiety-play-forcing-a-locked-player-to-play
    // - https://hanabi.github.io/level-9/#the-8-clue-save-8cs
    // - https://hanabi.github.io/level-8/#burning-end-game-stalling
    let entry = context.entry;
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
    let Some(actor) = entry.event.acting_player() else {
        return;
    };
    let actor_locked = context.before.hands[actor.index()]
        .iter()
        .all(|card| prior_gotten.contains(card));

    if let ObservedEvent::Played { card, .. } = entry.event
        && context.before.clue_tokens == 0
        && actor_locked
    {
        push_signal(
            effects.signals,
            entry,
            actor,
            Some(actor),
            HGroupMoveKind::AnxietyPlay,
            vec![card],
            None,
        );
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
    if touched.is_empty() {
        return;
    }

    let target_hand = &context.before.hands[target.index()];
    let target_chop = chop(target_hand, &prior_gotten);
    let target_locked_after = target_hand
        .iter()
        .all(|card| prior_gotten.contains(card) || touched.contains(card));
    let at_eight = context.before.clue_tokens == MAX_CLUE_TOKENS && entry.turn > 0;
    let focus = focus(target_hand, touched, target_chop, &prior_gotten);
    let eight_clue_save = at_eight
        && focus.is_some_and(|card| target_hand.first() != Some(&card))
        && effects.clues.iter().rev().any(|interpretation| {
            interpretation.turn == entry.turn
                && matches!(
                    interpretation.kind,
                    HGroupClueKind::Save(super::HGroupSaveKind::EightClue)
                )
        });
    if eight_clue_save {
        push_signal(
            effects.signals,
            entry,
            *giver,
            Some(*target),
            HGroupMoveKind::EightClueSave,
            focus.into_iter().collect(),
            None,
        );
        return;
    }

    let locked_hand_save = actor_locked
        && focus == target_chop
        && !target_locked_after
        && !same_turn_signal(effects.signals, entry.turn, HGroupMoveKind::PlayClue)
        && !same_turn_signal(effects.signals, entry.turn, HGroupMoveKind::SaveClue);
    if locked_hand_save {
        push_signal(
            effects.signals,
            entry,
            *giver,
            Some(*target),
            HGroupMoveKind::LockedHandSave,
            focus.into_iter().collect(),
            None,
        );
        push_signal(
            effects.signals,
            entry,
            *giver,
            Some(*target),
            HGroupMoveKind::Stall,
            touched.clone(),
            None,
        );
        return;
    }

    let prior_action = view
        .history
        .iter()
        .rev()
        .find(|prior| prior.turn < entry.turn && prior.event.acting_player().is_some());
    let endangered = prior_action.and_then(|prior| prior.event.lost_identity());
    let actor_chop = chop(&context.before.hands[actor.index()], &prior_gotten);
    let double_discard = endangered.is_some_and(|identity| {
        actor_chop.is_some_and(|card| context.before.facts[card.index()].allows(identity))
            && view.copies_removed_before(entry.turn, identity) + 1 == identity.rank.copies()
            && !is_trash_at(context.before.stack_heights, identity)
    });

    let all_previously_gotten = touched.iter().all(|card| prior_gotten.contains(card));
    let adds_information = touched.iter().any(|card| {
        let before = super::super::primary::prior_superposition(
            *card,
            context.before.facts[card.index()],
            context.before.stack_heights,
            effects.clues.iter().filter(|prior| prior.turn < entry.turn),
        );
        let after = before.intersection(IdentitySet::from_facts(context.after.facts[card.index()]));
        super::super::primary::strictly_narrows(before, after)
    });
    let fill_in = all_previously_gotten && adds_information;
    let burn = all_previously_gotten && !adds_information;
    let ordinary = [
        HGroupMoveKind::PlayClue,
        HGroupMoveKind::SaveClue,
        HGroupMoveKind::Prompt,
        HGroupMoveKind::Finesse,
        HGroupMoveKind::ReverseFinesse,
        HGroupMoveKind::SelfFinesse,
        HGroupMoveKind::LayeredFinesse,
    ]
    .into_iter()
    .any(|kind| same_turn_signal(effects.signals, entry.turn, kind));
    let severity_allows_fill_or_burn = double_discard
        || actor_locked
        || at_eight
        || context.before.deck_size <= context.before.hands.len();

    let exact = if context.before.early_game
        && same_turn_signal(effects.signals, entry.turn, HGroupMoveKind::FiveStall)
    {
        Some(HGroupMoveKind::EarlyGameStall)
    } else if double_discard && !ordinary {
        Some(HGroupMoveKind::DoubleDiscardAvoidance)
    } else if fill_in && severity_allows_fill_or_burn {
        Some(HGroupMoveKind::FillInClue)
    } else if burn && severity_allows_fill_or_burn {
        Some(HGroupMoveKind::Burn)
    } else {
        None
    };
    if all_previously_gotten
        && !same_turn_signal(
            effects.signals,
            entry.turn,
            HGroupMoveKind::TempoClueChopMove,
        )
        && !same_turn_signal(
            effects.signals,
            entry.turn,
            HGroupMoveKind::SpilloverChopMove,
        )
    {
        // Preserve the generic stall effect used by downstream precedence
        // logic. The exact signal below records which Level-9 permission made
        // that otherwise-low-value clue legal.
        push_signal(
            effects.signals,
            entry,
            *giver,
            Some(*target),
            HGroupMoveKind::Stall,
            touched.clone(),
            None,
        );
    }
    if let Some(exact) = exact {
        push_signal(
            effects.signals,
            entry,
            *giver,
            Some(*target),
            exact,
            touched.clone(),
            None,
        );
    }
}
