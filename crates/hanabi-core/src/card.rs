use core::fmt;

use crate::{IDENTITY_COUNT, STANDARD_DECK_SIZE};

/// A suit in standard five-color Hanabi.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[repr(u8)]
pub enum Suit {
    Red,
    Yellow,
    Green,
    Blue,
    Purple,
}

impl Suit {
    pub const ALL: [Self; 5] = [
        Self::Red,
        Self::Yellow,
        Self::Green,
        Self::Blue,
        Self::Purple,
    ];

    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// The suit at `index` in [`Suit::ALL`] order (Hanab Live's suit index),
    /// or `None` outside the five standard suits.
    #[must_use]
    pub const fn from_index(index: usize) -> Option<Self> {
        if index < Self::ALL.len() {
            Some(Self::ALL[index])
        } else {
            None
        }
    }

    /// The suit's lowercase initial, as in the short card label `r1`.
    #[must_use]
    pub const fn letter(self) -> char {
        match self {
            Self::Red => 'r',
            Self::Yellow => 'y',
            Self::Green => 'g',
            Self::Blue => 'b',
            Self::Purple => 'p',
        }
    }
}

impl fmt::Display for Suit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Red => "red",
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Blue => "blue",
            Self::Purple => "purple",
        };
        formatter.write_str(name)
    }
}

/// A rank in standard Hanabi.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[repr(u8)]
pub enum Rank {
    One = 1,
    Two = 2,
    Three = 3,
    Four = 4,
    Five = 5,
}

impl Rank {
    pub const ALL: [Self; 5] = [Self::One, Self::Two, Self::Three, Self::Four, Self::Five];

    #[must_use]
    pub const fn number(self) -> u8 {
        self as u8
    }

    #[must_use]
    pub const fn index(self) -> usize {
        self.number() as usize - 1
    }

    /// The rank whose [`Rank::number`] is `number`, or `None` outside 1–5.
    /// A stack of height `h` next needs `Rank::from_number(h + 1)`.
    #[must_use]
    pub const fn from_number(number: u8) -> Option<Self> {
        match number {
            1 => Some(Self::One),
            2 => Some(Self::Two),
            3 => Some(Self::Three),
            4 => Some(Self::Four),
            5 => Some(Self::Five),
            _ => None,
        }
    }

    #[must_use]
    pub const fn copies(self) -> u8 {
        match self {
            Self::One => 3,
            Self::Two | Self::Three | Self::Four => 2,
            Self::Five => 1,
        }
    }
}

impl fmt::Display for Rank {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.number())
    }
}

/// The identity of a physical card.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Card {
    pub suit: Suit,
    pub rank: Rank,
}

impl Card {
    #[must_use]
    pub const fn new(suit: Suit, rank: Rank) -> Self {
        Self { suit, rank }
    }

    /// Stable index in the [`IDENTITY_COUNT`] standard suit-rank identities:
    /// suit-major, so red 1 is 0 and purple 5 is 24.
    #[must_use]
    pub const fn index(self) -> usize {
        self.suit.index() * Rank::ALL.len() + self.rank.index()
    }

    /// The inverse of [`Card::index`], or `None` at or beyond
    /// [`IDENTITY_COUNT`].
    #[must_use]
    pub const fn from_index(index: usize) -> Option<Self> {
        if index >= IDENTITY_COUNT {
            return None;
        }
        let Some(suit) = Suit::from_index(index / Rank::ALL.len()) else {
            return None;
        };
        Some(Self::new(suit, Rank::ALL[index % Rank::ALL.len()]))
    }

    /// The next card of the same suit (red 2 for red 1), or `None` for a 5.
    #[must_use]
    pub const fn successor(self) -> Option<Self> {
        match Rank::from_number(self.rank.number() + 1) {
            Some(rank) => Some(Self::new(self.suit, rank)),
            None => None,
        }
    }

    /// The previous card of the same suit (red 1 for red 2), or `None` for a 1.
    #[must_use]
    pub const fn predecessor(self) -> Option<Self> {
        match Rank::from_number(self.rank.number() - 1) {
            Some(rank) => Some(Self::new(self.suit, rank)),
            None => None,
        }
    }

    /// The cards that must be played, in order, between a stack of this suit
    /// at `stack_height` and this card: ranks `stack_height + 1` up to, but
    /// excluding, this card's rank. Empty when the card is playable now or
    /// already played.
    pub fn connectors(self, stack_height: u8) -> impl DoubleEndedIterator<Item = Self> + Clone {
        (stack_height.saturating_add(1)..self.rank.number())
            .filter_map(Rank::from_number)
            .map(move |rank| Self::new(self.suit, rank))
    }

    /// A compact label such as `r1` for red 1, as in Hanab Live notes.
    #[must_use]
    pub fn short_label(self) -> String {
        format!("{}{}", self.suit.letter(), self.rank.number())
    }
}

impl fmt::Display for Card {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} {}", self.suit, self.rank)
    }
}

/// Returns the [`STANDARD_DECK_SIZE`] cards in a standard five-color deck.
///
/// The order is stable but intentionally unshuffled. A caller controls the
/// order supplied to [`crate::FullState::new_standard`], which makes tests and
/// exact world enumeration reproducible.
#[must_use]
pub fn standard_deck() -> Vec<Card> {
    let mut deck = Vec::with_capacity(STANDARD_DECK_SIZE);
    for suit in Suit::ALL {
        for rank in Rank::ALL {
            deck.extend(core::iter::repeat_n(
                Card::new(suit, rank),
                rank.copies().into(),
            ));
        }
    }
    deck
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexes_round_trip() {
        for (index, suit) in Suit::ALL.into_iter().enumerate() {
            assert_eq!(Suit::from_index(index), Some(suit));
        }
        assert_eq!(Suit::from_index(5), None);
        for rank in Rank::ALL {
            assert_eq!(Rank::from_number(rank.number()), Some(rank));
        }
        assert_eq!(Rank::from_number(0), None);
        assert_eq!(Rank::from_number(6), None);
        for index in 0..IDENTITY_COUNT {
            assert_eq!(Card::from_index(index).map(Card::index), Some(index));
        }
        assert_eq!(Card::from_index(IDENTITY_COUNT), None);
        assert_eq!(standard_deck().len(), STANDARD_DECK_SIZE);
    }

    #[test]
    fn rank_navigation_stops_at_the_ends_of_a_suit() {
        let card = |rank| Card::new(Suit::Blue, rank);
        assert_eq!(card(Rank::One).successor(), Some(card(Rank::Two)));
        assert_eq!(card(Rank::Five).successor(), None);
        assert_eq!(card(Rank::Two).predecessor(), Some(card(Rank::One)));
        assert_eq!(card(Rank::One).predecessor(), None);
        assert_eq!(
            card(Rank::Four).connectors(1).collect::<Vec<_>>(),
            [card(Rank::Two), card(Rank::Three)]
        );
        assert_eq!(card(Rank::Two).connectors(1).count(), 0);
        assert_eq!(card(Rank::Two).connectors(4).count(), 0);
        assert_eq!(card(Rank::Five).connectors(5).count(), 0);
    }

    #[test]
    fn short_labels_use_suit_initials() {
        assert_eq!(Card::new(Suit::Purple, Rank::Three).short_label(), "p3");
        assert_eq!(Card::new(Suit::Red, Rank::One).to_string(), "red 1");
    }
}
