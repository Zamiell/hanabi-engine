//! Discard choices: positional, Gentleman's, scored, and known-trash
//! discards.

use hanabi_core::{Action, Card, CardId, MAX_CLUE_TOKENS, PlayerId, PlayerView, Rank};

use super::select_h_group_action;
use crate::{
    HGroupProfile, IdentitySet,
    h_group::{
        hand::finesse_position,
        identity::{is_eventually_useful, is_playable_now},
        model::{CardSet, HGroupInferences, PerspectiveDepth},
        move_kind::HGroupMoveKind,
        perspective::{PerspectiveProjector, ProspectiveTransition},
        rules::{HGroupRuleId, rule_enabled},
        was_clued_before,
    },
};

pub(super) fn positional_discard_is_valid(view: &PlayerView, discard: CardId) -> bool {
    positional_discard_is_valid_for(view, view.observer, discard)
}

pub(super) fn positional_discard_is_valid_for(
    view: &PlayerView,
    player: PlayerId,
    discard: CardId,
) -> bool {
    if view.deck_size > view.hands.len() {
        return true;
    }
    let hand = &view.hands[player.index()];
    let indicated_slot = hand
        .iter()
        .filter(|candidate| candidate.id.index() < discard.index())
        .count();
    player.players_after(view.hands.len()).any(|target| {
        view.hands[target.index()]
            .get(indicated_slot)
            .and_then(|card| card.identity)
            .is_some_and(|identity| is_playable_now(view, identity))
    })
}

/// A chop discard in a Double Discard situation could throw away the last
/// copy just exposed by the previous discard; the team stalls instead (see
/// [`priority::DOUBLE_DISCARD`]).
/// <https://hanabi.github.io/level-9/#double-discard-situations--double-discard-avoidance-dda-severity-2-stalling>
pub(super) fn double_discard_chop(
    view: &PlayerView,
    inferred: &HGroupInferences,
    card: CardId,
) -> bool {
    view.clue_tokens > 0
        && inferred.chops[view.observer.index()] == Some(card)
        && crate::h_group::hand::double_discard_identity(view, Some(card)).is_some()
}

pub(super) fn scored_discard_candidate(
    view: &PlayerView,
    inferred: &HGroupInferences,
    profile: HGroupProfile,
) -> Option<(CardId, u16)> {
    if view.clue_tokens == MAX_CLUE_TOKENS {
        return None;
    }
    let gotten = inferred.gotten();
    let own_hand = &view.hands[view.observer.index()];
    if let Some((card, identity)) = gentlemans_discard_candidate(view, inferred, profile, &gotten) {
        // A Gentleman's Discard exchanges one tempo for a clue token while
        // preserving the playable identity on another player's Finesse
        // Position. That is a small but real improvement over consuming the
        // actor's copy when the transfer is available.
        // Transferring one of three 1s generally loses tempo without enough
        // compensating card value, so retain it as a legal option below the
        // ordinary play. Higher ranks have only two copies and receive the
        // full transfer premium.
        return Some((card, if identity.rank == Rank::One { 400 } else { 450 }));
    }
    let known_trash = convention_known_trash_discard(view, inferred);
    if let Some(card) = known_trash {
        // A known-trash discard recovers a clue with no card-value cost. It
        // beats an ordinary Play Clue, but not an already promised play.
        return Some((card, 410));
    }
    if let Some(card) =
        inferred.chops[view.observer.index()].filter(|card| !inferred.is_saved(*card))
    {
        // Spending a chop is preferable to a low-value tempo/stall clue, but
        // a useful direct Play Clue still takes priority.
        return Some((card, 300));
    }
    (view.deck_size <= view.hands.len())
        .then(|| {
            own_hand.iter().map(|card| card.id).find(|card| {
                !gotten.contains(card)
                    && !inferred.is_saved(*card)
                    && positional_discard_is_valid(view, *card)
            })
        })
        .flatten()
        .map(|card| (card, 275))
}

/// Finds a playable, positively clued own card that can be transferred to an
/// exact matching card on another player's Finesse Position.
///
/// [Gentleman's Discard](https://hanabi.github.io/level-10/#the-gentlemans-discard-gd)
/// is evaluated from the actor's perspective: the actor can see the recipient
/// card even though the earlier clue giver could only project an ordinary play
/// from their own hidden-hand perspective.
pub(super) fn gentlemans_discard_candidate(
    view: &PlayerView,
    inferred: &HGroupInferences,
    profile: HGroupProfile,
    gotten: &CardSet,
) -> Option<(CardId, Card)> {
    if !rule_enabled(profile, HGroupRuleId::SpecialDiscards) {
        return None;
    }
    if inferred.playable_now.len() != 1 {
        // An independent promised play takes Priority. Transferring a
        // different playable card first would delay that established action
        // and is not the tempo-neutral comparison handled here.
        return None;
    }
    let own_hand = &view.hands[view.observer.index()];
    inferred.playable_now.iter().copied().find_map(|candidate| {
        let observed = own_hand.iter().find(|card| card.id == candidate)?;
        if observed.clues.is_untouched() {
            return None;
        }
        let identity = inferred.card(candidate)?.identities.single()?;
        (1..view.hands.len())
            .any(|distance| {
                let player = view.observer.seat_after(distance, view.hands.len());
                finesse_position(&view.hands[player.index()], gotten, 0)
                    .is_some_and(|card| card.identity == Some(identity))
                    && !transfer_delays_next_five(view, profile, candidate, identity, distance)
            })
            .then_some((candidate, identity))
    })
}

