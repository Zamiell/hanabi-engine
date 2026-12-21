use crate::{
    Action, Card, CardId, Clue, FullState, GameEvent, GameStatus, IDENTITY_COUNT, MAX_CLUE_TOKENS,
    PlayerId, Rank, Suit,
};

/// Bits of the five suits or the five ranks in a [`ClueFacts`] mask.
const SUIT_MASK: u8 = 0b1_1111;

/// Objective positive and negative clue facts attached to one physical card.
///
/// These are a fold of the clues in history ([`clue_facts_from`]). A
/// [`FullState`] caches them per card and validates the cache against its
/// history; a [`PlayerView`] carries them on each [`ObservedCard`].
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct ClueFacts {
    positive_suits: u8,
    negative_suits: u8,
    positive_ranks: u8,
    negative_ranks: u8,
}

impl ClueFacts {
    /// Whether an identity is consistent with direct positive and negative clues.
    #[must_use]
    pub fn allows(&self, card: Card) -> bool {
        let suit = 1 << card.suit.index();
        let rank = 1 << card.rank.index();
        (self.positive_suits == 0 || self.positive_suits & suit != 0)
            && self.negative_suits & suit == 0
            && (self.positive_ranks == 0 || self.positive_ranks & rank != 0)
            && self.negative_ranks & rank == 0
    }

    /// Bit set of all [`IDENTITY_COUNT`] standard identities allowed by these
    /// direct clues. Identity bits use [`Card::index`] order.
    #[must_use]
    pub fn identity_mask(self) -> u32 {
        let allowed_suits = if self.positive_suits == 0 {
            SUIT_MASK
        } else {
            self.positive_suits
        } & !self.negative_suits;
        let allowed_ranks = if self.positive_ranks == 0 {
            SUIT_MASK
        } else {
            self.positive_ranks
        } & !self.negative_ranks;

        (0..5).fold(0, |mask, suit| {
            mask | ((u32::from(allowed_suits & (1 << suit) != 0) * u32::from(allowed_ranks))
                << (suit * 5))
        })
    }

    /// Whether the direct clues allow exactly `identity` and nothing else.
    #[must_use]
    pub fn pins(self, identity: Card) -> bool {
        self.identity_mask() == 1 << identity.index()
    }

    /// Records a direct positive clue fact.
    pub fn add_positive_clue(&mut self, clue: Clue) {
        self.record(clue, true);
    }

    /// Records a direct negative clue fact.
    pub fn add_negative_clue(&mut self, clue: Clue) {
        self.record(clue, false);
    }

    /// Whether this card was positively touched by `clue`.
    #[must_use]
    pub fn has_positive_clue(self, clue: Clue) -> bool {
        match clue {
            Clue::Suit(value) => self.positive_suits & (1 << value.index()) != 0,
            Clue::Rank(value) => self.positive_ranks & (1 << value.index()) != 0,
        }
    }

    /// Whether this card was negatively excluded by `clue`.
    #[must_use]
    pub fn has_negative_clue(self, clue: Clue) -> bool {
        match clue {
            Clue::Suit(value) => self.negative_suits & (1 << value.index()) != 0,
            Clue::Rank(value) => self.negative_ranks & (1 << value.index()) != 0,
        }
    }

    /// Whether no positive clue has touched this card.
    #[must_use]
    pub const fn is_untouched(self) -> bool {
        self.positive_suits == 0 && self.positive_ranks == 0
    }

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.positive_suits == 0
            && self.negative_suits == 0
            && self.positive_ranks == 0
            && self.negative_ranks == 0
    }

    fn record(&mut self, clue: Clue, positive: bool) {
        match (clue, positive) {
            (Clue::Suit(value), true) => self.positive_suits |= 1 << value.index(),
            (Clue::Suit(value), false) => self.negative_suits |= 1 << value.index(),
            (Clue::Rank(value), true) => self.positive_ranks |= 1 << value.index(),
            (Clue::Rank(value), false) => self.negative_ranks |= 1 << value.index(),
        }
    }
}

