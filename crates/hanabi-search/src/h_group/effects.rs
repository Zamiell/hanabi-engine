use core::ops::Deref;
use std::collections::HashMap;
use std::hash::BuildHasherDefault;

use super::{CompactIdHasher, ConventionFacts, HGroupMoveKind, HGroupSignal};

/// Indexed, append-only explanation history.
///
/// Production code uses these typed queries instead of repeatedly scanning
/// the audit log and accidentally confusing an old explanation with current
/// convention truth.
#[derive(Clone, Debug, Default)]
pub(super) struct SignalHistory {
    signals: Vec<HGroupSignal>,
    by_kind: HashMap<HGroupMoveKind, Vec<usize>, BuildHasherDefault<CompactIdHasher>>,
}

impl SignalHistory {
    fn push(&mut self, signal: HGroupSignal) {
        let index = self.signals.len();
        self.by_kind.entry(signal.kind).or_default().push(index);
        self.signals.push(signal);
    }

    pub(super) fn of_kind(
        &self,
        kind: HGroupMoveKind,
    ) -> impl DoubleEndedIterator<Item = &HGroupSignal> {
        self.by_kind
            .get(&kind)
            .into_iter()
            .flatten()
            .filter_map(|index| self.signals.get(*index))
    }

    pub(super) fn at_turn(
        &self,
        turn: u32,
        kind: HGroupMoveKind,
    ) -> impl Iterator<Item = &HGroupSignal> {
        self.of_kind(kind).filter(move |signal| signal.turn == turn)
    }

    pub(super) fn latest(&self, kind: HGroupMoveKind) -> Option<&HGroupSignal> {
        self.by_kind
            .get(&kind)
            .and_then(|indices| indices.last())
            .and_then(|index| self.signals.get(*index))
    }

    pub(super) fn has_at_turn(&self, turn: u32, kind: HGroupMoveKind) -> bool {
        self.at_turn(turn, kind).next().is_some()
    }

    pub(super) fn into_vec(self) -> Vec<HGroupSignal> {
        self.signals
    }
}

impl Deref for SignalHistory {
    type Target = [HGroupSignal];

    fn deref(&self) -> &Self::Target {
        &self.signals
    }
}

/// A recognized signal on its way into a [`ConventionJournal`]. Kept as the
/// entry point of [`ConventionReducer::apply`]; [`ConventionJournal::record`]
/// applies the signal's effects directly.
#[derive(Clone, Debug)]
pub(super) struct EffectBatch {
    signal: HGroupSignal,
}

impl EffectBatch {
    pub(super) const fn recognized(signal: HGroupSignal) -> Self {
        Self { signal }
    }
}

/// Append-only explanations paired with incrementally maintained current
/// convention truth. Consumers may inspect the explanation slice, but only
/// the reducer can append to it or change materialized facts.
#[derive(Clone, Debug, Default)]
pub(super) struct ConventionJournal {
    signals: SignalHistory,
    facts: ConventionFacts,
}

impl ConventionJournal {
    pub(super) const fn facts(&self) -> &ConventionFacts {
        &self.facts
    }

    pub(super) fn into_parts(self) -> (SignalHistory, ConventionFacts) {
        (self.signals, self.facts)
    }

    pub(super) fn len(&self) -> usize {
        self.signals.len()
    }

    /// Only Tempo Clue recognition records this reading.
    pub(super) fn record_tempo(&mut self, record: super::facts::TempoRecord) {
        self.facts.record_tempo(record);
    }

    /// Iterates provenance when a rule genuinely needs a cross-kind causal
    /// history query. Current-state consumers must use `facts`; same-kind and
    /// same-turn recognizers should use the indexed methods below.
    pub(super) fn iter(&self) -> core::slice::Iter<'_, HGroupSignal> {
        self.signals.iter()
    }

    pub(super) fn of_kind(
        &self,
        kind: HGroupMoveKind,
    ) -> impl DoubleEndedIterator<Item = &HGroupSignal> {
        self.signals.of_kind(kind)
    }

    pub(super) fn latest(&self, kind: HGroupMoveKind) -> Option<&HGroupSignal> {
        self.signals.latest(kind)
    }

    pub(super) fn has_at_turn(&self, turn: u32, kind: HGroupMoveKind) -> bool {
        self.signals.has_at_turn(turn, kind)
    }

    /// Applies a recognized signal: first its fixed/priority change, then its
    /// identity effect, then the explanation itself unless the same signal
    /// is already recorded. Reducers own mutation and idempotence; rule
    /// recognizers only describe what they observed.
    pub(super) fn record(&mut self, signal: HGroupSignal) {
        match signal.kind {
            HGroupMoveKind::FixClue => self.facts.set_fixed(&signal.cards, true),
            HGroupMoveKind::PlayClue => self.facts.set_fixed(&signal.cards, false),
            HGroupMoveKind::Priority => self.facts.set_priority(&signal.cards, true),
            HGroupMoveKind::Retraction => self.facts.set_priority(&signal.cards, false),
            _ => {}
        }
        // Double Bluff card lists describe actions, not cards sharing one
        // identity. Explicitly retract the provisional focus even though
        // this behavioral signal intentionally has no identity claim.
        if signal.kind == HGroupMoveKind::DoubleBluff && signal.cards.len() == 3 {
            self.facts
                .supersede_provisional_focus(signal.cards[2], signal.turn);
        } else if signal.identity.is_some()
            || (signal.kind == HGroupMoveKind::Bluff && signal.cards.len() >= 2)
        {
            // A Bluff supersedes the provisional Play claim on its focus even
            // when the observer cannot see the blind-played identity.
            self.facts.apply_identity_effect(&signal);
        }
        let duplicate = self
            .signals
            .at_turn(signal.turn, signal.kind)
            .any(|existing| {
                existing.actor == signal.actor
                    && existing.cards == signal.cards
                    // Each Permission to Discard signal excludes a
                    // different identity.
                    && (signal.kind != HGroupMoveKind::PermissionToDiscard
                        || existing.identity == signal.identity)
            });
        if !duplicate {
            self.signals.push(signal);
        }
    }

    pub(super) fn at_turn(
        &self,
        turn: u32,
        kind: HGroupMoveKind,
    ) -> impl Iterator<Item = &HGroupSignal> {
        self.signals.at_turn(turn, kind)
    }

    pub(super) fn has_any_at_turn(&self, turn: u32, kinds: &[HGroupMoveKind]) -> bool {
        kinds
            .iter()
            .any(|kind| self.signals.has_at_turn(turn, *kind))
    }
}

pub(super) struct ConventionReducer;

impl ConventionReducer {
    pub(super) fn apply(batch: EffectBatch, journal: &mut ConventionJournal) {
        journal.record(batch.signal);
    }
}

#[cfg(test)]
mod tests {
    use hanabi_core::{CardId, PlayerId};

    use super::*;
    use crate::h_group::HGroupMoveKind;

    #[test]
    fn reducer_is_idempotent_for_the_same_recognized_effect() {
        let signal = HGroupSignal {
            turn: 4,
            actor: PlayerId::new(0),
            target: None,
            kind: HGroupMoveKind::Priority,
            cards: vec![CardId::new(2)],
            identity: None,
        };
        let mut journal = ConventionJournal::default();
        journal.record(signal.clone());
        journal.record(signal);
        assert_eq!(journal.len(), 1);
        assert!(journal.facts().active_priority().contains(&CardId::new(2)));
    }
}
