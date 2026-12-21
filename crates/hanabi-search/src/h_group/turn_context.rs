use std::rc::Rc;

use hanabi_core::{
    Card, CardId, ClueFacts, ObservedEvent, ObservedHistoryEntry, PlayerId, PlayerView,
};

use super::CardSet;

/// Identity information legally available immediately before one history turn.
///
/// This deliberately has no escape hatch to the current/future identity table.
/// Rules that interpret an old event receive this view, which prevents a later
/// play, discard, or draw from changing the meaning assigned to that event.
///
/// Construction indexes every card's answer in one pass over the view, so
/// [`Self::identity`] is a table lookup rather than a scan of the history.
#[derive(Clone)]
pub(super) struct HistoricalView<'a> {
    source: &'a PlayerView,
    turn: u32,
    identities: Rc<[Option<Card>]>,
}

/// What one pass over a view records for a card; see [`HistoricalView::new`].
#[derive(Clone, Copy, Default)]
struct CardRecord {
    /// The first draw of the card: its turn and drawer.
    draw: Option<(u32, PlayerId)>,
    /// The first play or discard of the card before the view's turn.
    removed_before: Option<Card>,
    /// Whether the card was found in a hand.
    in_hand: bool,
    /// The face of the card's first copy in a hand, when visible.
    hand_face: Option<Card>,
    /// The first stack or discard-pile entry for the card.
    stacked_or_discarded: Option<Card>,
    /// The first history entry revealing the card's face.
    revealed: Option<Card>,
}

impl CardRecord {
    fn of(records: &mut Vec<Self>, card: CardId) -> &mut Self {
        if records.len() <= card.index() {
            records.resize(card.index() + 1, Self::default());
        }
        &mut records[card.index()]
    }
}

impl<'a> HistoricalView<'a> {
    pub(super) fn new(source: &'a PlayerView, turn: u32) -> Self {
        let mut records = Vec::<CardRecord>::new();
        for entry in &source.history {
            match entry.event {
                ObservedEvent::Drew {
                    player,
                    card,
                    identity,
                } => {
                    let record = CardRecord::of(&mut records, card);
                    record.draw.get_or_insert((entry.turn, player));
                    if let Some(identity) = identity {
                        record.revealed.get_or_insert(identity);
                    }
                }
                ObservedEvent::Played { card, identity, .. }
                | ObservedEvent::Discarded { card, identity, .. } => {
                    let record = CardRecord::of(&mut records, card);
                    record.revealed.get_or_insert(identity);
                    if entry.turn < turn {
                        record.removed_before.get_or_insert(identity);
                    }
                }
                ObservedEvent::Clued { .. } => {}
            }
        }
        for (card, identity) in source
            .play_stacks
            .iter()
            .flatten()
            .chain(&source.discard_pile)
        {
            CardRecord::of(&mut records, *card)
                .stacked_or_discarded
                .get_or_insert(*identity);
        }
        for card in source.hands.iter().flatten() {
            let record = CardRecord::of(&mut records, card.id);
            if !record.in_hand {
                record.in_hand = true;
                record.hand_face = card.identity;
            }
        }

        let hand_size = super::hand::hand_size_for(source.hands.len());
        let initial_cards = hand_size * source.hands.len();
        let identities = records
            .iter()
            .enumerate()
            .map(|(index, record)| {
                let owner = match record.draw {
                    Some((draw_turn, _)) if draw_turn >= turn => return None,
                    Some((_, player)) => player,
                    None if index < initial_cards => PlayerId::from_index(index / hand_size),
                    None => return None,
                };
                if owner == source.observer {
                    return record.removed_before;
                }
                // `PlayerView::identity`: a hand's face, then the stacks and
                // discard pile, then the history.
                record
                    .hand_face
                    .or(record.stacked_or_discarded)
                    .or(record.revealed)
            })
            .collect();
        Self {
            source,
            turn,
            identities,
        }
    }

    pub(super) fn identity(&self, card: CardId) -> Option<Card> {
        self.identities.get(card.index()).copied().flatten()
    }

    /// Whether an unknown card can still be this identity at this history turn.
    /// Count only then-visible cards and already revealed plays/discards.
    pub(super) fn has_unseen_copy(&self, identity: Card, hands: &[Vec<CardId>]) -> bool {
        let visible = hands
            .iter()
            .flatten()
            .filter(|card| self.identity(**card) == Some(identity))
            .count();
        let revealed = self
            .source
            .history
            .iter()
            .filter(|entry| {
                entry.turn < self.turn
                    && matches!(entry.event,
                ObservedEvent::Played { identity: card, .. }
                    | ObservedEvent::Discarded { identity: card, .. } if card == identity)
            })
            .count();
        visible + revealed < usize::from(identity.rank.copies())
    }
}

/// Public convention-relevant state at one side of an observed event.
#[derive(Clone, Debug)]
pub(super) struct HGroupTurnSnapshot {
    pub(super) hands: Vec<Vec<CardId>>,
    pub(super) facts: Vec<ClueFacts>,
    pub(super) stack_heights: [u8; 5],
    pub(super) clue_tokens: u8,
    pub(super) deck_size: usize,
    pub(super) early_game: bool,
    /// Protection established before the event, excluding its own chop moves.
    pub(super) protected: CardSet,
    /// Convention play commitments established strictly before this event.
    /// Rule recognizers compare this snapshot with their mutable post-event
    /// effects instead of reconstructing a subtly different baseline.
    pub(super) already_playing: CardSet,
    /// Positional/Ignition and other blind-play obligations before removal.
    pub(super) forced_playable: CardSet,
    /// Cards whose convention play obligations predate the immediately
    /// preceding clue. A play from this set proves the older obligation; it
    /// cannot retroactively demonstrate a Bluff or Ejection from that clue.
    pub(super) older_play_obligations: CardSet,
}