/// Records one clue in per-card facts indexed by [`CardId::index`]: a positive
/// fact on every `touched` card and a negative fact on every `untouched` one.
/// Cards beyond `facts` are ignored.
pub fn record_clue_facts(
    facts: &mut [ClueFacts],
    clue: Clue,
    touched: &[CardId],
    untouched: &[CardId],
) {
    for (cards, positive) in [(touched, true), (untouched, false)] {
        for card in cards {
            if let Some(fact) = facts.get_mut(card.index()) {
                fact.record(clue, positive);
            }
        }
    }
}

/// Every card's clue facts after `history`, indexed by [`CardId::index`] for
/// the first `card_count` card orders (others are ignored).
#[must_use]
pub fn clue_facts_from(history: &[ObservedHistoryEntry], card_count: usize) -> Vec<ClueFacts> {
    let mut facts = vec![ClueFacts::default(); card_count];
    for entry in history {
        if let ObservedEvent::Clued {
            clue,
            touched,
            untouched,
            ..
        } = &entry.event
        {
            record_clue_facts(&mut facts, *clue, touched, untouched);
        }
    }
    facts
}

/// One card's clue facts after `history`.
#[must_use]
pub fn card_clue_facts(history: &[ObservedHistoryEntry], card: CardId) -> ClueFacts {
    let mut facts = ClueFacts::default();
    for entry in history {
        if let ObservedEvent::Clued {
            clue,
            touched,
            untouched,
            ..
        } = &entry.event
        {
            if touched.contains(&card) {
                facts.add_positive_clue(*clue);
            }
            if untouched.contains(&card) {
                facts.add_negative_clue(*clue);
            }
        }
    }
    facts
}

/// A card as legally observed by one player.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ObservedCard {
    pub id: CardId,
    /// `None` only for a card in the observer's own hand.
    pub identity: Option<Card>,
    pub clues: ClueFacts,
}

/// A history event projected for one player.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum ObservedEvent {
    Clued {
        giver: PlayerId,
        target: PlayerId,
        clue: Clue,
        touched: Vec<CardId>,
        untouched: Vec<CardId>,
    },
    Played {
        player: PlayerId,
        card: CardId,
        identity: Card,
        successful: bool,
    },
    Discarded {
        player: PlayerId,
        card: CardId,
        identity: Card,
    },
    Drew {
        player: PlayerId,
        card: CardId,
        /// Hidden when the observer drew the card; visible to every other player.
        identity: Option<Card>,
    },
}

impl ObservedEvent {
    /// The player who acted: the giver of a clue, or the player who played,
    /// discarded, or drew.
    #[must_use]
    pub const fn actor(&self) -> PlayerId {
        match self {
            Self::Clued { giver, .. } => *giver,
            Self::Played { player, .. }
            | Self::Discarded { player, .. }
            | Self::Drew { player, .. } => *player,
        }
    }

    /// The player who took a turn's action, or `None` for a draw, which only
    /// follows an action.
    #[must_use]
    pub const fn acting_player(&self) -> Option<PlayerId> {
        match self {
            Self::Drew { .. } => None,
            _ => Some(self.actor()),
        }
    }

    /// The identity of a card this event removed from the game without
    /// playing it: a discard or a misplay.
    #[must_use]
    pub const fn lost_identity(&self) -> Option<Card> {
        match self {
            Self::Discarded { identity, .. }
            | Self::Played {
                identity,
                successful: false,
                ..
            } => Some(*identity),
            _ => None,
        }
    }
}

/// A turn-numbered observed event.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ObservedHistoryEntry {
    pub turn: u32,
    pub event: ObservedEvent,
}

/// The latest entry of `history` that is a player's action rather than a draw.
#[must_use]
pub fn last_action(history: &[ObservedHistoryEntry]) -> Option<&ObservedHistoryEntry> {
    history
        .iter()
        .rev()
        .find(|entry| entry.event.acting_player().is_some())
}

