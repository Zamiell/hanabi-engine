use core::ops::{Deref, DerefMut};
use std::{collections::HashMap, hash::BuildHasherDefault};

use hanabi_core::CardId;

use super::{
    connection::{ConnectionManager, ConnectionStatus, ConnectionTransitionReason, PromiseId},
    model::{CardSet, CompactIdHasher, HGroupConnectionKind},
    rules::HGroupRuleId,
    transition::{CardFactChange, FactChangeKind, MaterializedCardFact},
};

/// Stable provenance for a materialized convention fact.
///
/// Facts may have more than one source. Retracting one interpretation only
/// removes the materialized fact when no other live source still establishes
/// it. This is the convention-layer equivalent of truth maintenance.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum EffectSource {
    /// Objective clue information established by the public event itself.
    Event(u32),
    /// A post-event convention rule and the turn on which it fired.
    Rule { turn: u32, rule: HGroupRuleId },
    /// A delayed Prompt/Finesse promise with an independently retractable
    /// lifecycle.
    Promise(PromiseId),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct FactRetraction {
    pub(super) card: CardId,
    pub(super) source: EffectSource,
    pub(super) reason: ConnectionTransitionReason,
}

/// A source-aware set with the same read surface as `CardSet`.
///
/// Existing recognizers may continue borrowing the materialized set while
/// reducer boundaries reconcile their changes with a typed source. New code
/// should use `insert_from` and `retract_source` directly.
#[derive(Clone, Debug, Default)]
pub(super) struct ProvenancedCardSet {
    materialized: CardSet,
    sources: HashMap<CardId, Vec<EffectSource>, BuildHasherDefault<CompactIdHasher>>,
    retractions: Vec<FactRetraction>,
}

impl ProvenancedCardSet {
    pub(super) fn insert_from(&mut self, source: EffectSource, card: CardId) -> bool {
        let sources = self.sources.entry(card).or_default();
        if !sources.contains(&source) {
            sources.push(source);
        }
        self.materialized.insert(card)
    }

    pub(super) fn extend_from(
        &mut self,
        source: EffectSource,
        cards: impl IntoIterator<Item = CardId>,
    ) {
        for card in cards {
            self.insert_from(source, card);
        }
    }

    pub(super) fn sources(&self, card: CardId) -> &[EffectSource] {
        self.sources.get(&card).map_or(&[], Vec::as_slice)
    }

    pub(super) fn retract_source(
        &mut self,
        source: EffectSource,
        reason: ConnectionTransitionReason,
    ) -> Vec<CardId> {
        let cards = self
            .sources
            .iter()
            .filter_map(|(card, sources)| sources.contains(&source).then_some(*card))
            .collect::<Vec<_>>();
        let mut removed = Vec::new();
        for card in cards {
            let Some(sources) = self.sources.get_mut(&card) else {
                continue;
            };
            sources.retain(|candidate| *candidate != source);
            self.retractions.push(FactRetraction {
                card,
                source,
                reason,
            });
            if sources.is_empty() {
                self.sources.remove(&card);
                self.materialized.remove(&card);
                removed.push(card);
            }
        }
        removed
    }

    /// Withdraw a fact from every source at once, recording each retraction,
    /// so the materialized set and its provenance stay in step.
    pub(super) fn retract_card(&mut self, card: CardId, reason: ConnectionTransitionReason) {
        for source in self.sources.remove(&card).unwrap_or_default() {
            self.retractions.push(FactRetraction {
                card,
                source,
                reason,
            });
        }
        self.materialized.remove(&card);
    }

    pub(super) fn mask(&self) -> u64 {
        self.materialized.mask()
    }

