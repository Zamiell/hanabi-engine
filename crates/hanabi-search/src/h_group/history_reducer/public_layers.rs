//! Public demonstration of a layer must survive nested hidden hands.
//! <https://hanabi.github.io/level-5/#the-layered-finesse>

use hanabi_core::{
    Card, CardId, Clue, ObservedEvent, ObservedHistoryEntry, PlayerId, PlayerView, Rank,
};

use super::ReplayReducer;
use crate::h_group::{hand::finesse_position_id, identity::sight_of, model::CardSet};

pub(super) struct DemonstratedLayer {
    pub(super) clue_index: usize,
    pub(super) actor: PlayerId,
    pub(super) expected: Card,
    pub(super) focus_identity: Card,
    pub(super) cards: Vec<CardId>,
}

impl ReplayReducer {
    /// Recover a uniquely attributable delayed colour clue when a nested view
    /// cannot see the blind player's remaining cards. The public off-colour
    /// play supplies the evidence; no hidden card is assigned the promised
    /// identity.
    pub(super) fn demonstrated_hidden_layer(
        &self,
        view: &PlayerView,
        entry: &ObservedHistoryEntry,
    ) -> Option<DemonstratedLayer> {
        let hands = &self.hands;
        let clues = &self.clues;
        let facts = &self.facts;
        let explicitly_clued: &CardSet = &self.cards.explicitly_clued;
        let forced_playable: &CardSet = &self.cards.forced_playable;
        let pending = &self.pending_connections;
        let heights = self.stack_heights;
        let ObservedEvent::Played {
            player,
            card,
            identity,
            successful: true,
        } = entry.event
        else {
            return None;
        };
        if explicitly_clued.contains(&card)
            || forced_playable.contains(&card)
            || pending.iter().any(|connection| connection.actor == player)
            || finesse_position_id(&hands[player.index()], explicitly_clued, 0) != Some(card)
            || !hands[player.index()]
                .iter()
                .any(|card| sight_of(view, *card).is_hidden())
        {
            return None;
        }
        let mut candidates = clues.iter().enumerate().filter_map(|(clue_index, clue)| {
            let Clue::Suit(suit) = clue.clue else {
                return None;
            };
            let height = clue.stack_heights[suit.index()];
            // A demonstrated Reverse/Layered Finesse may connect past the giver
            // to a non-adjacent recipient. Attribution comes from the unique
            // unresolved colour clue to a teammate, not adjacency to its recipient.
            // A self-connection needs its own interpretation evidence; an unrelated
            // blind play cannot retroactively demonstrate one's own old clue.
            if clue.giver == player
                || clue.target == player
                || clue.giver.next_player(hands.len()) == player
                || clue.turn + 1 >= entry.turn
                || suit == identity.suit
                || !hands[clue.target.index()].contains(&clue.focus)
                || !clue.save_identities.is_empty()
                || heights[suit.index()] != height
            {
                return None;
            }
            let focus_identity = Card::new(suit, Rank::from_number(height + 2)?);
            let expected = focus_identity
                .predecessor()
                .expect("a rank-2-or-higher focus has a predecessor");
            if !facts[clue.focus.index()].allows(focus_identity)
                || sight_of(view, clue.focus).is_seen_as(|known| known != focus_identity)
            {
                return None;
            }
            Some(DemonstratedLayer {
                clue_index,
                actor: player,
                expected,
                focus_identity,
                cards: hands[player.index()]
                    .iter()
                    .rev()
                    .copied()
                    .filter(|card| !explicitly_clued.contains(card))
                    .collect(),
            })
        });
        let candidate = candidates.next()?;
        // An ambiguous attribution is not shared proof of either clue's meaning.
        candidates.next().is_none().then_some(candidate)
    }
}
