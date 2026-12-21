use core::fmt;

use crate::{Card, CardId, PlayerId, Rank, Suit};

/// A standard color or rank clue.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Clue {
    Suit(Suit),
    Rank(Rank),
}

impl Clue {
    #[must_use]
    pub fn matches(self, card: Card) -> bool {
        match self {
            Self::Suit(suit) => card.suit == suit,
            Self::Rank(rank) => card.rank == rank,
        }
    }

    /// Whether this is a color (suit) clue rather than a rank clue.
    #[must_use]
    pub const fn is_color(self) -> bool {
        matches!(self, Self::Suit(_))
    }
}

/// The clue's value as players name it: `red` or `3`.
impl fmt::Display for Clue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Suit(suit) => suit.fmt(formatter),
            Self::Rank(rank) => rank.fmt(formatter),
        }
    }
}

/// An action selected by the current player.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Action {
    Play(CardId),
    Discard(CardId),
    Clue { target: PlayerId, clue: Clue },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clues_display_their_value() {
        assert_eq!(Clue::Suit(Suit::Green).to_string(), "green");
        assert_eq!(Clue::Rank(Rank::Four).to_string(), "4");
        assert!(Clue::Suit(Suit::Green).is_color());
        assert!(!Clue::Rank(Rank::Four).is_color());
    }
}