/// Everything one player is legally permitted to observe.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct PlayerView {
    pub observer: PlayerId,
    pub current_player: PlayerId,
    pub turn: u32,
    pub hands: Vec<Vec<ObservedCard>>,
    pub deck_size: usize,
    pub play_stacks: [Vec<(CardId, Card)>; 5],
    pub discard_pile: Vec<(CardId, Card)>,
    pub clue_tokens: u8,
    pub strikes: u8,
    pub final_turns_remaining: Option<u8>,
    pub status: GameStatus,
    pub history: Vec<ObservedHistoryEntry>,
}

impl PlayerView {
    /// Legal actions in stable order. Returns no actions when this view does
    /// not belong to the current player or the game has ended.
    #[must_use]
    pub fn legal_actions(&self) -> Vec<Action> {
        let mut actions = Vec::new();
        if self.observer == self.current_player && self.status == GameStatus::InProgress {
            push_legal_actions(
                &mut actions,
                self.observer,
                self.clue_tokens,
                &self.hands,
                |card| card.id,
                |card| card.identity,
            );
        }
        actions
    }

    /// The number of players (hands) in this view.
    ///
    /// # Panics
    ///
    /// Panics if the view holds more than `u8::MAX` hands; standard Hanabi has
    /// at most six players.
    #[must_use]
    pub fn player_count(&self) -> u8 {
        u8::try_from(self.hands.len()).expect("standard player count")
    }

    /// The height of each suit's play stack, indexed by [`Suit::index`].
    ///
    /// # Panics
    ///
    /// Panics if a stack holds more than `u8::MAX` cards, which no standard
    /// view does.
    #[must_use]
    pub fn stack_heights(&self) -> [u8; 5] {
        stack_heights(&self.play_stacks)
    }

    /// Copies of each identity in the discard pile (misplays included),
    /// indexed by [`Card::index`].
    #[must_use]
    pub fn discarded_counts(&self) -> [u8; IDENTITY_COUNT] {
        let mut counts = [0; IDENTITY_COUNT];
        for (_, card) in &self.discard_pile {
            counts[card.index()] += 1;
        }
        counts
    }

    /// The highest rank each suit can still reach; see [`max_reachable_ranks`].
    #[must_use]
    pub fn max_reachable_ranks(&self) -> [u8; 5] {
        max_reachable_ranks(self.stack_heights(), &self.discarded_counts())
    }

    /// Copies of `identity` in the discard pile, misplays included.
    #[must_use]
    pub fn discarded_copies(&self, identity: Card) -> u8 {
        count(self.discard_pile.iter().map(|(_, card)| *card), identity)
    }

    /// Copies of `identity` this observer can locate: in another player's
    /// hand, on its play stack, or in the discard pile. Copies in the
    /// observer's own hand are unknown and not counted. (Some callers
    /// deliberately leave out the play stacks; they should keep their own
    /// count.)
    #[must_use]
    pub fn visible_copies(&self, identity: Card) -> u8 {
        let held = self.hands.iter().flatten().filter_map(|card| card.identity);
        let stacked = self.play_stacks[identity.suit.index()]
            .iter()
            .map(|(_, card)| *card);
        count(held, identity) + count(stacked, identity) + self.discarded_copies(identity)
    }

    /// Copies of `identity` not in [`Self::visible_copies`]: in the deck or the
    /// observer's own hand.
    #[must_use]
    pub fn unseen_copies(&self, identity: Card) -> u8 {
        identity
            .rank
            .copies()
            .saturating_sub(self.visible_copies(identity))
    }

    /// Whether at most one copy of `identity` is left outside the discard
    /// pile, so losing one more would lose the identity. This is the physical
    /// count only: it includes 5s and does not check whether the identity is
    /// already played. The non-5 Critical Save convention is narrower.
    #[must_use]
    pub fn is_last_copy(&self, identity: Card) -> bool {
        self.discarded_copies(identity) + 1 >= identity.rank.copies()
    }

