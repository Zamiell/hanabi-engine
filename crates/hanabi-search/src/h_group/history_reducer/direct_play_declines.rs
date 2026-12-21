//! Direct Play promises their owner has publicly declined.

use hanabi_core::{CardId, PlayerId};

use super::ReplayReducer;
use crate::h_group::{
    connection::ConnectionManager,
    identity::is_playable_at,
    journal::ConventionJournal,
    model::{CardSet, HGroupClueInterpretation, HGroupClueKind},
    move_kind::HGroupMoveKind,
};

/// Whether a clue carries a recognized obligation that takes precedence over
/// an immediate play. Keeping this precedence in one typed transition avoids
/// each recognizer independently deciding whether an old promise survived.
pub(super) fn clue_permits_direct_play_deferral(signals: &ConventionJournal, turn: u32) -> bool {
    // A recognized clue action does not falsify an older playable card merely
    // because its owner spent this turn giving the clue. In particular, a
    // Finesse with a Lie Component is a team obligation, so performing it can
    // legitimately defer an otherwise-due direct Play promise.
    // Source: https://hanabi.github.io/extras/special-finesses/#finesses-with-a-lie-component
    signals.iter().any(|signal| {
        signal.turn == turn
            && matches!(
                signal.kind,
                HGroupMoveKind::PlayClue
                    | HGroupMoveKind::FixClue
                    | HGroupMoveKind::SaveClue
                    | HGroupMoveKind::FiveStall
                    | HGroupMoveKind::Stall
                    | HGroupMoveKind::Context
                    | HGroupMoveKind::DoubleDiscardAvoidance
                    | HGroupMoveKind::LockedHandSave
                    | HGroupMoveKind::EightClueSave
                    | HGroupMoveKind::LieComponentFinesse
            )
    })
}

/// Direct Play promises that their owner has publicly declined.
///
/// This does not rewrite clue facts or feed back into recognizers. It is an
/// action-selection fact: the card should not be played from that superseded
/// interpretation, while later rules may still reason from the objective clue
/// information. Ordered connections own their separate lifecycle in
/// `ConnectionManager` and may span turns.
#[derive(Clone, Debug, Default)]
pub(super) struct DeclinedDirectPlays {
    cards: CardSet,
    /// The turn a discard's one-round hesitation began, per declined card.
    /// A card declined by a clue has no entry: it stays declined until a
    /// later clue retouches it.
    hesitations: Vec<(CardId, u32)>,
}

impl DeclinedDirectPlays {
    /// The declined cards.
    pub(super) const fn cards(&self) -> &CardSet {
        &self.cards
    }

    pub(super) fn into_cards(self) -> CardSet {
        self.cards
    }

    /// A later clue retouched `card`, restoring its direct interpretation.
    pub(super) fn retouch(&mut self, card: CardId) {
        self.cards.remove(&card);
        self.hesitations.retain(|(declined, _)| *declined != card);
    }

    /// Restores every discard hesitation older than one round at `turn`.
    pub(super) fn expire_hesitations(&mut self, turn: u32, player_count: u8) {
        let hesitations = &self.hesitations;
        self.cards.retain(|card| {
            hesitations
                .iter()
                .find_map(|(declined, start)| (declined == card).then_some(*start))
                .is_none_or(|start| turn < start.saturating_add(u32::from(player_count)))
        });
    }

    #[expect(clippy::too_many_arguments)]
    fn record(
        &mut self,
        actor: PlayerId,
        temporary_from_turn: Option<u32>,
        hands: &[Vec<CardId>],
        clues: &[HGroupClueInterpretation],
        already_playing: &CardSet,
        pending_connections: &ConnectionManager,
        known_playable: &CardSet,
    ) {
        let connection_cards = pending_connections
            .iter()
            .flat_map(|connection| {
                connection
                    .cards
                    .iter()
                    .copied()
                    .chain(core::iter::once(connection.focus))
            })
            .collect::<CardSet>();
        let newly_declined = hands[actor.index()]
            .iter()
            .copied()
            .filter(|card| {
                let has_direct_play_clue = clues.iter().rev().any(|clue| {
                    clue.target == actor
                        && clue.focus == *card
                        && clue.kind == HGroupClueKind::Play
                        && clue
                            .play_identities
                            .all_nonempty(|identity| is_playable_at(clue.stack_heights, identity))
                });
                (already_playing.contains(card) || has_direct_play_clue)
                    && !connection_cards.contains(card)
                    && !known_playable.contains(card)
            })
            .collect::<Vec<_>>();
        for card in newly_declined {
            self.cards.insert(card);
            if let Some(turn) = temporary_from_turn {
                if let Some((_, declined_turn)) = self
                    .hesitations
                    .iter_mut()
                    .find(|(declined, _)| *declined == card)
                {
                    *declined_turn = turn;
                } else {
                    self.hesitations.push((card, turn));
                }
            } else {
                self.hesitations.retain(|(declined, _)| *declined != card);
            }
        }
    }
}

impl ReplayReducer {
    /// `actor` acted at `turn` instead of making the direct plays promised in
    /// their hand. `temporary_from_turn` is set for a discard, a one-round
    /// hesitation; a clue declines until a later clue retouches the card.
    pub(super) fn decline_direct_plays(
        &mut self,
        actor: PlayerId,
        turn: u32,
        temporary_from_turn: Option<u32>,
    ) {
        // Declining does not falsify an already exact, playable identity.
        // Preserve the known play instead of requiring a redundant re-clue.
        let known_playable = self.hands[actor.index()]
            .iter()
            .copied()
            .filter(|card| {
                self.signals
                    .facts()
                    .known_identity_before(*card, turn)
                    .is_some_and(|identity| is_playable_at(self.stack_heights, identity))
            })
            .collect();
        self.declined_direct_plays.record(
            actor,
            temporary_from_turn,
            &self.hands,
            &self.clues,
            &self.cards.already_playing,
            &self.pending_connections,
            &known_playable,
        );
    }
}
