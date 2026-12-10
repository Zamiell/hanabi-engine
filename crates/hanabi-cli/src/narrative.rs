//! English renderings of projected lines: actions by slot and visible face,
//! and the cards behind a frontier's secured count. Unknown cards stay
//! unknown; nothing here runs inference.
use core::fmt::Write as _;

use hanabi_core::{Action, Card, CardId, Clue, ObservedEvent, PlayerId, PlayerView};
use hanabi_search::{IdentitySet, PlanStep, SecuredCard};

/// Hands as the forecasting observer sees them while a line is replayed.
#[derive(Clone)]
pub(crate) struct Table {
    /// Oldest first, as in `PlayerView`; slot 1 is the last entry.
    hands: Vec<Vec<(CardId, Option<Card>)>>,
    deck: usize,
    next_id: usize,
}

pub(crate) fn card_name(card: Card) -> String {
    format!("{} {}", card.suit, card.rank.number())
}

fn domain(identities: IdentitySet) -> String {
    identities
        .iter()
        .map(card_name)
        .collect::<Vec<_>>()
        .join(" / ")
}

impl Table {
    pub(crate) fn new(view: &PlayerView) -> Self {
        let held = view.hands.iter().flatten().map(|card| card.id.index());
        let discarded = view.discard_pile.iter().map(|(id, _)| id.index());
        let historical = view.history.iter().map(|entry| match &entry.event {
            ObservedEvent::Played { card, .. }
            | ObservedEvent::Discarded { card, .. }
            | ObservedEvent::Drew { card, .. } => card.index(),
            ObservedEvent::Clued { .. } => 0,
        });
        Self {
            hands: view
                .hands
                .iter()
                .map(|hand| hand.iter().map(|card| (card.id, card.identity)).collect())
                .collect(),
            deck: view.deck_size,
            next_id: held
                .chain(discarded)
                .chain(historical)
                .max()
                .map_or(0, |id| id + 1),
        }
    }

    fn locate(&self, card: CardId) -> Option<(usize, usize, Option<Card>)> {
        self.hands.iter().enumerate().find_map(|(player, hand)| {
            hand.iter()
                .position(|(id, _)| *id == card)
                .map(|index| (player, hand.len() - index, hand[index].1))
        })
    }

    /// "slot 3 (red 4)" or "slot 1 (unseen)".
    fn card_text(&self, card: CardId) -> String {
        match self.locate(card) {
            Some((_, slot, Some(face))) => format!("slot {slot} ({})", card_name(face)),
            Some((_, slot, None)) => format!("slot {slot} (unseen)"),
            None => "an untracked card".to_owned(),
        }
    }

    fn leave_hand(&mut self, player: PlayerId, card: CardId) {
        let hand = &mut self.hands[player.index()];
        hand.retain(|(id, _)| *id != card);
        if self.deck > 0 {
            self.deck -= 1;
            hand.push((CardId::new(self.next_id), None));
            self.next_id += 1;
        }
    }

    /// Describe one step at Hanab Live position `#N`, then apply it.
    pub(crate) fn step(&mut self, step: &PlanStep, players: &[String]) -> String {
        let actor = step.projected.actor;
        let name = &players[actor.index()];
        let consequences = step.consequences;
        let mut text = match step.projected.action {
            Action::Play(card) | Action::Discard(card) => {
                let verb = if matches!(step.projected.action, Action::Play(_)) {
                    if consequences.strikes > 0 {
                        "misplays"
                    } else {
                        "plays"
                    }
                } else {
                    "discards"
                };
                let mut text = format!("{name} {verb} {}", self.card_text(card));
                let face = self.locate(card).and_then(|(_, _, face)| face);
                if let Some(belief) = step.interpreted_identities {
                    if face.is_none_or(|face| belief != IdentitySet::singleton(face)) {
                        let _ = write!(text, ", which {name} thinks could be {}", domain(belief));
                    }
                }
                self.leave_hand(actor, card);
                text
            }
            Action::Clue { target, clue } => {
                let hand = &self.hands[target.index()];
                let mut touched = Vec::new();
                let mut unseen = Vec::new();
                for (index, (_, face)) in hand.iter().enumerate().rev() {
                    let slot = hand.len() - index;
                    match face {
                        Some(face) if clue.matches(*face) => {
                            touched.push(format!("slot {slot} ({})", card_name(*face)));
                        }
                        Some(_) => {}
                        None => unseen.push(slot.to_string()),
                    }
                }
                let clue = match clue {
                    Clue::Suit(suit) => suit.to_string(),
                    Clue::Rank(rank) => rank.to_string(),
                };
                let mut text = format!("{name} clues {clue} to {}", players[target.index()]);
                if !touched.is_empty() {
                    let _ = write!(text, ", touching {}", touched.join(", "));
                }
                if !unseen.is_empty() {
                    let _ = write!(
                        text,
                        "{} unseen slot{} {} may be touched",
                        if touched.is_empty() { ";" } else { "; also" },
                        if unseen.len() == 1 { "" } else { "s" },
                        unseen.join(", ")
                    );
                }
                text
            }
        };
        if let Some(risk) = consequences.bottom_deck_risk {
            let _ = write!(text, " [loses the last visible {}]", card_name(risk));
        }
        if let Some(violation) = consequences.save_principle_violation {
            let _ = write!(text, " [Save Principle violation: {violation:?}]");
        }
        format!("#{} {text}", step.turn + 1)
    }

    /// One phrase per secured card, marking unseen cards and duplicates.
    pub(crate) fn secured(&self, cards: &[SecuredCard], players: &[String]) -> Vec<String> {
        cards
            .iter()
            .enumerate()
            .map(|(index, secured)| {
                let owner = &players[secured.player.index()];
                let mut text = match self.locate(secured.card) {
                    Some((_, slot, Some(_))) => {
                        format!("{owner}'s {} in slot {slot}", card_name(secured.identity))
                    }
                    Some((_, slot, None)) => format!(
                        "{owner}'s unseen slot {slot}, counted as {}",
                        card_name(secured.identity)
                    ),
                    None => format!("{owner}'s {}", card_name(secured.identity)),
                };
                if secured.identified {
                    text += " (identity established)";
                }
                if cards[..index]
                    .iter()
                    .any(|earlier| earlier.identity == secured.identity)
                {
                    text += " (duplicate identity, counted once)";
                }
                text
            })
            .collect()
    }
}