    /// Copies of `identity` discarded or misplayed before history turn `turn`.
    /// Unlike [`Self::discarded_copies`], this can count as of an earlier turn.
    /// Successful plays are not counted.
    #[must_use]
    pub fn copies_removed_before(&self, turn: u32, identity: Card) -> u8 {
        count(
            self.history
                .iter()
                .take_while(|entry| entry.turn < turn)
                .filter_map(|entry| entry.event.lost_identity()),
            identity,
        )
    }

    /// The identity of `card` as this observer can see it now: in another
    /// player's hand, on a stack, in the discard pile, or revealed by history.
    /// `None` for a card only in the observer's own hand or never seen.
    #[must_use]
    pub fn identity(&self, card: CardId) -> Option<Card> {
        self.hands
            .iter()
            .flatten()
            .find(|candidate| candidate.id == card)
            .and_then(|candidate| candidate.identity)
            .or_else(|| {
                self.play_stacks
                    .iter()
                    .flatten()
                    .chain(&self.discard_pile)
                    .find_map(|(candidate, identity)| (*candidate == card).then_some(*identity))
            })
            .or_else(|| {
                self.history.iter().find_map(|entry| match entry.event {
                    ObservedEvent::Played {
                        card: candidate,
                        identity,
                        ..
                    }
                    | ObservedEvent::Discarded {
                        card: candidate,
                        identity,
                        ..
                    }
                    | ObservedEvent::Drew {
                        card: candidate,
                        identity: Some(identity),
                        ..
                    } if candidate == card => Some(identity),
                    _ => None,
                })
            })
    }
}

fn count(cards: impl Iterator<Item = Card>, identity: Card) -> u8 {
    cards.fold(0, |total, card| total + u8::from(card == identity))
}

pub(crate) fn stack_heights<T>(stacks: &[Vec<T>; 5]) -> [u8; 5] {
    stacks
        .each_ref()
        .map(|stack| u8::try_from(stack.len()).expect("a standard stack has at most five cards"))
}

/// The highest rank each suit can still reach, indexed by [`Suit::index`]:
/// one below the lowest unplayed rank whose copies are all discarded, or 5.
/// `discarded` counts copies by [`Card::index`]. A played rank always has a
/// copy on its stack, so starting the search at the stack height or at rank
/// 1 gives the same answer for any legal position.
#[must_use]
pub fn max_reachable_ranks(stack_heights: [u8; 5], discarded: &[u8; IDENTITY_COUNT]) -> [u8; 5] {
    std::array::from_fn(|suit| {
        let suit = Suit::ALL[suit];
        Rank::ALL
            .into_iter()
            .find(|rank| {
                rank.number() > stack_heights[suit.index()]
                    && discarded[Card::new(suit, *rank).index()] >= rank.copies()
            })
            .map_or(5, |rank| rank.number() - 1)
    })
}

/// Appends the legal actions of `actor` in stable order: plays, discards
/// (below the clue-token cap), then for each other player every suit and rank
/// clue that touches a card, suits first.
pub(crate) fn push_legal_actions<T>(
    actions: &mut Vec<Action>,
    actor: PlayerId,
    clue_tokens: u8,
    hands: &[Vec<T>],
    id: impl Fn(&T) -> CardId,
    identity: impl Fn(&T) -> Option<Card>,
) {
    let own_hand = &hands[actor.index()];
    actions.reserve(own_hand.len() * 2 + 40);
    actions.extend(own_hand.iter().map(|card| Action::Play(id(card))));
    if clue_tokens < MAX_CLUE_TOKENS {
        actions.extend(own_hand.iter().map(|card| Action::Discard(id(card))));
    }
    if clue_tokens == 0 {
        return;
    }
    for (target_index, target_hand) in hands.iter().enumerate() {
        if target_index == actor.index() {
            continue;
        }
        let target = PlayerId::from_index(target_index);
        let clues = Suit::ALL
            .into_iter()
            .map(Clue::Suit)
            .chain(Rank::ALL.into_iter().map(Clue::Rank));
        for clue in clues {
            if target_hand
                .iter()
                .any(|card| identity(card).is_some_and(|card| clue.matches(card)))
            {
                actions.push(Action::Clue { target, clue });
            }
        }
    }
}

