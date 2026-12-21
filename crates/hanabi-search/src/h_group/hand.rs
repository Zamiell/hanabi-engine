use hanabi_core::{Card, CardId, Clue, ObservedCard, ObservedEvent, PlayerId, PlayerView, Rank};

use super::CardSet;

/// The starting hand size ([`hanabi_core::hand_size`]) at a table of
/// `players`, as views count them.
pub(crate) fn hand_size_for(players: usize) -> usize {
    hanabi_core::hand_size(u8::try_from(players).unwrap_or(u8::MAX))
}

/// The cards in `target`'s hand that `clue` would touch, as `view` sees them.
/// Cards whose identity the view does not show (the observer's own) are left
/// out.
pub(crate) fn touched_cards(view: &PlayerView, target: PlayerId, clue: Clue) -> Vec<CardId> {
    view.hands[target.index()]
        .iter()
        .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
        .map(|card| card.id)
        .collect()
}

pub(super) fn chop(hand: &[CardId], gotten: &CardSet) -> Option<CardId> {
    hand.iter().copied().find(|card| !gotten.contains(card))
}

pub(super) fn finesse_position<'a>(
    hand: &'a [ObservedCard],
    gotten: &CardSet,
    position: usize,
) -> Option<&'a ObservedCard> {
    hand.iter()
        .rev()
        .filter(|card| !gotten.contains(&card.id))
        .nth(position)
}

pub(super) fn finesse_position_id(
    hand: &[CardId],
    gotten: &CardSet,
    position: usize,
) -> Option<CardId> {
    hand.iter()
        .rev()
        .filter(|card| !gotten.contains(card))
        .nth(position)
        .copied()
}

pub(super) fn five_pulled_card(
    hand: &[CardId],
    touched: &[CardId],
    gotten: &CardSet,
) -> Option<CardId> {
    let five_position = touched
        .iter()
        .copied()
        .filter(|card| !gotten.contains(card))
        .filter_map(|card| {
            hand.iter()
                .position(|candidate| *candidate == card)
                .map(|position| (position, card))
        })
        .max_by_key(|(position, _)| *position)
        .map(|(position, _)| position)?;
    hand[..five_position]
        .iter()
        .rev()
        .copied()
        .find(|card| !gotten.contains(card))
}

/// Returns the single card moved by a
/// [5's Chop Move](https://hanabi.github.io/level-4/#the-5s-chop-move-5cm).
///
/// The rightmost touched 5 is the boundary. Counting only cards that were
/// previously unclued or unmoved, it is a 5CM exactly when the next card to
/// its right is the recipient's current chop.
pub(super) fn five_chop_moved_card(
    hand: &[CardId],
    touched: &[CardId],
    gotten: &CardSet,
) -> Option<CardId> {
    let boundary = touched
        .iter()
        .filter_map(|card| hand.iter().position(|candidate| candidate == card))
        .min()?;
    let moved = hand[..boundary]
        .iter()
        .rev()
        .copied()
        .find(|card| !gotten.contains(card))?;
    (chop(hand, gotten) == Some(moved)).then_some(moved)
}

pub(super) fn focus(
    hand: &[CardId],
    touched: &[CardId],
    chop: Option<CardId>,
    gotten: &CardSet,
) -> Option<CardId> {
    let newly_touched = touched
        .iter()
        .copied()
        .filter(|card| !gotten.contains(card))
        .collect::<Vec<_>>();
    match newly_touched.as_slice() {
        [] => hand
            .iter()
            .rev()
            .copied()
            .find(|card| touched.contains(card)),
        [only] => Some(*only),
        _ if chop.is_some_and(|card| touched.contains(&card)) => chop,
        _ => hand
            .iter()
            .rev()
            .copied()
            .find(|card| newly_touched.contains(card)),
    }
}

/// Non-5 last copies eligible by identity for the Critical Save convention.
/// This does not check chop position or clue legality. Unlike a physical
/// last-copy predicate, it deliberately excludes 5s, which use 5 Saves.
pub(super) fn is_critical_save_identity(view: &PlayerView, identity: Card) -> bool {
    identity.rank != Rank::Five
        && view
            .discard_pile
            .iter()
            .filter(|(_, discarded)| *discarded == identity)
            .count()
            + 1
            == usize::from(identity.rank.copies())
}

pub(super) fn remove_card(hand: &mut Vec<CardId>, card: CardId) {
    if let Some(position) = hand.iter().position(|candidate| *candidate == card) {
        hand.remove(position);
    }
}

/// The card whose last copy the observer could discard next: the previous
/// player discarded (or misplayed) a non-trash card that has exactly one copy
/// left, the observer cannot see that copy in another hand, and the
/// observer's clues do not rule out that identity on `chop`.
/// Discarding chop then is a Double Discard; the team stalls instead.
/// <https://hanabi.github.io/level-9/#double-discard-situations--double-discard-avoidance-dda-severity-2-stalling>
/// Clue recognition applies the same test to the giver's chop.
pub(super) fn double_discard_identity(view: &PlayerView, chop: Option<CardId>) -> Option<Card> {
    let removed_identity = |event: &ObservedEvent| match *event {
        ObservedEvent::Discarded { identity, .. }
        | ObservedEvent::Played {
            identity,
            successful: false,
            ..
        } => Some(identity),
        _ => None,
    };
    let previous = view
        .history
        .iter()
        .rev()
        .find(|entry| !matches!(entry.event, ObservedEvent::Drew { .. }))?;
    let identity = removed_identity(&previous.event)?;
    let removed = view
        .history
        .iter()
        .filter(|entry| removed_identity(&entry.event) == Some(identity))
        .count();
    let chop = view.hands[view.observer.index()]
        .iter()
        .find(|card| Some(card.id) == chop)?;
    // A remaining copy visible in someone else's hand cannot be on chop.
    let visible_elsewhere = view
        .hands
        .iter()
        .flatten()
        .any(|card| card.identity == Some(identity));
    (removed + 1 == usize::from(identity.rank.copies())
        && !super::card_is_trash(view, identity)
        && !visible_elsewhere
        && chop.clues.allows(identity))
    .then_some(identity)
}
