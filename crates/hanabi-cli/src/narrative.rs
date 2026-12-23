//! English renderings of projected lines: actions by slot and visible face,
//! and the cards behind a frontier's secured count. Unknown cards stay
//! unknown; nothing here runs inference.
use core::fmt::Write as _;

use hanabi_core::{Action, Card, CardId, PlayerId, PlayerView, STANDARD_DECK_SIZE};
use hanabi_search::{ClueMeaningRecord, HGroupMoveKind, IdentitySet, PlanStep, SecuredCard};

use crate::live_move;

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

fn domain(identities: IdentitySet) -> String {
    identities
        .iter()
        .map(|card| card.to_string())
        .collect::<Vec<_>>()
        .join(" or ")
}

impl Table {
    pub(crate) fn new(view: &PlayerView) -> Self {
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
            // Cards are dealt in card order, so the next draw is the number
            // of cards already drawn.
            next_id: STANDARD_DECK_SIZE - view.deck_size,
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
                let actually = face.map_or_else(String::new, |face| format!(" (actually {face})"));
                let text = match (face, belief) {
                    (Some(face), _) if knows => {
                        format!("{name} {verb} {face} from slot {slot}")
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
                            touched.push(format!("slot {slot} ({face})"));
                        }
                        Some(_) => {}
                        None => unseen.push(slot.to_string()),
                    }
                }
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
            let _ = write!(text, " This loses the last visible {risk}.");
        }
        if consequences.assumed {
            let _ = write!(
                text,
                " This is the likely move: a clue that needs a card this forecast cannot see may \
                 replace it."
            );
        }
        if let Some(risk) = consequences.possible_bottom_deck_risk {
            let _ = write!(text, " It may lose the last visible {risk}.");
        }
        if let Some(violation) = consequences.save_principle_violation {
            let _ = write!(text, " This breaks the Save Principle ({violation:?}).");
        }
        // A move is labelled by the Hanab Live position that first shows its
        // result: the player deciding at position `#N` makes move `#N+1`.
        format!("#{}: {text}", live_move(step.turn))
    }

    /// "Donald discarding slot 3, an unknown card (actually yellow 4)".
    pub(crate) fn pending_discard(&self, card: CardId, players: &[String]) -> Option<String> {
        let (player, slot, face) = self.locate(card)?;
        Some(format!(
            "{} discarding slot {slot}, an unknown card{}",
            players[player],
            face.map_or_else(String::new, |face| format!(" (actually {face})"))
        ))
    }

    /// "Alice's purple 2" or "Alice's unseen slot 1".
    fn owned_card(&self, card: CardId, players: &[String]) -> Option<String> {
        let (player, slot, face) = self.locate(card)?;
        Some(match face {
            Some(face) => format!("{}'s {face}", players[player]),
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
                with_article(kind.display_name()),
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
                format!(" as {}", with_article(kind.display_name()))
            } else {
                format!(" as {}", phrase(&(kind, targets)))
            }
        } else {
            format!(
                " as {}",
                chosen.iter().map(phrase).collect::<Vec<_>>().join(" and ")
            )
        };
        if let Some((kind, identity)) = record.duplication {
            let _ = write!(
                text,
                " ({}: {identity} is already gotten)",
                with_article(kind.display_name())
            );
        }
        text += &self.chop_moves(record, players);
        if let Some(kind) = record.kind {
            let implied_tempo = tempo && kind == HGroupMoveKind::PlayClue;
            let implied_eight = eight_clue_save && kind == HGroupMoveKind::SaveClue;
            let shown = implied_tempo
                || implied_eight
                || chosen
                    .iter()
                    .any(|(shown, _)| shown.display_name().ends_with(kind.display_name()))
                || (chosen.is_empty() && text.contains(kind.display_name()));
            let implied = kind == HGroupMoveKind::PlayClue && !chosen.is_empty();
            if !shown && !implied {
                let _ = write!(text, " (admitted as {})", with_article(kind.display_name()));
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
            let name = with_article(signal.kind.display_name());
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
            let generic = kind.display_name();
            let redundant = groups
                .iter()
                .enumerate()
                .any(|(other, (other_kind, other_cards))| {
                    let name = other_kind.display_name();
                    other != index
                        && other_cards == cards
                        && ((name != generic && name.ends_with(generic))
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
                let _ = write!(text, " (as {identity})");
            } else if face != Some(identity) {
                let _ = write!(text, " (read as {identity})");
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
                        format!("{owner}'s {} in slot {slot}", secured.identity)
                    }
                    Some((_, slot, None)) => format!(
                        "{owner}'s unseen slot {slot}, counted as {}",
                        secured.identity
                    ),
                    None => format!("{owner}'s {}", secured.identity),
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

fn with_article(phrase: &str) -> String {
    let vowel = phrase
        .chars()
        .next()
        .is_some_and(|first| "AEIOU8".contains(first));
    format!("{} {phrase}", if vowel { "an" } else { "a" })
}

/// Moves that connect other cards to a clue's focus.
fn is_connection(kind: HGroupMoveKind) -> bool {
    let name = kind.display_name();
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
mod tests;