impl FullState {
    /// Projects authoritative state into the legal observation for `observer`.
    ///
    /// # Panics
    ///
    /// Panics only if the full state violates its internal card-location
    /// invariant.
    #[must_use]
    pub fn view_for(&self, observer: PlayerId) -> Option<PlayerView> {
        if observer.index() >= usize::from(self.num_players()) {
            return None;
        }
        let hands = self
            .hands()
            .iter()
            .enumerate()
            .map(|(player_index, hand)| {
                hand.iter()
                    .map(|id| ObservedCard {
                        id: *id,
                        identity: (player_index != observer.index())
                            .then(|| self.card(*id).expect("located cards have identities")),
                        clues: *self.clue_facts(*id),
                    })
                    .collect()
            })
            .collect();

        let play_stacks = std::array::from_fn(|suit| {
            self.play_stacks()[suit]
                .iter()
                .map(|id| (*id, self.card(*id).expect("located cards have identities")))
                .collect()
        });
        let discard_pile = self
            .discard_pile()
            .iter()
            .map(|id| (*id, self.card(*id).expect("located cards have identities")))
            .collect();
        let history = self
            .history()
            .iter()
            .map(|entry| ObservedHistoryEntry {
                turn: entry.turn,
                event: observed_event(self, observer, &entry.event),
            })
            .collect();

        Some(PlayerView {
            observer,
            current_player: self.current_player(),
            turn: self.turn(),
            hands,
            deck_size: self.deck_size(),
            play_stacks,
            discard_pile,
            clue_tokens: self.clue_tokens(),
            strikes: self.strikes(),
            final_turns_remaining: self.final_turns_remaining(),
            status: self.status(),
            history,
        })
    }
}

