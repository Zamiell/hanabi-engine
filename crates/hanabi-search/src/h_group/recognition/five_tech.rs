//! 5's Tech recognition.
//! <https://hanabi.github.io/level-19/>

use super::{
    CardId, CardSet, Clue, ConnectionManager, ConnectionObligation, ConnectionTransitionReason,
    ConventionJournal, HGroupClueInterpretation, HGroupConnectionKind, HGroupMoveKind,
    HGroupRuleEffects, HGroupTurnContext, IdentitySet, ObservedEvent, ObservedHistoryEntry,
    PlayerView, PromiseId, Rank, chop, finesse_position_id, five_pulled_card, is_playable_at,
    protected_cards, push_signal, same_turn_signal, was_clued_before,
};

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(in crate::h_group) fn apply_five_tech_effects(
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
    let chop_moved: &mut CardSet = effects.chop_moved;
    let pending: &mut ConnectionManager = effects.pending;
    let forced_playable: &mut CardSet = effects.forced_playable;
    let implicit_saves: &mut Vec<(CardId, IdentitySet)> = effects.implicit_saves;
    let signals: &mut ConventionJournal = effects.signals;
    // Sources: https://hanabi.github.io/level-19/#the-early-5s-chop-move
    // https://hanabi.github.io/level-19/#the-5-pull
    // https://hanabi.github.io/level-19/#the-5-number-ejection-5ne
    // https://hanabi.github.io/level-19/#the-5-number-discharge-5nd
    let ObservedEvent::Clued {
        giver,
        target,
        clue: Clue::Rank(Rank::Five),
        touched,
        ..
    } = &entry.event
    else {
        return;
    };
    if touched.is_empty() {
        return;
    }
    let repeated_five = touched
        .iter()
        .all(|card| was_clued_before(view, entry.turn, *card));
    let gotten = protected_cards(explicitly_clued, invisibly_clued, chop_moved);
    let target_chop = chop(&hands[target.index()], &gotten);
    let visible_saved_two = clues
        .iter()
        .rev()
        .filter(|interpretation| interpretation.turn < entry.turn)
        .filter(|interpretation| interpretation.target != *target)
        .filter(|interpretation| !interpretation.save_identities.is_empty())
        .find_map(|interpretation| {
            let twos = interpretation
                .save_identities
                .iter()
                .filter(|identity| identity.rank == Rank::Two)
                .collect::<IdentitySet>();
            (!twos.is_empty()).then_some(twos)
        });
    if repeated_five
        && same_turn_signal(signals, entry.turn, HGroupMoveKind::FiveStall)
        && same_turn_signal(signals, entry.turn, HGroupMoveKind::Stall)
        && let (Some(chop), Some(identities)) = (target_chop, visible_saved_two)
    {
        // Interaction Between 2 Saves & 5 Stalls: the receiver excludes
        // their chop (the giver could have saved it directly) and writes
        // elimination notes on every otherwise-unclued off-chop card.
        // Source: https://hanabi.github.io/level-19/#interaction-between-2-saves--5-stalls
        let candidates = view.hands[target.index()]
            .iter()
            .filter(|card| {
                card.id != chop
                    && !touched.contains(&card.id)
                    && !explicitly_clued.contains(&card.id)
                    && identities
                        .iter()
                        .any(|identity| card.clues.allows(identity))
            })
            .map(|card| card.id)
            .collect::<Vec<_>>();
        if !candidates.is_empty() {
            implicit_saves.extend(candidates.iter().copied().map(|card| (card, identities)));
            push_signal(
                signals,
                entry,
                *giver,
                Some(*target),
                HGroupMoveKind::FiveStall,
                touched.clone(),
                None,
            );
            return;
        }
    }
    if signals
        .iter()
        .any(|signal| signal.turn == entry.turn && signal.kind == HGroupMoveKind::FiveStall)
    {
        return;
    }
    // Save clues take precedence over 5 tech. A rank-5 clue that can be a
    // 5 Save cannot simultaneously pull the adjacent card.
    if clues.last().is_some_and(|interpretation| {
        interpretation.turn == entry.turn && !interpretation.save_identities.is_empty()
    }) {
        return;
    }
    let Some(pulled) = five_pulled_card(&hands[target.index()], touched, &gotten) else {
        return;
    };
    let Some(identity) = view.identity(pulled) else {
        return;
    };
    let height = stack_heights[identity.suit.index()];
    let actor = giver.next_player(hands.len());
    let (kind, forced) = if identity.rank.number() <= height {
        let Some(card) = finesse_position_id(&hands[actor.index()], &gotten, 2).filter(|card| {
            crate::h_group::sight_of(view, *card)
                .is_seen_as(|candidate| is_playable_at(stack_heights, candidate))
        }) else {
            return;
        };
        chop_moved.insert(pulled);
        (HGroupMoveKind::FiveNumberDischarge, Some(card))
    } else if identity.rank.number() == height + 1 {
        (HGroupMoveKind::FivePull, Some(pulled))
    } else if identity.rank.number() == height + 2 {
        if actor == *target {
            return;
        }
        let connector = identity
            .predecessor()
            .expect("the identity is two ranks above its stack");
        let Some(card) = finesse_position_id(&hands[actor.index()], &gotten, 0)
            .filter(|card| view.identity(*card) == Some(connector))
        else {
            return;
        };
        pending.cancel_where(
            entry.turn,
            ConnectionTransitionReason::Superseded,
            |connection| connection.actor == actor || connection.actor == *target,
        );
        pending.start(
            entry.turn,
            ConnectionObligation {
                promise: PromiseId::UNASSIGNED,
                actor,
                cards: vec![card],
                expected: connector,
                focus_identity: identity,
                kind: HGroupConnectionKind::Finesse,
                focus: pulled,
                step: 0,
            },
        );
        pending.start(
            entry.turn,
            ConnectionObligation {
                promise: PromiseId::UNASSIGNED,
                actor: *target,
                cards: vec![pulled],
                expected: identity,
                focus_identity: identity,
                kind: HGroupConnectionKind::Finesse,
                focus: pulled,
                step: 1,
            },
        );
        (HGroupMoveKind::FivePull, None)
    } else {
        let Some(card) = finesse_position_id(&hands[actor.index()], &gotten, 1).filter(|card| {
            crate::h_group::sight_of(view, *card)
                .is_seen_as(|candidate| is_playable_at(stack_heights, candidate))
        }) else {
            return;
        };
        chop_moved.insert(pulled);
        (HGroupMoveKind::FiveNumberEjection, Some(card))
    };
    if let Some(forced) = forced {
        pending.cancel_where(
            entry.turn,
            ConnectionTransitionReason::Superseded,
            |connection| connection.actor == actor,
        );
        forced_playable.insert(forced);
    }
    push_signal(
        signals,
        entry,
        *giver,
        Some(*target),
        kind,
        touched.clone(),
        touched.iter().find_map(|card| view.identity(*card)),
    );
    if matches!(
        kind,
        HGroupMoveKind::FiveNumberEjection | HGroupMoveKind::FiveNumberDischarge
    ) {
        push_signal(
            signals,
            entry,
            *giver,
            Some(*target),
            if kind == HGroupMoveKind::FiveNumberEjection {
                HGroupMoveKind::Ejection
            } else {
                HGroupMoveKind::Discharge
            },
            touched.clone(),
            touched.iter().find_map(|card| view.identity(*card)),
        );
    }
}