    /// Bitset counterpart of `reconcile`, used by the hot replay loop. A
    /// standard game has at most 50 card IDs, so one machine word captures an
    /// exact snapshot without cloning hash tables for every rule.
    pub(super) fn reconcile_mask(&mut self, before: u64, source: EffectSource) {
        let after = self.mask();
        let mut added = after & !before;
        while added != 0 {
            let index = added.trailing_zeros() as usize;
            let card = CardId::new(index);
            if self.sources(card).is_empty() {
                self.sources.entry(card).or_default().push(source);
            }
            added &= added - 1;
        }
        let mut removed = before & !after;
        while removed != 0 {
            let index = removed.trailing_zeros() as usize;
            self.sources.remove(&CardId::new(index));
            removed &= removed - 1;
        }
    }

    pub(super) fn materialized(&self) -> &CardSet {
        &self.materialized
    }

    pub(super) fn retractions(&self) -> &[FactRetraction] {
        &self.retractions
    }

    pub(super) fn validate(&self) -> Result<(), String> {
        if let Some(card) = self
            .materialized
            .iter()
            .find(|card| self.sources(**card).is_empty())
        {
            return Err(format!(
                "materialized convention fact {card:?} has no source"
            ));
        }
        if let Some(card) = self
            .sources
            .keys()
            .find(|card| !self.materialized.contains(card))
        {
            return Err(format!(
                "provenance exists for non-materialized card {card:?}"
            ));
        }
        Ok(())
    }
}

/// The provenance-backed convention card sets a replay maintains, captured
/// and reconciled together at each event boundary.
#[derive(Clone, Debug, Default)]
pub(super) struct ConventionCardSets {
    pub(super) explicitly_clued: ProvenancedCardSet,
    pub(super) invisibly_clued: ProvenancedCardSet,
    pub(super) already_playing: ProvenancedCardSet,
    pub(super) chop_moved: ProvenancedCardSet,
    pub(super) forced_playable: ProvenancedCardSet,
}

impl ConventionCardSets {
    pub(super) fn snapshot(&self) -> ConventionCardSetSnapshot {
        ConventionCardSetSnapshot::capture(
            &self.explicitly_clued,
            &self.invisibly_clued,
            &self.already_playing,
            &self.chop_moved,
            &self.forced_playable,
        )
    }

    /// Cards a clue or Chop Move protects, counting every invisible clue.
    pub(super) fn protected(&self) -> super::model::CardSet {
        self.protected_with(&self.invisibly_clued)
    }

    /// Cards a clue or Chop Move protects, counting only the `invisible`
    /// clues given.
    pub(super) fn protected_with(
        &self,
        invisible: &super::model::CardSet,
    ) -> super::model::CardSet {
        super::model::protected_cards(&self.explicitly_clued, invisible, &self.chop_moved)
    }

    /// Attributes every change since `before` to `source`.
    pub(super) fn reconcile(&mut self, before: &ConventionCardSetSnapshot, source: EffectSource) {
        self.explicitly_clued
            .reconcile_mask(before.explicitly_clued, source);
        self.invisibly_clued
            .reconcile_mask(before.invisibly_clued, source);
        self.already_playing
            .reconcile_mask(before.already_playing, source);
        self.chop_moved.reconcile_mask(before.chop_moved, source);
        self.forced_playable
            .reconcile_mask(before.forced_playable, source);
    }
}

/// Exact compact snapshot of every provenance-backed materialized card set.
/// Standard Hanabi has only 50 card IDs, so each domain fits in one `u64`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ConventionCardSetSnapshot {
    pub(super) explicitly_clued: u64,
    pub(super) invisibly_clued: u64,
    pub(super) already_playing: u64,
    pub(super) chop_moved: u64,
    pub(super) forced_playable: u64,
}

impl ConventionCardSetSnapshot {
    pub(super) fn capture(
        explicitly_clued: &ProvenancedCardSet,
        invisibly_clued: &ProvenancedCardSet,
        already_playing: &ProvenancedCardSet,
        chop_moved: &ProvenancedCardSet,
        forced_playable: &ProvenancedCardSet,
    ) -> Self {
        Self {
            explicitly_clued: explicitly_clued.mask(),
            invisibly_clued: invisibly_clued.mask(),
            already_playing: already_playing.mask(),
            chop_moved: chop_moved.mask(),
            forced_playable: forced_playable.mask(),
        }
    }