fn observed_event(state: &FullState, observer: PlayerId, event: &GameEvent) -> ObservedEvent {
    match event {
        GameEvent::Clued {
            giver,
            target,
            clue,
            touched,
            untouched,
        } => ObservedEvent::Clued {
            giver: *giver,
            target: *target,
            clue: *clue,
            touched: touched.clone(),
            untouched: untouched.clone(),
        },
        GameEvent::Played {
            player,
            card,
            successful,
        } => ObservedEvent::Played {
            player: *player,
            card: *card,
            identity: state.card(*card).expect("history cards have identities"),
            successful: *successful,
        },
        GameEvent::Discarded { player, card } => ObservedEvent::Discarded {
            player: *player,
            card: *card,
            identity: state.card(*card).expect("history cards have identities"),
        },
        GameEvent::Drew { player, card } => ObservedEvent::Drew {
            player: *player,
            card: *card,
            identity: (*player != observer)
                .then(|| state.card(*card).expect("history cards have identities")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::standard_deck;

    fn card(suit: Suit, rank: Rank) -> Card {
        Card::new(suit, rank)
    }

    /// An unshuffled four-player deal: Alice holds red 1, red 1, red 1, red 2
    /// (orders 0-3), Cathy red 4, red 5, yellow 1, yellow 1 (orders 8-11) and
    /// Donald yellow 1, yellow 2, yellow 2, yellow 3 (orders 12-15).
    fn played_state() -> FullState {
        let mut state = FullState::new_standard(4, standard_deck()).unwrap();
        for action in [
            Action::Play(CardId::new(0)),
            Action::Clue {
                target: PlayerId::new(0),
                clue: Clue::Rank(Rank::One),
            },
            Action::Discard(CardId::new(9)),
            Action::Play(CardId::new(12)),
            Action::Play(CardId::new(1)),
        ] {
            state.apply(action).unwrap();
        }
        state
    }

    #[test]
    fn counts_copies_by_location() {
        let state = played_state();
        let view = state.view_for(PlayerId::new(0)).unwrap();
        let red = |rank| card(Suit::Red, rank);
        assert_eq!(view.stack_heights(), [1, 1, 0, 0, 0]);
        assert_eq!(state.stack_heights(), view.stack_heights());
        assert_eq!(view.discarded_counts()[red(Rank::Five).index()], 1);
        assert_eq!(state.discarded_counts(), view.discarded_counts());
        assert_eq!(view.max_reachable_ranks(), [4, 5, 5, 5, 5]);
        assert_eq!(state.max_reachable_ranks(), view.max_reachable_ranks());

        // The misplayed red 1 is discarded; Alice cannot see her own red 1.
        assert_eq!(view.discarded_copies(red(Rank::One)), 1);
        assert_eq!(view.visible_copies(red(Rank::One)), 2);
        assert_eq!(view.unseen_copies(red(Rank::One)), 1);
        assert!(!view.is_last_copy(red(Rank::One)));
        assert!(view.is_last_copy(red(Rank::Five)));
        assert!(view.is_last_copy(card(Suit::Blue, Rank::Five)));
        assert_eq!(view.copies_removed_before(4, red(Rank::One)), 0);
        assert_eq!(view.copies_removed_before(5, red(Rank::One)), 1);
        assert_eq!(
            view.copies_removed_before(5, card(Suit::Yellow, Rank::One)),
            0
        );
    }

    #[test]
    fn finds_identities_and_actions_in_history() {
        let view = played_state().view_for(PlayerId::new(0)).unwrap();
        assert_eq!(
            view.identity(CardId::new(9)),
            Some(card(Suit::Red, Rank::Five))
        );
        assert_eq!(
            view.identity(CardId::new(0)),
            Some(card(Suit::Red, Rank::One))
        );
        assert_eq!(view.identity(CardId::new(2)), None);

        let last = last_action(&view.history).unwrap();
        assert_eq!(last.turn, 4);
        assert_eq!(last.event.acting_player(), Some(PlayerId::new(0)));
        assert_eq!(last.event.lost_identity(), Some(card(Suit::Red, Rank::One)));
        let draw = view.history.last().unwrap();
        assert_eq!(draw.event.acting_player(), None);
        assert_eq!(draw.event.actor(), PlayerId::new(0));
        assert_eq!(view.history[0].event.lost_identity(), None);
    }

    #[test]
    fn folds_clue_facts_from_history() {
        let view = played_state().view_for(PlayerId::new(0)).unwrap();
        let facts = clue_facts_from(&view.history, crate::STANDARD_DECK_SIZE);
        for observed in view.hands.iter().flatten() {
            assert_eq!(facts[observed.id.index()], observed.clues);
            assert_eq!(card_clue_facts(&view.history, observed.id), observed.clues);
        }
        assert!(!facts[2].is_untouched());
        assert!(!facts[2].pins(card(Suit::Red, Rank::One)));

        let mut pinned = ClueFacts::default();
        pinned.add_positive_clue(Clue::Suit(Suit::Red));
        pinned.add_positive_clue(Clue::Rank(Rank::One));
        assert!(pinned.pins(card(Suit::Red, Rank::One)));
        assert!(!pinned.pins(card(Suit::Red, Rank::Two)));
        let mut recorded = vec![ClueFacts::default(); 2];
        record_clue_facts(
            &mut recorded,
            Clue::Rank(Rank::One),
            &[CardId::new(0), CardId::new(7)],
            &[CardId::new(1)],
        );
        assert!(recorded[0].has_positive_clue(Clue::Rank(Rank::One)));
        assert!(recorded[1].has_negative_clue(Clue::Rank(Rank::One)));
    }

    #[test]
    fn reachable_ranks_stop_below_the_first_lost_rank() {
        let mut discarded = [0; IDENTITY_COUNT];
        discarded[card(Suit::Green, Rank::Two).index()] = 2;
        discarded[card(Suit::Blue, Rank::One).index()] = 2;
        assert_eq!(
            max_reachable_ranks([0, 0, 0, 0, 0], &discarded),
            [5, 5, 1, 5, 5]
        );
        assert_eq!(
            max_reachable_ranks([0, 0, 2, 0, 0], &discarded),
            [5, 5, 5, 5, 5]
        );
    }
}
