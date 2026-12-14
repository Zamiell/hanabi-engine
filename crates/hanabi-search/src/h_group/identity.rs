use hanabi_core::{Card, CardId, ObservedEvent, PlayerView, Rank};

use super::{CardSet, ConventionFacts, HGroupCardInference};

/// Identity visible in the source view at its current turn. Historical rule
/// interpretation must use `HistoricalView` instead.
pub(super) fn identity_of(view: &PlayerView, card: CardId) -> Option<Card> {
    view.hands
        .iter()
        .flatten()
        .find(|candidate| candidate.id == card)
        .and_then(|candidate| candidate.identity)
        .or_else(|| {
            view.play_stacks
                .iter()
                .flatten()
                .chain(view.discard_pile.iter())
                .find_map(|(candidate, identity)| (*candidate == card).then_some(*identity))
        })
        .or_else(|| {
            view.history.iter().find_map(|entry| match entry.event {
                ObservedEvent::Played {
                    card: candidate,
                    identity,
                    ..
                }
                | ObservedEvent::Discarded {
                    card: candidate,
                    identity,
                    ..
                } if candidate == card => Some(identity),
                ObservedEvent::Drew {
                    card: candidate,
                    identity: Some(identity),
                    ..
                } if candidate == card => Some(identity),
                _ => None,
            })
        })
}

/// What a view shows of one card.
///
/// `identity_of` returns `None` both for the reader's own card and for a card
/// that is hidden only because the view is a model of another player (a
/// forecast hides the forecaster's own cards from everyone). Code that asks
/// "is this card X?" must decide what a hidden card means; these methods name
/// that decision instead of leaving it to `is_none_or` / `is_some_and`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CardSight {
    /// The view shows the identity.
    Seen(Card),
    /// The card is in the reader's own hand.
    OwnHidden,
    /// The card is not the reader's, but the view withholds its identity.
    ModelHidden,
}

impl CardSight {
    /// True when the card is seen to satisfy `test`, or is hidden: nothing
    /// in this view rules the property out.
    pub(super) fn may_be(self, test: impl FnOnce(Card) -> bool) -> bool {
        match self {
            Self::Seen(card) => test(card),
            Self::OwnHidden | Self::ModelHidden => true,
        }
    }

    /// True only when the card is seen to satisfy `test`. A hidden card is
    /// never evidence.
    pub(super) fn is_seen_as(self, test: impl FnOnce(Card) -> bool) -> bool {
        match self {
            Self::Seen(card) => test(card),
            Self::OwnHidden | Self::ModelHidden => false,
        }
    }

    pub(super) const fn is_hidden(self) -> bool {
        !matches!(self, Self::Seen(_))
    }
}

/// What `view` shows of `card`. See [`CardSight`].
pub(super) fn sight_of(view: &PlayerView, card: CardId) -> CardSight {
    match identity_of(view, card) {
        Some(identity) => CardSight::Seen(identity),
        None if view.hands[view.observer.index()]
            .iter()
            .any(|own| own.id == card) =>
        {
            CardSight::OwnHidden
        }
        None => CardSight::ModelHidden,
    }
}

pub(super) fn is_playable_now(view: &PlayerView, identity: Card) -> bool {
    identity.rank.number()
        == u8::try_from(view.play_stacks[identity.suit.index()].len())
            .expect("a standard stack has at most five cards")
            + 1
}

pub(super) fn is_playable_at(stack_heights: [u8; 5], identity: Card) -> bool {
    identity.rank.number() == stack_heights[identity.suit.index()] + 1
}

