//! What a clue tells its recipient about their own focus.

use super::{
    Card, CardSet, Clue, HGroupClueInterpretation, HGroupClueKind, HGroupInferences,
    HGroupMoveKind, IdentitySet, LogicalDeductions, ObservedEvent, Rank, delayed_focus_identities,
    find_prompt, identities_at_distance_at, is_playable_now, played_after, was_clued_before,
};

#[expect(clippy::too_many_lines)]
pub(in crate::h_group) fn infer_clue_to_self(
    deductions: &LogicalDeductions,
    clue: &HGroupClueInterpretation,
    explicitly_clued: &CardSet,
    inferred: &mut HGroupInferences,
) {
    if inferred.signals.iter().any(|signal| {
        signal.turn == clue.turn
            && matches!(
                signal.kind,
                HGroupMoveKind::Ejection
                    | HGroupMoveKind::Discharge
                    | HGroupMoveKind::FiveColorEjection
                    | HGroupMoveKind::UnknownTrashDischarge
                    | HGroupMoveKind::UnknownDupeDischarge
            )
    }) {
        // These moves use the clue only as an instruction to another reacting
        // player. They do not also promise that the clue focus should play.
        return;
    }
    if let Some(bluff_card) = inferred.signals.iter().find_map(|signal| {
        (signal.kind == HGroupMoveKind::Bluff
            && signal.cards.len() >= 2
            && signal.cards.last() == Some(&clue.focus)
            && signal.turn >= clue.turn)
            .then(|| signal.cards.first().copied())
            .flatten()
    }) {
        if deductions.view().hands[deductions.view().observer.index()]
            .iter()
            .any(|card| card.id == bluff_card)
            && !inferred.playable_now.contains(&bluff_card)
        {
            inferred.playable_now.push(bluff_card);
        }
        // Once the immediately following blind play disconnects from the
        // clue, the target knows the focus is merely one-away-from-playable.
        // It must be held rather than played as the imagined connector.
        return;
    }
    let view = deductions.view();
    let demonstrated_ejection = matches!(clue.clue, Clue::Suit(_))
        && !clue.new_non_focus.is_empty()
        && deductions
            .possible_identities(clue.focus)
            .is_some_and(|identities| {
                identities
                    .iter()
                    .any(|identity| identity.rank == Rank::Five)
            })
        && view.history.iter().any(|entry| {
            entry.turn == clue.turn + 1
                && matches!(
                    entry.event,
                    ObservedEvent::Played {
                        player,
                        card,
                        successful: true,
                        ..
                    } if player == clue.giver.next_player(view.hands.len())
                        && !was_clued_before(view, entry.turn, card)
                )
        });
    if demonstrated_ejection {
        // The target cannot see that its own focus is a 5. The intervening
        // player's immediate blind play is the public proof that the clue was
        // a 5 Color Ejection, not a direct Play clue on the focus.
        return;
    }
    let allow_direct_play = match clue.kind {
        HGroupClueKind::Save(_) => return,
        HGroupClueKind::PlayOrSave if inferred.is_saved(clue.focus) => return,
        HGroupClueKind::Play | HGroupClueKind::PlayOrSave => true,
        HGroupClueKind::Unrecognized => false,
    };

    let Some(logical_possibilities) = deductions.possible_identities(clue.focus) else {
        return;
    };
    let convention_possibilities = inferred
        .card(clue.focus)
        .map_or(clue.focus_identities, |card| card.identities)
        .intersection(clue.focus_identities);
    let focus_possibilities = logical_possibilities.intersection(convention_possibilities);
    if focus_possibilities.is_empty() {
        return;
    }
    let direct = identities_at_distance_at(focus_possibilities, clue.stack_heights, 0);
    let delayed = delayed_focus_identities(
        focus_possibilities,
        clue.stack_heights,
        view,
        explicitly_clued,
        clue.focus,
    );
    let live_direct = direct
        .iter()
        .filter(|identity| is_playable_now(view, *identity))
        .collect::<IdentitySet>();
    let prompt_identities = delayed
        .iter()
        .filter_map(|identity| {
            let connector = Card::new(
                identity.suit,
                Rank::from_number(clue.stack_heights[identity.suit.index()] + 1)
                    .expect("a delayed identity's stack is incomplete"),
            );
            is_playable_now(view, connector).then_some(connector)
        })
        .collect::<IdentitySet>();
    // Once connecting plays made after this clue have brought any promised
    // focus identity into the playable position, the focus is due. This must
    // use the current stack rather than only identities that were immediately
    // playable when the clue was given: an existing multi-card line can move
    // a delayed focus several ranks while the clue waits.
    let demonstrated_focus = focus_possibilities
        .iter()
        .filter(|identity| is_playable_now(view, *identity))
        .collect::<IdentitySet>();
    let all_possibilities_completed = demonstrated_focus == focus_possibilities
        && demonstrated_focus.iter().all(|identity| {
            identity
                .predecessor()
                .is_some_and(|connector| played_after(view, clue.turn, connector))
        });
    let completed_good_touch_chain = matches!(clue.clue, Clue::Suit(_))
        && focus_possibilities.iter().next().is_some_and(|first| {
            focus_possibilities
                .iter()
                .all(|identity| identity.suit == first.suit)
        })
        && clue.touched.iter().copied().any(|card| {
            card != clue.focus
                && explicitly_clued.contains(&card)
                && inferred
                    .card(card)
                    .is_some_and(|note| note.identities == focus_possibilities)
        })
        && demonstrated_focus.iter().any(|identity| {
            identity.rank.index()
                == focus_possibilities
                    .iter()
                    .map(|candidate| candidate.rank.index())
                    .min()
                    .expect("focus possibilities are non-empty")
                && identity
                    .predecessor()
                    .is_some_and(|connector| played_after(view, clue.turn, connector))
        });
    // https://hanabi.github.io/level-1/#good-touch-principle
    // A same-suit clue can correlate two previously gotten cards as the next
    // two ranks. Once the predecessor of the lower identity plays, the focus
    // is that lower identity and the matching non-focus card is its successor.
    // This exception does not apply to a rank clue whose alternatives span
    // suits; one demonstrated connector cannot resolve those alternatives.
    let completed_connection = all_possibilities_completed || completed_good_touch_chain;
    if allow_direct_play
        && completed_connection
        && !demonstrated_focus.is_empty()
        && !inferred.playable_now.contains(&clue.focus)
    {
        inferred.playable_now.push(clue.focus);
        return;
    }

    let direct_identities_claimed = live_direct.all_nonempty(|identity| {
        view.hands.iter().flatten().any(|card| {
            card.id != clue.focus
                && explicitly_clued.contains(&card.id)
                && (card.identity == Some(identity)
                    || inferred
                        .card(card.id)
                        .is_some_and(|note| note.identities.contains(identity)))
        })
    });
    // A Self-Prompt only exists when no unclaimed identity allowed for the
    // focus can be played immediately. Good Touch may eliminate the direct
    // identities when matching cards are already promised elsewhere.
    if allow_direct_play
        && !live_direct.is_empty()
        && focus_possibilities.without(live_direct).is_empty()
        && !direct_identities_claimed
        && !inferred.playable_now.contains(&clue.focus)
    {
        inferred.playable_now.push(clue.focus);
    } else if allow_direct_play
        && live_direct.is_empty()
        && let Some(connection) = find_prompt(
            deductions,
            explicitly_clued,
            &inferred.cards,
            true,
            clue.focus,
            prompt_identities,
            clue.focus,
        )
    {
        inferred.connection = Some(connection);
    }
}