/// A transfer's token is not a compensating benefit when playing the card
/// instead lets the very next player finish the suit and refund that token.
/// No intervening player can need the token; transferring to a later seat
/// postpones both plays. This is a scheduling check, not a rank-based bonus.
/// <https://hanabi.github.io/level-10/#the-gentlemans-discard-gd>
pub(super) fn transfer_delays_next_five(
    view: &PlayerView,
    profile: HGroupProfile,
    card: CardId,
    identity: Card,
    recipient_distance: usize,
) -> bool {
    if recipient_distance <= 1 || identity.rank != Rank::Four {
        return false;
    }
    let next = view.observer.next_player(view.hands.len());
    let five = Card::new(identity.suit, Rank::Five);
    if !view.hands[next.index()]
        .iter()
        .any(|held| held.identity == Some(five) && was_clued_before(view, view.turn, held.id))
    {
        return false;
    }
    let after = ProspectiveTransition::successful_play(view, view.observer, card, identity);
    let Some((deductions, _)) = PerspectiveProjector::new(&after, profile)
        .project(next, PerspectiveDepth::NestedRecipients)
    else {
        return false;
    };
    matches!(select_h_group_action(&deductions, profile), Some(Action::Play(due))
        if view.identity(due) == Some(five))
}

/// The convention supplies a safe discard even before literal domains prove
/// the focus trash. Share this scheduling fact with protection valuation.
pub(in crate::h_group) fn fresh_trash_chop_move_focus(
    view: &PlayerView,
    replay: &crate::h_group::model::HGroupState,
) -> Option<CardId> {
    replay.clues.iter().rev().find_map(|clue| {
        let recipient_has_acted = view.history.iter().any(|entry| {
            entry.turn > clue.turn && entry.event.acting_player() == Some(clue.target)
        });
        (clue.target == view.observer
            && !recipient_has_acted
            && replay
                .signals
                .has_at_turn(clue.turn, HGroupMoveKind::TrashChopMove)
            && view.hands[view.observer.index()]
                .iter()
                .any(|card| card.id == clue.focus))
        .then_some(clue.focus)
    })
}

pub(in crate::h_group) fn convention_known_trash_discard(
    view: &PlayerView,
    inferred: &HGroupInferences,
) -> Option<CardId> {
    let gotten = inferred.clued_or_promised();
    // Hands are stored oldest first; leftmost means newest first.
    // https://hanabi.github.io/level-14/#known-trash-discard-order
    // Required discharge discards are handled before this ordinary fallback.
    let hand = &view.hands[view.observer.index()];
    // Test each possible face against another secured copy. Requiring two
    // exactly identified copies misses ambiguous cards whose entire domain
    // is trash (and can incorrectly force an Anxiety play at zero tokens).
    let is_trash = |card: &hanabi_core::ObservedCard| {
        inferred.card(card.id).is_some_and(|note| {
            note.identities.all_nonempty(|identity| {
                !is_eventually_useful(view, identity)
                    || view.hands.iter().flatten().any(|other| {
                        other.id != card.id
                            && gotten.contains(&other.id)
                            && (other.identity == Some(identity)
                                || (other.identity.is_none()
                                    && independent_duplicate_note(inferred, card, other, identity)
                                    && inferred.card(other.id).is_some_and(|other_note| {
                                        other_note.identities == IdentitySet::singleton(identity)
                                    })))
                    })
            })
        })
    };
    hand.iter()
        .rev()
        .find(|card| !card.clues.is_untouched() && is_trash(card))
        .or_else(|| hand.iter().find(|card| is_trash(card)))
        .map(|card| card.id)
}

/// Same-clue collateral can converge on the same successor without proving
/// two physical copies. Neither peer may certify the other's disposal before
/// an independent clue or literal identification establishes the duplicate.
pub(super) fn independent_duplicate_note(
    inferred: &HGroupInferences,
    card: &hanabi_core::ObservedCard,
    other: &hanabi_core::ObservedCard,
    identity: Card,
) -> bool {
    let shared = inferred.clues.iter().find(|clue| {
        clue.new_non_focus.contains(&card.id) && clue.new_non_focus.contains(&other.id)
    });
    shared.is_none_or(|shared| {
        other.clues.pins(identity)
            || inferred.clues.iter().any(|clue| {
                clue.turn > shared.turn
                    && clue.focus == other.id
                    && clue.focus_identities == IdentitySet::singleton(identity)
            })
    })
}
