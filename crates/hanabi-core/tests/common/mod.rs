//! Deck helpers shared by the rules-level integration tests of `hanabi-core`
//! and `hanabi-search` (which includes this file by path).

use hanabi_core::{Card, Rank, Suit, standard_deck};

pub(crate) fn card(suit: Suit, rank: Rank) -> Card {
    Card::new(suit, rank)
}

/// A standard deck reordered so that it begins with `prefix`.
pub(crate) fn deck_with_prefix(prefix: &[Card]) -> Vec<Card> {
    let mut deck = standard_deck();
    for (index, wanted) in prefix.iter().enumerate() {
        let found = deck[index..]
            .iter()
            .position(|candidate| candidate == wanted)
            .map(|offset| index + offset)
            .expect("test prefix must not exceed standard card multiplicities");
        deck.swap(index, found);
    }
    deck
}
