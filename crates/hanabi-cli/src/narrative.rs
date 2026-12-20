//! English renderings of projected lines: actions by slot and visible face,
//! and the cards behind a frontier's secured count. Unknown cards stay
//! unknown; nothing here runs inference.
use core::fmt::Write as _;

use hanabi_core::{Action, Card, CardId, Clue, ObservedEvent, PlayerId, PlayerView};
use hanabi_search::{ClueMeaningRecord, HGroupMoveKind, IdentitySet, PlanStep, SecuredCard};

/// Hands as the forecasting observer sees them while a line is replayed.
#[derive(Clone)]
pub(crate) struct Table {
    /// Oldest first, as in `PlayerView`; slot 1 is the last entry.
    hands: Vec<Vec<(CardId, Option<Card>)>>,
    deck: usize,
    next_id: usize,
    /// Cards known never to have been touched by a clue. Playing one is a
    /// blind-play. A clue's effect on the forecaster's unseen cards is
    /// unknown, so those leave this set rather than being guessed.
    untouched: Vec<CardId>,
}

pub(crate) fn card_name(card: Card) -> String {
    format!("{} {}", card.suit, card.rank.number())
}

fn domain(identities: IdentitySet) -> String {
    identities
        .iter()
        .map(card_name)
        .collect::<Vec<_>>()
        .join(" or ")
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
            untouched: view
                .hands
                .iter()
                .flatten()
                .filter(|card| card.clues.is_untouched())
                .map(|card| card.id)
                .collect(),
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

    fn leave_hand(&mut self, player: PlayerId, card: CardId) {
        let hand = &mut self.hands[player.index()];
        hand.retain(|(id, _)| *id != card);
        if self.deck > 0 {
            self.deck -= 1;
            hand.push((CardId::new(self.next_id), None));
            self.untouched.push(CardId::new(self.next_id));
            self.next_id += 1;
        }
    }

    /// Describe one step as a sentence labelled with its Hanab Live move
    /// number, ready to paste into a report, then apply it.
    pub(crate) fn step(
        &mut self,
        step: &PlanStep,
        players: &[String],
        meaning: Option<&ClueMeaningRecord>,
    ) -> String {
        let actor = step.projected.actor;
        let name = &players[actor.index()];
        let consequences = step.consequences;
        let mut text = match step.projected.action {
            Action::Play(card) | Action::Discard(card) => {
                let verb = if matches!(step.projected.action, Action::Play(_)) {
                    match (consequences.strikes > 0, self.untouched.contains(&card)) {
                        (true, true) => "blind-misplays",
                        (true, false) => "misplays",
                        (false, true) => "blind-plays",
                        (false, false) => "plays",
                    }
                } else {
                    "discards"
                };
                let located = self.locate(card);
                let slot = located.map_or(0, |(_, slot, _)| slot);
                let face = located.and_then(|(_, _, face)| face);
                let belief = step.interpreted_identities;
                let knows = face.is_some_and(|face| {
                    belief.is_none_or(|belief| belief == IdentitySet::singleton(face))
                });
                // "Bob plays yellow 3 from slot 4", "Bob discards slot 4,
                // known to be yellow 1 or yellow 2 (actually yellow 1)", or
                // "Donald discards slot 4, an unknown card (actually purple 2)".
                let actually = face.map_or_else(String::new, |face| {
                    format!(" (actually {})", card_name(face))
                });
                let text = match (face, belief) {
                    (Some(face), _) if knows => {
                        format!("{name} {verb} {} from slot {slot}", card_name(face))
                    }
                    (_, Some(belief)) if (1..=3).contains(&belief.len()) => format!(
                        "{name} {verb} slot {slot}, known to be {}{actually}",
                        domain(belief)
                    ),
                    _ => format!("{name} {verb} slot {slot}, an unknown card{actually}"),
                };
                self.leave_hand(actor, card);
                text
            }
            Action::Clue { target, clue } => {
                let hand = &self.hands[target.index()];
                self.untouched.retain(|id| {
                    !hand.iter().any(|(card, face)| {
                        card == id && face.is_none_or(|face| clue.matches(face))
                    })
                });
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
                    let _ = write!(text, ", touching {},", touched.join(" and "));
                }
                if let Some(meaning) = meaning {
                    text += &self.clue_meaning(meaning, players);
                } else if !touched.is_empty() {
                    text.pop();
                }
                if !unseen.is_empty() {
                    let _ = write!(
                        text,
                        "; unseen slot{} {} may {}be touched",
                        if unseen.len() == 1 { "" } else { "s" },
                        unseen.join(" and "),
                        if touched.is_empty() { "" } else { "also " },
                    );
                }
                text
            }
        };
        text.push('.');
        if let Some(risk) = consequences.bottom_deck_risk {
            let _ = write!(text, " This loses the last visible {}.", card_name(risk));
        }
        if consequences.assumed {
            let _ = write!(
                text,
                " This is the likely move: a clue that needs a card this forecast cannot see may \
                 replace it."
            );
        }
        if let Some(risk) = consequences.possible_bottom_deck_risk {
            let _ = write!(text, " It may lose the last visible {}.", card_name(risk));
        }
        if let Some(violation) = consequences.save_principle_violation {
            let _ = write!(text, " This breaks the Save Principle ({violation:?}).");
        }
        // A move is labelled by the Hanab Live position that first shows its
        // result: the player deciding at position `#N` makes move `#N+1`.
        format!("#{}: {text}", step.turn + 2)
    }

    /// "Donald discarding slot 3, an unknown card (actually yellow 4)".
    pub(crate) fn pending_discard(&self, card: CardId, players: &[String]) -> Option<String> {
        let (player, slot, face) = self.locate(card)?;
        Some(format!(
            "{} discarding slot {slot}, an unknown card{}",
            players[player],
            face.map_or_else(String::new, |face| format!(
                " (actually {})",
                card_name(face)
            ))
        ))
    }

    /// "Alice's purple 2" or "Alice's unseen slot 1".
    fn owned_card(&self, card: CardId, players: &[String]) -> Option<String> {
        let (player, slot, face) = self.locate(card)?;
        Some(match face {
            Some(face) => format!("{}'s {}", players[player], card_name(face)),
            None => format!("{}'s unseen slot {slot}", players[player]),
        })
    }

    /// The giver's reading of a clue about to be applied, such as " as a
    /// Reverse Finesse on Alice's purple 2". Connections name the cards that
    /// must blind-play or be prompted; a plain clue names its focus.
    /// Readings the giver still holds open (such as a Bluff the next player
    /// must first rule out) are listed separately rather than merged.
    pub(crate) fn clue_meaning(&self, record: &ClueMeaningRecord, players: &[String]) -> String {
        // Cards the clue visibly touches, and any focus its reading names.
        let mut focus = record
            .signals
            .iter()
            .filter(|signal| !is_connection(signal.kind) && !is_annotation(signal.kind))
            .flat_map(|signal| signal.cards.iter().copied())
            .collect::<Vec<_>>();
        if let Some((_, Action::Clue { target, clue })) = record.actions.last() {
            focus.extend(
                self.hands[target.index()]
                    .iter()
                    .filter(|(_, face)| face.is_some_and(|face| clue.matches(face)))
                    .map(|(id, _)| *id),
            );
        }
        let groups = self.connections(record, &focus, players);
        // A Bluff reading beside a true connection is an ambiguity the Bluff
        // target resolves by not blind-playing (Lie Principle).
        let (open, mut chosen): (Vec<_>, Vec<_>) = groups.into_iter().partition(|(kind, _)| {
            *kind == HGroupMoveKind::Bluff && record.kind != Some(HGroupMoveKind::Bluff)
        });
        let open = if chosen.is_empty() {
            chosen = open;
            Vec::new()
        } else {
            open
        };
        let phrase = |(kind, cards): &(HGroupMoveKind, Vec<String>)| {
            format!(
                "{} on {}",
                with_article(&move_name(*kind)),
                cards.join(" and ")
            )
        };
        // A Tempo Clue is the specific reading of what was admitted as a
        // generic Play Clue; its Chop Move is named after it.
        // https://hanabi.github.io/level-6/#the-tempo-clue-chop-move-tccm
        let tempo = record
            .signals
            .iter()
            .any(|signal| signal.kind == HGroupMoveKind::TempoClue);
        // Likewise an 8 Clue Save is the specific reading of what was
        // admitted as a generic Save Clue; unlike one, it may be off chop.
        // https://hanabi.github.io/level-9/#the-8-clue-save-8cs
        let eight_clue_save = record
            .signals
            .iter()
            .any(|signal| signal.kind == HGroupMoveKind::EightClueSave);
        let mut text = if chosen.is_empty() {
            let kind = plain_kind(record, tempo, eight_clue_save);
            let Some(kind) = kind else {
                return " (no convention meaning recorded)".to_owned();
            };
            let targets = record
                .signals
                .iter()
                .filter(|signal| signal.kind == kind)
                .flat_map(|signal| {
                    // A Chop Move Ignition's identity names its blind-played
                    // card, not the Chop Moved card listed after it.
                    signal.cards.iter().enumerate().filter_map(|(index, card)| {
                        let identity = if index > 0 && kind == HGroupMoveKind::ChopMoveIgnition {
                            None
                        } else {
                            signal.identity
                        };
                        self.promised_card(*card, identity, players)
                    })
                })
                .collect::<Vec<_>>();
            if targets.is_empty() {
                format!(" as {}", with_article(&move_name(kind)))
            } else {
                format!(" as {}", phrase(&(kind, targets)))
            }
        } else {
            format!(
                " as {}",
                chosen.iter().map(phrase).collect::<Vec<_>>().join(" and ")
            )
        };
        text += &self.chop_moves(record, players);
        if let Some(kind) = record.kind {
            let implied_tempo = tempo && kind == HGroupMoveKind::PlayClue;
            let implied_eight = eight_clue_save && kind == HGroupMoveKind::SaveClue;
            let shown = implied_tempo
                || implied_eight
                || chosen
                    .iter()
                    .any(|(shown, _)| format!("{shown:?}").ends_with(&format!("{kind:?}")))
                || (chosen.is_empty() && text.contains(&move_name(kind)));
            let implied = kind == HGroupMoveKind::PlayClue && !chosen.is_empty();
            if !shown && !implied {
                let _ = write!(text, " (admitted as {})", with_article(&move_name(kind)));
            }
        }
        if !open.is_empty() {
            let _ = write!(
                text,
                " (until ruled out, it could also read as {})",
                open.iter().map(phrase).collect::<Vec<_>>().join(" or ")
            );
        }
        text
    }

    /// A Tempo Clue's Chop Move, named after the clue's reading.
    fn chop_moves(&self, record: &ClueMeaningRecord, players: &[String]) -> String {
        let mut text = String::new();
        for signal in record.signals.iter().filter(|signal| {
            matches!(
                signal.kind,
                HGroupMoveKind::TempoClueChopMove | HGroupMoveKind::SpilloverChopMove
            )
        }) {
            let cards = signal
                .cards
                .iter()
                .filter_map(|card| self.owned_card(*card, players))
                .collect::<Vec<_>>();
            let name = with_article(&move_name(signal.kind));
            if cards.is_empty() {
                let _ = write!(text, " and {name}");
            } else {
                let _ = write!(text, " and {name} on {}", cards.join(" and "));
            }
        }
        text
    }

    /// Connection moves and the non-focus cards each concerns, in order.
    fn connections(
        &self,
        record: &ClueMeaningRecord,
        focus: &[CardId],
        players: &[String],
    ) -> Vec<(HGroupMoveKind, Vec<String>)> {
        let reverse = record.signals.iter().any(|signal| {
            signal.kind == HGroupMoveKind::ReverseFinesse
                && signal.cards.iter().all(|card| focus.contains(card))
        });
        let mut groups: Vec<(HGroupMoveKind, Vec<String>)> = Vec::new();
        for signal in &record.signals {
            if !is_connection(signal.kind) {
                continue;
            }
            // In a forecast, a reading that needs a card the forecaster cannot
            // see is only a hypothesis about that card, not the giver's meaning.
            if signal.cards.iter().any(|card| {
                !focus.contains(card)
                    && self
                        .locate(*card)
                        .is_some_and(|(_, _, face)| face.is_none())
            }) {
                continue;
            }
            let cards = signal
                .cards
                .iter()
                .filter(|card| !focus.contains(card))
                .filter_map(|card| self.promised_card(*card, signal.identity, players))
                .collect::<Vec<_>>();
            if cards.is_empty() {
                continue;
            }
            let kind = if reverse && signal.kind == HGroupMoveKind::Finesse {
                HGroupMoveKind::ReverseFinesse
            } else {
                signal.kind
            };
            match groups.iter_mut().find(|(existing, _)| *existing == kind) {
                // Two later cards can wait on the same connector (purple 4
                // and purple 5 on purple 3). Name it once.
                Some((_, existing)) => {
                    for card in cards {
                        if !existing.contains(&card) {
                            existing.push(card);
                        }
                    }
                }
                None => groups.push((kind, cards)),
            }
        }
        // The admitted Bluff names its target directly: the next player's
        // finesse-position card, which they blind-play.
        if record.kind == Some(HGroupMoveKind::Bluff)
            && let Some(card) = record
                .response
                .and_then(|(_, card)| self.owned_card(card, players))
        {
            groups.retain(|(kind, _)| *kind != HGroupMoveKind::Bluff);
            groups.insert(0, (HGroupMoveKind::Bluff, vec![card]));
        }
        // One reading can carry several labels for the same cards (Bluff,
        // Self Bluff, 3 Bluff). Name it once, by its first specific label.
        let mut index = 0;
        while index < groups.len() {
            let (kind, cards) = &groups[index];
            let generic = format!("{kind:?}");
            let redundant = groups
                .iter()
                .enumerate()
                .any(|(other, (other_kind, other_cards))| {
                    let name = format!("{other_kind:?}");
                    other != index
                        && other_cards == cards
                        && ((name != generic && name.ends_with(&generic))
                            || (other < index
                                && name.ends_with("Bluff") == generic.ends_with("Bluff")))
                });
            if redundant {
                groups.remove(index);
            } else {
                index += 1;
            }
        }
        groups
    }

    /// "Alice's purple 2", or "Cathy's unseen slot 1 (as purple 2)" when the
    /// observer cannot see the promised card.
    fn promised_card(
        &self,
        card: CardId,
        identity: Option<Card>,
        players: &[String],
    ) -> Option<String> {
        let mut text = self.owned_card(card, players)?;
        let face = self.locate(card).and_then(|(_, _, face)| face);
        if let Some(identity) = identity {
            if face.is_none() {
                let _ = write!(text, " (as {})", card_name(identity));
            } else if face != Some(identity) {
                let _ = write!(text, " (read as {})", card_name(identity));
            }
        }
        Some(text)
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

/// `ReverseFinesse` -> "Reverse Finesse".
fn move_name(kind: HGroupMoveKind) -> String {
    let debug = format!("{kind:?}");
    let mut name = String::new();
    for (index, character) in debug.chars().enumerate() {
        if index > 0 && character.is_ascii_uppercase() {
            name.push(' ');
        }
        name.push(character);
    }
    name
}

fn with_article(phrase: &str) -> String {
    let vowel = phrase
        .chars()
        .next()
        .is_some_and(|first| "AEIOU".contains(first));
    format!("{} {phrase}", if vowel { "an" } else { "a" })
}

/// Moves that connect other cards to a clue's focus.
fn is_connection(kind: HGroupMoveKind) -> bool {
    let name = format!("{kind:?}");
    kind == HGroupMoveKind::Prompt || name.ends_with("Finesse") || name.ends_with("Bluff")
}

/// Signals that annotate a reading rather than give it.
fn is_annotation(kind: HGroupMoveKind) -> bool {
    matches!(
        kind,
        HGroupMoveKind::Context
            | HGroupMoveKind::Extra
            | HGroupMoveKind::SuboptimalConnection
            | HGroupMoveKind::FocusInversion
            | HGroupMoveKind::Priority
    )
}

/// The name of a clue with no connections: the specific reading recognition
/// recorded for what was admitted under a generic kind.
fn plain_kind(
    record: &ClueMeaningRecord,
    tempo: bool,
    eight_clue_save: bool,
) -> Option<HGroupMoveKind> {
    if tempo && matches!(record.kind, None | Some(HGroupMoveKind::PlayClue)) {
        Some(HGroupMoveKind::TempoClue)
    } else if eight_clue_save && matches!(record.kind, None | Some(HGroupMoveKind::SaveClue)) {
        Some(HGroupMoveKind::EightClueSave)
    } else {
        record.kind
    }
    .or_else(|| {
        record
            .signals
            .iter()
            .find(|signal| !is_annotation(signal.kind))
            .map(|signal| signal.kind)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hanabi_core::{Rank, Suit};
    use hanabi_protocol::HanabiLiveReplay;
    use hanabi_search::HGroupSignal;

    fn signal(kind: HGroupMoveKind, target: u8, cards: &[usize], identity: Card) -> HGroupSignal {
        HGroupSignal {
            turn: 18,
            actor: PlayerId::new(2),
            target: Some(PlayerId::new(target)),
            kind,
            cards: cards.iter().map(|card| CardId::new(*card)).collect(),
            identity: Some(identity),
        }
    }

    /// p4v0s1 #19, Cathy's view: an unclued card is blind-played (Donald's
    /// red 1 for a Bluff); a clued card is simply played (his 3-clued purple
    /// 3); a card a projected clue touches is no longer blind.
    #[test]
    fn a_play_of_an_unclued_card_reads_as_a_blind_play() {
        let replay = HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-search/src/h_group/tests/fixtures/game-p4v0s1-before-turn8-revision.json"
        ))
        .unwrap();
        let view = replay
            .state_at_turn(18)
            .unwrap()
            .view_for(PlayerId::new(2))
            .unwrap();
        let mut table = Table::new(&view);
        let players = ["Alice", "Bob", "Cathy", "Donald"].map(str::to_owned);
        let step = |turn, actor, action| PlanStep {
            interpreted_identities: None,
            turn,
            projected: hanabi_search::ProjectedAction {
                actor: PlayerId::new(actor),
                action,
            },
            depends_on: None,
            consequences: hanabi_search::ProjectedConsequences::default(),
        };
        let donald = |turn, card| step(turn, 3, Action::Play(CardId::new(card)));
        assert!(
            table
                .step(&donald(19, 23), &players, None)
                .starts_with("#21: Donald blind-plays red 1 from slot 1.")
        );
        assert!(
            table
                .step(&donald(23, 14), &players, None)
                .starts_with("#25: Donald plays purple 3 from slot 2.")
        );
        let red = Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Suit(Suit::Red),
        };
        table.step(&step(24, 2, red), &players, None);
        assert!(
            table
                .step(&step(25, 0, Action::Play(CardId::new(21))), &players, None)
                .starts_with("#27: Alice plays red 1 from slot 2.")
        );
    }

    /// Rendering only: the signals copy the shape the giver's inference
    /// records for this clue, so the wording names connections, not focus.
    #[test]
    fn a_clue_names_its_connection_and_any_open_bluff_reading() {
        let replay = HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-search/src/h_group/tests/fixtures/game-p4v0s1-before-turn8-revision.json"
        ))
        .unwrap();
        let view = replay
            .state_at_turn(18)
            .unwrap()
            .view_for(PlayerId::new(2))
            .unwrap();
        let table = Table::new(&view);
        let players = ["Alice", "Bob", "Cathy", "Donald"].map(str::to_owned);
        let purple = |rank| Card::new(Suit::Purple, rank);
        let red_one = Card::new(Suit::Red, Rank::One);
        let record = ClueMeaningRecord {
            source_turn: 18,
            actions: vec![(
                PlayerId::new(2),
                Action::Clue {
                    target: PlayerId::new(1),
                    clue: Clue::Suit(Suit::Purple),
                },
            )],
            kind: Some(HGroupMoveKind::PlayClue),
            response: None,
            signals: vec![
                signal(HGroupMoveKind::PlayClue, 1, &[5], purple(Rank::Four)),
                signal(HGroupMoveKind::Finesse, 0, &[24], purple(Rank::Two)),
                signal(HGroupMoveKind::ReverseFinesse, 1, &[5], purple(Rank::Four)),
                signal(HGroupMoveKind::Bluff, 3, &[23, 5], red_one),
                signal(HGroupMoveKind::Context, 1, &[5], purple(Rank::Four)),
            ],
        };
        assert_eq!(
            table.clue_meaning(&record, &players),
            " as a Reverse Finesse on Alice's purple 2 (until ruled out, it could also read as \
             a Bluff on Donald's red 1)"
        );
        // The same connector recorded for two later cards is named once.
        let mut repeated = record.clone();
        let finesse = repeated.signals[1].clone();
        repeated.signals.push(finesse);
        assert_eq!(
            table.clue_meaning(&repeated, &players),
            table.clue_meaning(&record, &players)
        );
        assert_eq!(move_name(HGroupMoveKind::ReverseFinesse), "Reverse Finesse");

        // A Bluff names the card its target blind-plays. A reading that needs
        // one of the forecaster's own (unseen) cards is only a hypothesis.
        let bob_slot_one = view.hands[1].last().unwrap().id;
        let cathy_slot_one = view.hands[2].last().unwrap().id;
        let bluff = ClueMeaningRecord {
            source_turn: 18,
            actions: vec![(
                PlayerId::new(0),
                Action::Clue {
                    target: PlayerId::new(3),
                    clue: Clue::Suit(Suit::Purple),
                },
            )],
            kind: Some(HGroupMoveKind::Bluff),
            response: Some((PlayerId::new(1), bob_slot_one)),
            signals: vec![HGroupSignal {
                cards: vec![cathy_slot_one],
                ..signal(HGroupMoveKind::Finesse, 2, &[], purple(Rank::Two))
            }],
        };
        let face = card_name(view.hands[1].last().unwrap().identity.unwrap());
        assert_eq!(
            table.clue_meaning(&bluff, &players),
            format!(" as a Bluff on Bob's {face}")
        );
    }

    /// Rendering only, in the signal shape the engine records for Cathy's
    /// red to Donald in the p4v0s1 #20 branch (user ruling: a non-valuable
    /// Tempo Clue whose Chop Move spills over to Alice). The admitted generic
    /// Play Clue must not hide the Tempo Clue and its Chop Move.
    #[test]
    fn a_tempo_clue_names_its_spillover_chop_move() {
        let replay = HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-search/src/h_group/tests/fixtures/game-p4v0s1-before-turn19-blue-five-revision.json"
        ))
        .unwrap();
        let view = replay
            .state_at_turn(18)
            .unwrap()
            .view_for(PlayerId::new(1))
            .unwrap();
        let table = Table::new(&view);
        let players = ["Alice", "Bob", "Cathy", "Donald"].map(str::to_owned);
        let red_three = Card::new(Suit::Red, Rank::Three);
        let unnamed = |kind, target, card| HGroupSignal {
            identity: None,
            ..signal(kind, target, &[card], red_three)
        };
        let record = ClueMeaningRecord {
            source_turn: 18,
            actions: vec![(
                PlayerId::new(2),
                Action::Clue {
                    target: PlayerId::new(3),
                    clue: Clue::Suit(Suit::Red),
                },
            )],
            kind: Some(HGroupMoveKind::PlayClue),
            response: None,
            signals: vec![
                unnamed(HGroupMoveKind::PlayClue, 3, 13),
                unnamed(HGroupMoveKind::TempoClue, 3, 13),
                unnamed(HGroupMoveKind::ChopMove, 0, 1),
                unnamed(HGroupMoveKind::SpilloverChopMove, 0, 1),
            ],
        };
        assert_eq!(
            table.clue_meaning(&record, &players),
            " as a Tempo Clue on Donald's red 3 and a Spillover Chop Move on Alice's yellow 1"
        );
    }

    /// Rendering only, in the signal shape the engine records for Cathy's
    /// 2 to Bob in a p4v0s3 #7 forecast: with 8 clue tokens she saves his
    /// purple 2, which is not on chop. The admitted generic Save Clue must
    /// not hide that it is an 8 Clue Save (the user asked why an off-chop
    /// card was called a Save Clue, 2026-12-13).
    #[test]
    fn an_eight_clue_save_is_not_labelled_a_plain_save_clue() {
        let replay = HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s3.json"
        ))
        .unwrap();
        let view = replay
            .state_at_turn(8)
            .unwrap()
            .view_for(PlayerId::new(2))
            .unwrap();
        let table = Table::new(&view);
        let players = ["Alice", "Bob", "Cathy", "Donald"].map(str::to_owned);
        let purple_two = Card::new(Suit::Purple, Rank::Two);
        let card = view.hands[1]
            .iter()
            .find(|card| card.identity == Some(purple_two))
            .unwrap()
            .id;
        let on_card = |kind| signal(kind, 1, &[card.index()], purple_two);
        let record = ClueMeaningRecord {
            source_turn: 8,
            actions: vec![(
                PlayerId::new(2),
                Action::Clue {
                    target: PlayerId::new(1),
                    clue: Clue::Rank(Rank::Two),
                },
            )],
            kind: Some(HGroupMoveKind::SaveClue),
            response: None,
            signals: vec![
                on_card(HGroupMoveKind::SaveClue),
                on_card(HGroupMoveKind::EightClueSave),
            ],
        };
        assert_eq!(
            table.clue_meaning(&record, &players),
            " as an Eight Clue Save on Bob's purple 2"
        );
    }
}
