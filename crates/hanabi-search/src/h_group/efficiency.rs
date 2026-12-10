//! Hanab Live's future required efficiency, from public information only.
//! <https://github.com/hanabi/hanabi.github.io/blob/main/misc/efficiency.md>

use hanabi_core::{Card, PlayerView, Rank, Suit};

/// The highest rank each stack can still reach after discarded copies.
fn max_score_per_stack(view: &PlayerView) -> [u8; 5] {
    std::array::from_fn(|suit_index| {
        let suit = Suit::ALL[suit_index];
        Rank::ALL
            .iter()
            .copied()
            .find(|rank| {
                let card = Card::new(suit, *rank);
                view.discard_pile
                    .iter()
                    .filter(|(_, discarded)| *discarded == card)
                    .count()
                    >= usize::from(rank.copies())
            })
            .map_or(5, |rank| rank.number() - 1)
    })
}

/// Discards still available before the final round while keeping max score.
fn max_discards_before_final_round(cards_to_play: u32, deck_size: u32, end_game: u32) -> u32 {
    if end_game > cards_to_play {
        return deck_size + (end_game - cards_to_play - 1) / 2;
    }
    if cards_to_play <= end_game + 1 {
        return deck_size.saturating_sub(1);
    }
    (end_game + deck_size).saturating_sub(cards_to_play)
}

/// Cards still to get per clue the team can still spend, as Hanab Live shows
/// it. `None` once the deck is empty (no future discards to fund clues).
pub(super) fn future_required_efficiency(view: &PlayerView) -> Option<f64> {
    if view.deck_size == 0 {
        return None;
    }
    let heights: [u8; 5] = std::array::from_fn(|suit| {
        u8::try_from(view.play_stacks[suit].len()).expect("standard stack")
    });
    let max_per_stack = max_score_per_stack(view);
    let score: u32 = heights.iter().map(|height| u32::from(*height)).sum();
    let max_score: u32 = max_per_stack.iter().map(|max| u32::from(*max)).sum();
    // Clued cards count as gotten (Good Touch) unless every identity their
    // direct clues allow is already trash.
    let clued_useful = view
        .hands
        .iter()
        .flatten()
        .filter(|card| !card.clues.is_untouched())
        .filter(|card| {
            Suit::ALL.iter().any(|suit| {
                Rank::ALL.iter().any(|rank| {
                    let identity = Card::new(*suit, *rank);
                    card.clues.allows(identity)
                        && rank.number() > heights[suit.index()]
                        && rank.number() <= max_per_stack[suit.index()]
                })
            })
        })
        .count();
    let cards_gotten = score + u32::try_from(clued_useful).expect("hand size");
    let cards_not_gotten = max_score.saturating_sub(cards_gotten);
    let missing_score = max_score.saturating_sub(score);
    let deck_size = u32::try_from(view.deck_size).expect("deck size");
    let end_game = u32::try_from(view.hands.len()).expect("player count");

    let discards = max_discards_before_final_round(missing_score, deck_size, end_game);
    let plays_during_final_round = missing_score.min(end_game + 1);
    let min_plays_before_final_round =
        missing_score.min(end_game + deck_size) - plays_during_final_round;
    let mut missing_per_suit = (0..5)
        .filter(|suit| max_per_stack[*suit] == 5 && heights[*suit] < 5)
        .map(|suit| u32::from(5 - heights[suit]))
        .collect::<Vec<_>>();
    missing_per_suit.sort_unstable();
    let mut played = 0;
    let mut completed_suits = 0;
    for missing in missing_per_suit {
        if played + missing > min_plays_before_final_round {
            break;
        }
        played += missing;
        completed_suits += 1;
    }
    let clues_still_usable = discards + completed_suits + u32::from(view.clue_tokens);
    (clues_still_usable > 0).then(|| f64::from(cards_not_gotten) / f64::from(clues_still_usable))
}

/// The [Pang of Guilt](https://hanabi.github.io/level-11/#the-pang-of-guilt)
/// matters only while the team still needs 2-for-1 clues to win (user ruling,
/// p4v0s2 #31, future efficiency 0.46). At 1.00 or more, every clue must get
/// at least one card, so any cheaper clue (a Save, a fix) must be repaid by a
/// 2-for-1; the reviewed p4v0s1 #1 opening (exactly 1.00) keeps the Pang.
pub(super) fn needs_multi_card_clues(view: &PlayerView) -> bool {
    future_required_efficiency(view).is_some_and(|efficiency| efficiency >= 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hanabi_protocol::HanabiLiveReplay;

    #[test]
    fn reviewed_low_future_efficiency_needs_no_multi_card_clues() {
        // User ruling at p4v0s2 #31: future efficiency 0.46 is low enough
        // that a 1-for-1 play clue carries no Pang of Guilt.
        let replay = HanabiLiveReplay::from_json(include_str!(
            "../../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(30).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let efficiency = future_required_efficiency(&view).unwrap();
        assert!((efficiency - 0.46).abs() < 0.01, "{efficiency}");
        assert!(!needs_multi_card_clues(&view));
    }

    #[test]
    fn starting_four_player_efficiency_matches_hanab_live() {
        // Hanab Live's 4-player 5-suit starting required efficiency is 1.00
        // (25 cards over 25 usable clues), per misc/efficiency.md.
        let replay = HanabiLiveReplay::from_json(include_str!(
            "../../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(0).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let efficiency = future_required_efficiency(&view).unwrap();
        assert!((efficiency - 1.0).abs() < 1e-9, "{efficiency}");
        assert!(needs_multi_card_clues(&view));
    }
}