    pub(super) fn changes_to(&self, after: &Self) -> Vec<CardFactChange> {
        let mut changes = Vec::new();
        append_card_set_changes(
            &mut changes,
            MaterializedCardFact::ExplicitlyClued,
            self.explicitly_clued,
            after.explicitly_clued,
        );
        append_card_set_changes(
            &mut changes,
            MaterializedCardFact::InvisiblyClued,
            self.invisibly_clued,
            after.invisibly_clued,
        );
        append_card_set_changes(
            &mut changes,
            MaterializedCardFact::AlreadyPlaying,
            self.already_playing,
            after.already_playing,
        );
        append_card_set_changes(
            &mut changes,
            MaterializedCardFact::ChopMoved,
            self.chop_moved,
            after.chop_moved,
        );
        append_card_set_changes(
            &mut changes,
            MaterializedCardFact::ForcedPlayable,
            self.forced_playable,
            after.forced_playable,
        );
        changes.sort_unstable_by_key(|change| {
            (change.fact as u8, change.card.index(), change.kind as u8)
        });
        changes
    }
}

fn append_card_set_changes(
    changes: &mut Vec<CardFactChange>,
    fact: MaterializedCardFact,
    before: u64,
    after: u64,
) {
    let append = |changes: &mut Vec<CardFactChange>, mut bits: u64, kind| {
        while bits != 0 {
            let index = bits.trailing_zeros() as usize;
            changes.push(CardFactChange {
                fact,
                card: CardId::new(index),
                kind,
            });
            bits &= bits - 1;
        }
    };
    append(changes, before & !after, FactChangeKind::Removed);
    append(changes, after & !before, FactChangeKind::Added);
}

/// Commits all delayed-connection consequences at the same lifecycle
/// boundary as the `ConnectionManager` transition that owns them.
pub(super) fn reconcile_connection_fact_lifecycles(
    pending: &ConnectionManager,
    transition_start: usize,
    invisibly_clued: &mut ProvenancedCardSet,
    already_playing: &mut ProvenancedCardSet,
    forced_playable: &mut ProvenancedCardSet,
) {
    for transition in &pending.transitions()[transition_start..] {
        let source = EffectSource::Promise(transition.promise);
        if transition.reason == ConnectionTransitionReason::Scheduled
            && let Some(connection) = pending
                .iter()
                .find(|connection| connection.promise == transition.promise)
        {
            if connection.kind == HGroupConnectionKind::Finesse {
                for card in &connection.cards {
                    if invisibly_clued.contains(card) {
                        invisibly_clued.insert_from(source, *card);
                    }
                }
            }
            if already_playing.contains(&connection.focus) {
                already_playing.insert_from(source, connection.focus);
            }
            for card in &connection.cards {
                if forced_playable.contains(card) {
                    forced_playable.insert_from(source, *card);
                }
            }
        }
        if transition.to != ConnectionStatus::Pending {
            if transition.to == ConnectionStatus::Satisfied
                && !pending
                    .iter()
                    .any(|connection| connection.focus == transition.focus)
                && already_playing.contains(&transition.focus)
            {
                // Once the final connector succeeds, the focus is no longer
                // conditionally playable because of a live promise; it is a
                // settled consequence of this public play. Transfer that fact
                // before retracting the completed promise's provenance.
                already_playing.insert_from(EffectSource::Event(transition.turn), transition.focus);
            }
            invisibly_clued.retract_source(source, transition.reason);
            already_playing.retract_source(source, transition.reason);
            forced_playable.retract_source(source, transition.reason);
        }
    }
}

impl Deref for ProvenancedCardSet {
    type Target = CardSet;

    fn deref(&self) -> &Self::Target {
        &self.materialized
    }
}

impl DerefMut for ProvenancedCardSet {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.materialized
    }
}

impl IntoIterator for &ProvenancedCardSet {
    type Item = &'static CardId;
    type IntoIter = super::model::CardSetIter;

    fn into_iter(self) -> Self::IntoIter {
        self.materialized.iter()
    }
}

