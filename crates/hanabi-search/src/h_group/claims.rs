//! Exact convention identity claims: which identity a card is promised to
//! be, and whether another card already holds that promise (Good Touch).
//! `IdentityClaims` answers from a finished replay; `claimed_identities_at_clue`
//! answers while the history reducer is still interpreting a clue, from the
//! same components the clue-time snapshot readings in
//! `interpretation/snapshot.rs` use.

use hanabi_core::{Card, CardId, ClueFacts, PlayerView};

use super::{
    connection::ConnectionManager,
    facts::ConventionFacts,
    model::{CardSet, HGroupClueInterpretation, HGroupState},
    turn_context::HistoricalView,
};
use crate::IdentitySet;

/// Observer-safe authority for exact convention identity claims. Relational
/// `OneOf` claims deliberately do not become exact claims on every candidate.
pub(super) struct IdentityClaims<'a> {
    view: &'a PlayerView,
    replay: &'a HGroupState,
}

impl<'a> IdentityClaims<'a> {
    pub(super) const fn new(view: &'a PlayerView, replay: &'a HGroupState) -> Self {
        Self { view, replay }
    }

    pub(super) fn exact_identity(&self, card: CardId) -> Option<Card> {
        self.view
            .hands
            .iter()
            .flatten()
            .find(|observed| observed.id == card)
            .and_then(|observed| observed.identity)
            .or_else(|| self.replay.cards.facts.known_identity(card))
            .or_else(|| {
                let clue = self
                    .replay
                    .clues
                    .iter()
                    .rev()
                    .find(|clue| clue.focus == card)?;
                clue.focus_identities.single()
            })
    }

    pub(super) fn identity_claimed_elsewhere(&self, excluded: CardId, identity: Card) -> bool {
        self.replay
            .cards
            .already_playing
            .iter()
            .any(|card| *card != excluded && self.exact_identity(*card) == Some(identity))
            || self.replay.pending_connections.iter().any(|connection| {
                connection.expected == identity && !connection.cards.contains(&excluded)
            })
            || self.replay.hands.iter().flatten().copied().any(|card| {
                card != excluded
                    && !self.replay.cards.facts.fixed_cards().contains(&card)
                    && !self.replay.cards.invalidated_focuses.contains(&card)
                    && self
                        .replay
                        .clues
                        .iter()
                        .rev()
                        .find(|clue| clue.focus == card)
                        .is_some_and(|clue| {
                            clue.play_identities == IdentitySet::singleton(identity)
                        })
            })
    }
}

/// Exact Good Touch claims visible while a clue is being interpreted. The
/// full replay state does not exist until the event loop completes, so this
/// boundary accepts the canonical components directly.
#[expect(clippy::too_many_arguments)]
pub(super) fn claimed_identities_at_clue(
    focus: CardId,
    hands: &[Vec<CardId>],
    historical: &HistoricalView<'_>,
    clue_facts: &[ClueFacts],
    convention_facts: &ConventionFacts,
    clues: &[HGroupClueInterpretation],
    gotten: &CardSet,
    pending: &ConnectionManager,
) -> IdentitySet {
    let live_cards = hands.iter().flatten().copied().collect::<CardSet>();
    let claimed = gotten
        .iter()
        .copied()
        .filter(|card| {
            *card != focus
                && live_cards.contains(card)
                && !convention_facts.fixed_cards().contains(card)
        })
        .fold(IdentitySet::default(), |claimed, card| {
            // `HistoricalView` already hides the observer's physical hand.
            // Do not additionally hide the clue giver's card: a recipient can
            // see it, and the giver may independently know an exact identity
            // from an earlier convention promise. Good Touch may use either
            // source, but never simulator-only truth.
            let identity = historical
                .identity(card)
                .or_else(|| IdentitySet::from_facts(clue_facts[card.index()]).single())
                .or_else(|| {
                    let prior = clues.iter().rev().find(|prior| prior.focus == card)?;
                    // Good Touch reserves exact playing promises. A Save is
                    // protection, not an assertion that another clue cannot
                    // retain the same identity in a Play/Save superposition.
                    prior.play_identities.single()
                });
            identity.map_or(claimed, |identity| {
                claimed.union(IdentitySet::singleton(identity))
            })
        });
    pending.iter().fold(claimed, |claimed, connection| {
        connection
            .cards
            .first()
            .filter(|card| **card != focus && live_cards.contains(card))
            .map_or(claimed, |_| {
                claimed.union(IdentitySet::singleton(connection.expected))
            })
    })
}