/// The identity of one of the reader's own clued cards, when the evidence
/// they held before `turn` leaves exactly one: the literal clues on the card,
/// Good Touch (a clued card is neither trash nor a copy of a clued card they
/// can see), and identities whose every copy they can see elsewhere.
///
/// A view hides its reader's own hand by design, so recognizers that ask
/// "does a clued connector exist?" would otherwise never find one the giver
/// is holding and knows about.
/// <https://hanabi.github.io/level-11/#bluffs-through-already-clued-cards>
pub(super) fn settled_own_identity_before(
    view: &PlayerView,
    card: CardId,
    turn: u32,
) -> Option<Card> {
    let historical;
    let view = if turn < view.turn {
        historical = super::chop_safety::before_historical_turn(view, turn);
        &historical
    } else {
        view
    };
    let own = view.hands[view.observer.index()]
        .iter()
        .find(|held| held.id == card)?;
    if own.identity.is_some() || own.clues.is_untouched() {
        return None;
    }
    let mut candidates = crate::IdentitySet::from_mask(own.clues.identity_mask())
        .iter()
        .filter(|identity| {
            let seen_elsewhere = view
                .hands
                .iter()
                .flatten()
                .filter(|held| held.identity == Some(*identity))
                .count()
                + view
                    .play_stacks
                    .iter()
                    .flatten()
                    .chain(view.discard_pile.iter())
                    .filter(|(_, seen)| seen == identity)
                    .count();
            !card_is_trash(view, *identity)
                && seen_elsewhere < usize::from(identity.rank.copies())
                && !view
                    .hands
                    .iter()
                    .flatten()
                    .any(|held| held.identity == Some(*identity) && !held.clues.is_untouched())
        });
    let only = candidates.next()?;
    candidates.next().is_none().then_some(only)
}

pub(super) fn is_trash_at(stack_heights: [u8; 5], identity: Card) -> bool {
    identity.rank.number() <= stack_heights[identity.suit.index()]
}

pub(super) fn card_is_trash(view: &PlayerView, identity: Card) -> bool {
    usize::from(identity.rank.number()) <= view.play_stacks[identity.suit.index()].len()
}

pub(super) fn is_eventually_useful(view: &PlayerView, identity: Card) -> bool {
    let stack_height = view.play_stacks[identity.suit.index()].len();
    if usize::from(identity.rank.number()) <= stack_height {
        return false;
    }
    Rank::ALL
        .iter()
        .copied()
        .filter(|rank| {
            usize::from(rank.number()) > stack_height && rank.number() < identity.rank.number()
        })
        .all(|rank| {
            let lower = Card::new(identity.suit, rank);
            view.discard_pile
                .iter()
                .filter(|(_, card)| *card == lower)
                .count()
                < usize::from(rank.copies())
        })
}

/// Duplicate accounting requires clued or promised copies, not merely protected
/// ones. A Chop-Moved copy still needs information before its owner can play it.
/// <https://hanabi.github.io/beginner/good-touch-principle>
pub(super) fn is_convention_trash(
    view: &PlayerView,
    identity: Card,
    clued_or_promised: &CardSet,
    own_notes: &[HGroupCardInference],
) -> bool {
    if !is_eventually_useful(view, identity) {
        return true;
    }
    view.hands
        .iter()
        .flatten()
        .filter(|card| clued_or_promised.contains(&card.id))
        .filter(|card| {
            card.identity == Some(identity)
                || (card.identity.is_none()
                    && own_notes.iter().any(|note| {
                        note.card == card.id
                            && note.identities.len() == 1
                            && note.identities.contains(identity)
                    }))
        })
        .take(2)
        .count()
        >= 2
}

/// Whether this specific card is useless because its identity is either
/// already played or already represented by another protected card.
///
/// Unlike [`is_convention_trash`], this form is suitable while compiling a
/// clue event: the newly touched card may still have several possible
/// identities, and each possibility must be checked against exact convention
/// facts established elsewhere on the board.
pub(super) fn is_card_identity_accounted_trash(
    view: &PlayerView,
    card: CardId,
    identity: Card,
    stack_heights: [u8; 5],
    gotten: &CardSet,
    convention_facts: &ConventionFacts,
) -> bool {
    identity.rank.number() <= stack_heights[identity.suit.index()]
        || gotten.iter().copied().any(|other| {
            other != card
                && (identity_of(view, other) == Some(identity)
                    || convention_facts.known_identity(other) == Some(identity))
        })
}