impl Extend<CardId> for ProvenancedCardSet {
    fn extend<T: IntoIterator<Item = CardId>>(&mut self, iter: T) {
        // Recognition mutates only a transaction's materialized working set.
        // The rule/event reducer attaches provenance when the transaction is
        // committed; assigning a fake source here would hide missed commits.
        self.materialized.extend(iter);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retracting_one_source_preserves_an_independently_supported_fact() {
        let card = CardId::new(3);
        let mut facts = ProvenancedCardSet::default();
        facts.insert_from(EffectSource::Event(1), card);
        facts.insert_from(EffectSource::Promise(PromiseId::from_raw(7)), card);

        assert_eq!(
            facts.retract_source(
                EffectSource::Promise(PromiseId::from_raw(7)),
                ConnectionTransitionReason::Superseded,
            ),
            []
        );
        assert!(facts.contains(&card));
        assert_eq!(facts.sources(card), [EffectSource::Event(1)]);
    }

    #[test]
    fn unsourced_materialized_fact_is_rejected_until_reducer_commit() {
        let card = CardId::new(4);
        let mut facts = ProvenancedCardSet::default();
        facts.materialized.insert(card);
        assert!(facts.validate().is_err());

        facts.reconcile_mask(0, EffectSource::Event(2));
        assert_eq!(facts.validate(), Ok(()));
        assert_eq!(facts.sources(card), [EffectSource::Event(2)]);
    }

    /// Withdrawing a refuted Bluff's blind play must drop the card's
    /// provenance with it; a materialized-set removal alone left sources for
    /// a non-materialized card and failed replay validation (CI profile
    /// rollouts, levels 19-22).
    #[test]
    fn retracting_a_card_removes_every_source_and_stays_valid() {
        let card = CardId::new(31);
        let mut facts = ProvenancedCardSet::default();
        facts.insert_from(EffectSource::Event(1), card);
        facts.insert_from(EffectSource::Promise(PromiseId::from_raw(7)), card);

        facts.retract_card(card, ConnectionTransitionReason::Superseded);
        assert!(!facts.contains(&card));
        assert_eq!(facts.sources(card), []);
        assert_eq!(facts.retractions().len(), 2);
        assert_eq!(facts.validate(), Ok(()));
    }

    use hanabi_core::{Card, Rank, Suit};

    use crate::{
        h_group::{
            connection::{
                ConnectionManager, ConnectionObligation, ConnectionTransitionReason, PromiseId,
            },
            model::HGroupConnectionKind,
        },
        test_fixtures::BOB,
    };

    #[test]
    fn cancelling_a_promise_atomically_retracts_its_materialized_effects() {
        let mut pending = ConnectionManager::default();
        let card = CardId::new(5);
        let focus = CardId::new(9);
        let promise = pending.start(
            3,
            ConnectionObligation {
                promise: PromiseId::UNASSIGNED,
                actor: BOB,
                cards: vec![card],
                expected: Card::new(Suit::Red, Rank::Two),
                focus_identity: Card::new(Suit::Red, Rank::Three),
                kind: HGroupConnectionKind::Finesse,
                focus,
                step: 0,
            },
        );
        let source = EffectSource::Promise(promise);
        let mut invisible = ProvenancedCardSet::default();
        let mut playing = ProvenancedCardSet::default();
        let mut forced = ProvenancedCardSet::default();
        invisible.insert_from(source, card);
        playing.insert_from(source, focus);

        let transition_start = pending.transitions().len();
        pending.cancel_where(
            4,
            ConnectionTransitionReason::FocusInvalidated,
            |connection| connection.promise == promise,
        );
        reconcile_connection_fact_lifecycles(
            &pending,
            transition_start,
            &mut invisible,
            &mut playing,
            &mut forced,
        );

        assert!(!invisible.contains(&card));
        assert!(!playing.contains(&focus));
        assert_eq!(invisible.retractions().len(), 1);
        assert_eq!(playing.retractions().len(), 1);
    }
}
