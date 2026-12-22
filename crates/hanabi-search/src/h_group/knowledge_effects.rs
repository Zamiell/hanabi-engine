use std::sync::Arc;

use hanabi_core::{Card, CardId};

use super::{
    connection::PromiseId,
    model::{HGroupCardInference, HGroupIdentityStatus, HGroupPlayObligation},
    transition::{ConventionTransitionDelta, ConventionTransitionResult, FactChangeKind},
};
use crate::{IdentitySet, LogicalDeductions};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum KnowledgeSource {
    Clue(u32),
    Reinterpretation(u32),
    Promise { id: PromiseId, turn: u32 },
    ForcedPlay(u32),
    ImplicitSave(u32),
    CurrentFocus(u32),
    ReplayClosure(u32),
    StrategicChoice(u32),
}

impl KnowledgeSource {
    pub(super) const fn turn(self) -> u32 {
        match self {
            Self::Clue(turn)
            | Self::Reinterpretation(turn)
            | Self::Promise { turn, .. }
            | Self::ForcedPlay(turn)
            | Self::ImplicitSave(turn)
            | Self::CurrentFocus(turn)
            | Self::StrategicChoice(turn)
            | Self::ReplayClosure(turn) => turn,
        }
    }
}

/// Typed owner-relative epistemic effect. Convention recognition emits these;
/// owner projection only reduces them and contains no move-recognition rules.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CardKnowledgeEffect {
    RestrictDomain {
        card: CardId,
        allowed: IdentitySet,
        source: KnowledgeSource,
    },
    /// Explicit replacement is reserved for a Fix or retraction. Ordinary
    /// convention deductions must use `RestrictDomain`.
    ReplaceDomain {
        card: CardId,
        identities: IdentitySet,
        source: KnowledgeSource,
    },
    SetPromise {
        card: CardId,
        identity: Option<Card>,
        source: KnowledgeSource,
    },
    SetIdentityStatus {
        card: CardId,
        status: HGroupIdentityStatus,
        source: KnowledgeSource,
    },
    SetFact {
        card: CardId,
        fact: OwnerKnowledgeFact,
        change: FactChangeKind,
        source: KnowledgeSource,
    },
    SetPlayObligation {
        card: CardId,
        obligation: Option<HGroupPlayObligation>,
        source: KnowledgeSource,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum OwnerKnowledgeFact {
    /// Event-local annotation for the latest clue only.
    Focus,
    /// Persistent protection established by a Save interpretation.
    Save,
    /// Membership in a live deterministic Finesse chain.
    Finesse,
}

impl CardKnowledgeEffect {
    pub(super) const fn card(self) -> CardId {
        match self {
            Self::RestrictDomain { card, .. }
            | Self::ReplaceDomain { card, .. }
            | Self::SetPromise { card, .. }
            | Self::SetIdentityStatus { card, .. }
            | Self::SetFact { card, .. }
            | Self::SetPlayObligation { card, .. } => card,
        }
    }

    pub(super) const fn source(self) -> KnowledgeSource {
        match self {
            Self::RestrictDomain { source, .. }
            | Self::ReplaceDomain { source, .. }
            | Self::SetPromise { source, .. }
            | Self::SetIdentityStatus { source, .. }
            | Self::SetFact { source, .. }
            | Self::SetPlayObligation { source, .. } => source,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct ConventionKnowledge {
    effects: Arc<[CardKnowledgeEffect]>,
}

impl ConventionKnowledge {
    pub(super) fn new(effects: Vec<CardKnowledgeEffect>) -> Self {
        Self {
            effects: effects.into(),
        }
    }

    pub(super) fn effects(&self) -> &[CardKnowledgeEffect] {
        &self.effects
    }

    /// The effects on `card`, in program order, for explanation and
    /// validation. Projection deliberately consumes the ordered program;
    /// consumers that need provenance must not reverse-engineer it from the
    /// materialized card note.
    #[cfg(any(test, debug_assertions))]
    pub(super) fn effects_for(&self, card: CardId) -> impl Iterator<Item = &CardKnowledgeEffect> {
        self.effects
            .iter()
            .filter(move |effect| effect.card() == card)
    }

    pub(super) fn project(&self, deductions: &LogicalDeductions) -> Vec<HGroupCardInference> {
        let mut cards = initial_card_inferences(deductions);
        apply_knowledge_effects(&mut cards, &self.effects);
        cards
    }

    /// Partitions the canonical knowledge program by its causal event turn.
    /// The replay orchestrator delegates this operation instead of guessing a
    /// source for a final materialized card note.
    pub(super) fn attach_to_transitions(&self, transitions: &mut Vec<ConventionTransitionResult>) {
        for effect in self.effects.iter().copied() {
            let turn = effect.source().turn();
            if let Some(transition) = transitions
                .iter_mut()
                .find(|transition| transition.turn == turn)
            {
                transition.delta.knowledge_changes.push(effect);
            } else {
                transitions.push(ConventionTransitionResult {
                    turn,
                    proposals: Vec::new(),
                    delta: ConventionTransitionDelta {
                        card_changes: Vec::new(),
                        knowledge_changes: vec![effect],
                    },
                });
            }
        }
        transitions.sort_by_key(|transition| transition.turn);
    }
}

fn apply_knowledge_effects(cards: &mut [HGroupCardInference], effects: &[CardKnowledgeEffect]) {
    for effect in effects {
        let Some(card) = cards.iter_mut().find(|card| card.card == effect.card()) else {
            continue;
        };
        match *effect {
            CardKnowledgeEffect::RestrictDomain { allowed, .. } => {
                let narrowed = card.identities.intersection(allowed);
                if !narrowed.is_empty() {
                    card.identities = narrowed;
                }
            }
            CardKnowledgeEffect::ReplaceDomain { identities, .. } => {
                if !identities.is_empty() {
                    card.identities = identities;
                }
            }
            CardKnowledgeEffect::SetPromise { identity, .. } => {
                card.promised_identity = identity;
            }
            CardKnowledgeEffect::SetIdentityStatus { status, .. } => {
                card.identity_status = status;
            }
            CardKnowledgeEffect::SetFact { fact, change, .. } => {
                let active = change == FactChangeKind::Added;
                match fact {
                    OwnerKnowledgeFact::Focus => card.focused = active,
                    OwnerKnowledgeFact::Save => card.saved = active,
                    OwnerKnowledgeFact::Finesse => card.finessed = active,
                }
            }
            CardKnowledgeEffect::SetPlayObligation { obligation, .. } => {
                card.play_obligation = obligation;
            }
        }
    }
}

pub(super) fn initial_card_inferences(deductions: &LogicalDeductions) -> Vec<HGroupCardInference> {
    let view = deductions.view();
    view.hands[view.observer.index()]
        .iter()
        .filter_map(|card| {
            deductions
                .possible_identities(card.id)
                .map(|identities| HGroupCardInference {
                    card: card.id,
                    identities,
                    promised_identity: None,
                    identity_status: HGroupIdentityStatus::Settled,
                    focused: false,
                    saved: false,
                    finessed: false,
                    play_obligation: None,
                })
        })
        .collect()
}

/// Turns one completed semantic projection into a typed replay-owned program.
/// A non-subset is surfaced as `ReplaceDomain`, never hidden in a restriction.
pub(super) fn effects_between(
    before: HGroupCardInference,
    after: HGroupCardInference,
    source: KnowledgeSource,
) -> Vec<CardKnowledgeEffect> {
    let mut effects = Vec::new();
    if before.identities != after.identities {
        if after.identities.without(before.identities).is_empty() {
            effects.push(CardKnowledgeEffect::RestrictDomain {
                card: after.card,
                allowed: after.identities,
                source,
            });
        } else {
            effects.push(CardKnowledgeEffect::ReplaceDomain {
                card: after.card,
                identities: after.identities,
                source,
            });
        }
    }
    if before.promised_identity != after.promised_identity {
        effects.push(CardKnowledgeEffect::SetPromise {
            card: after.card,
            identity: after.promised_identity,
            source,
        });
    }
    if before.identity_status != after.identity_status {
        effects.push(CardKnowledgeEffect::SetIdentityStatus {
            card: after.card,
            status: after.identity_status,
            source,
        });
    }
    if before.focused != after.focused {
        effects.push(CardKnowledgeEffect::SetFact {
            card: after.card,
            fact: OwnerKnowledgeFact::Focus,
            change: fact_change(after.focused),
            source,
        });
    }
    if before.saved != after.saved {
        effects.push(CardKnowledgeEffect::SetFact {
            card: after.card,
            fact: OwnerKnowledgeFact::Save,
            change: fact_change(after.saved),
            source,
        });
    }
    if before.finessed != after.finessed {
        effects.push(CardKnowledgeEffect::SetFact {
            card: after.card,
            fact: OwnerKnowledgeFact::Finesse,
            change: fact_change(after.finessed),
            source,
        });
    }
    if before.play_obligation != after.play_obligation {
        effects.push(CardKnowledgeEffect::SetPlayObligation {
            card: after.card,
            obligation: after.play_obligation,
            source,
        });
    }
    effects
}

const fn fact_change(active: bool) -> FactChangeKind {
    if active {
        FactChangeKind::Added
    } else {
        FactChangeKind::Removed
    }
}

#[cfg(test)]
mod tests {
    use hanabi_core::{Card, CardId, Rank, Suit};

    use super::*;

    #[test]
    fn reducer_keeps_restrictions_distinct_from_promises() {
        let card_id = CardId::new(1);
        let mut card = HGroupCardInference {
            card: card_id,
            identities: IdentitySet::all(),
            promised_identity: None,
            identity_status: HGroupIdentityStatus::Settled,
            focused: false,
            saved: false,
            finessed: false,
            play_obligation: None,
        };
        let yellow_one = Card::new(Suit::Yellow, Rank::One);
        apply_knowledge_effects(
            core::slice::from_mut(&mut card),
            &[
                CardKnowledgeEffect::RestrictDomain {
                    card: card_id,
                    allowed: IdentitySet::singleton(yellow_one),
                    source: KnowledgeSource::ReplayClosure(0),
                },
                CardKnowledgeEffect::SetPromise {
                    card: card_id,
                    identity: Some(yellow_one),
                    source: KnowledgeSource::ReplayClosure(0),
                },
            ],
        );
        assert_eq!(card.identities, IdentitySet::singleton(yellow_one));
        assert_eq!(card.promised_identity, Some(yellow_one));
    }

    use crate::test_fixtures::{ALICE, deductions_for, p4v0s415_reviewed_branch, position};

    #[test]
    fn knowledge_transition_partition_preserves_effect_multiplicity() {
        // Data-structure invariant: an ordered program can repeat an effect
        // after intervening changes. Partition occurrences, not unique values.
        let state = position(p4v0s415_reviewed_branch(), 3);
        let d = deductions_for(&state, ALICE);
        let mut r = crate::h_group::replay_h_group(&d, crate::HGroupProfile::Max);
        let first = r.knowledge.effects()[0];
        let other = *r
            .knowledge
            .effects()
            .iter()
            .find(|effect| **effect != first)
            .unwrap();
        r.knowledge = ConventionKnowledge::new(vec![first, other, first]);
        for transition in &mut r.transitions {
            transition.delta.knowledge_changes.clear();
        }
        r.knowledge.attach_to_transitions(&mut r.transitions);
        assert_eq!(r.validate(), Ok(()));
        let index = r
            .transitions
            .iter()
            .position(|t| t.delta.knowledge_changes.contains(&first))
            .unwrap();
        r.transitions[index].delta.knowledge_changes.push(first);
        assert!(
            r.validate().is_err(),
            "an extra occurrence is not a partition"
        );
        r.transitions[index].delta.knowledge_changes.pop();
        r.transitions[index].delta.knowledge_changes.pop();
        assert!(
            r.validate().is_err(),
            "a missing occurrence is not a partition"
        );
    }
}