/// Borrowed convention state after an observed event has been reduced.
///
/// Unlike the pre-event snapshot this does not clone the replay's hot hand and
/// clue-fact tables. Rule evaluation is complete before the next event mutates
/// either table.
pub(super) struct HGroupTurnView<'a> {
    pub(super) hands: &'a [Vec<CardId>],
    pub(super) facts: &'a [ClueFacts],
    pub(super) stack_heights: [u8; 5],
    pub(super) clue_tokens: u8,
    pub(super) deck_size: usize,
    pub(super) early_game: bool,
}

/// Knowledge and action context available to the actor immediately before an
/// event. Keeping this projection together prevents recognizers from mixing
/// observer-visible simulator truth with what the acting player knew.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct ActorBeliefBefore {
    /// The played card was already due as a connection/blind-play response.
    pub(super) played_obligation: bool,
    /// Whether the actor considered the discarded card their ordinary chop.
    pub(super) normal_chop_discard: bool,
    /// Exact identity the actor knew for the discarded card, if any.
    pub(super) discarded_identity: Option<Card>,
}

/// One event with explicit pre- and post-event convention state.
///
/// Convention rules must select the side they require rather than depending
/// on where an effect function happens to be called in the replay loop.
pub(super) struct HGroupTurnContext<'a> {
    pub(super) entry: &'a ObservedHistoryEntry,
    pub(super) historical: HistoricalView<'a>,
    pub(super) before: HGroupTurnSnapshot,
    pub(super) after: HGroupTurnView<'a>,
    pub(super) actor_before: ActorBeliefBefore,
}

#[cfg(test)]
mod tests {
    use hanabi_core::{ClueFacts, GameStatus, ObservedCard, PlayerId, Rank, Suit};

    use super::*;

    /// The history scan `HistoricalView::identity` performed before it was
    /// indexed, kept as the reference its table must reproduce.
    fn scanned_identity(source: &PlayerView, turn: u32, card: CardId) -> Option<Card> {
        let hand_size = crate::h_group::hand::hand_size_for(source.hands.len());
        let initial_cards = hand_size * source.hands.len();
        let draw = source.history.iter().find_map(|entry| match entry.event {
            ObservedEvent::Drew {
                player,
                card: candidate,
                ..
            } if candidate == card => Some((entry.turn, player)),
            _ => None,
        });
        let owner = match draw {
            Some((draw_turn, _)) if draw_turn >= turn => return None,
            Some((_, player)) => player,
            None if card.index() < initial_cards => PlayerId::from_index(card.index() / hand_size),
            None => return None,
        };
        if owner == source.observer {
            return source.history.iter().find_map(|entry| {
                (entry.turn < turn).then(|| match entry.event {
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
                    _ => None,
                })?
            });
        }
        source.identity(card)
    }

    #[test]
    fn indexed_identities_match_the_history_scan() {
        let path = format!(
            "{}/../hanabi-protocol/tests/fixtures/game-p4v0s415.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let replay =
            hanabi_protocol::HanabiLiveReplay::from_json(&std::fs::read_to_string(path).unwrap())
                .unwrap();
        for position in (1..=u32::try_from(replay.actions.len()).unwrap()).step_by(5) {
            let state = replay.state_at_turn(position).unwrap();
            for observer in 0..4 {
                let view = state.view_for(PlayerId::new(observer)).unwrap();
                for turn in (0..=view.turn + 1).step_by(3) {
                    let historical = HistoricalView::new(&view, turn);
                    for index in 0..64 {
                        let card = CardId::new(index);
                        assert_eq!(
                            historical.identity(card),
                            scanned_identity(&view, turn, card),
                            "position {position}, observer {observer}, turn {turn}, {card:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn future_reveals_and_draws_do_not_leak_into_an_earlier_turn() {
        let own = Card::new(Suit::Red, Rank::One);
        let future_draw = Card::new(Suit::Blue, Rank::Two);
        let view = PlayerView {
            observer: PlayerId::new(0),
            current_player: PlayerId::new(0),
            turn: 5,
            hands: vec![
                vec![ObservedCard {
                    id: CardId::new(1),
                    identity: None,
                    clues: ClueFacts::default(),
                }],
                vec![ObservedCard {
                    id: CardId::new(10),
                    identity: Some(future_draw),
                    clues: ClueFacts::default(),
                }],
            ],
            deck_size: 38,
            play_stacks: std::array::from_fn(|_| Vec::new()),
            discard_pile: vec![(CardId::new(0), own)],
            clue_tokens: 8,
            strikes: 0,
            final_turns_remaining: None,
            status: GameStatus::InProgress,
            history: vec![
                ObservedHistoryEntry {
                    turn: 3,
                    event: ObservedEvent::Played {
                        player: PlayerId::new(0),
                        card: CardId::new(0),
                        identity: own,
                        successful: true,
                    },
                },
                ObservedHistoryEntry {
                    turn: 3,
                    event: ObservedEvent::Drew {
                        player: PlayerId::new(1),
                        card: CardId::new(10),
                        identity: Some(future_draw),
                    },
                },
            ],
        };

        let before = HistoricalView::new(&view, 2);
        assert_eq!(before.identity(CardId::new(0)), None);
        assert_eq!(before.identity(CardId::new(10)), None);

        let after = HistoricalView::new(&view, 4);
        assert_eq!(after.identity(CardId::new(0)), Some(own));
        assert_eq!(after.identity(CardId::new(10)), Some(future_draw));
    }
}
