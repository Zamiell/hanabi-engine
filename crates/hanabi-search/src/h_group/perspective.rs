use std::{collections::HashMap, sync::OnceLock};

use hanabi_core::{
    Card, CardId, Clue, ClueFacts, GameStatus, ObservedCard, ObservedEvent, ObservedHistoryEntry,
    PlayerId, PlayerView, Rank,
};

use super::{
    interpretation::convention_card_inferences,
    model::{HGroupState, PerspectiveDepth},
    replay_memo::replay_h_group_inner,
};
use crate::{HGroupProfile, LogicalDeductions, information_set::HandAssignmentVisit};

/// Central observer projection used by all giver/recipient convention checks.
///
/// A projected visible identity remains unknown when it was hidden from the
/// source observer. Callers must treat that as nested uncertainty rather than
/// filling it from simulator truth.
pub(super) struct PerspectiveProjector<'a> {
    source: &'a PlayerView,
    profile: HGroupProfile,
    source_known_cards: OnceLock<SourceKnowledge>,
}

/// What the source's own reading says about its own hand.
struct SourceKnowledge {
    /// Cards every teammate is taken to see as this identity.
    known: HashMap<CardId, AssumedIdentity>,
    /// Unclued cards the source holds for a Finesse it reads on itself.
    own_finesses: Vec<OwnFinesse>,
    /// Clued cards whose reading still has several identities. Teammates
    /// see the face; the source cannot say which they see.
    ambiguous: Vec<(CardId, crate::IdentitySet)>,
}

/// A Finesse the source reads on its own unclued card. The face is a
/// promise, not a fact, so it is shown to a modelled teammate only when
/// that teammate would otherwise take the same Finesse on themselves.
#[derive(Clone)]
struct OwnFinesse {
    card: CardId,
    focus: CardId,
    assumed: AssumedIdentity,
}

#[derive(Clone)]
struct AssumedIdentity {
    identity: Card,
    /// Proven by the source's clues and card counting alone, or proven to
    /// be trash by them whichever face it has. Neither is an assumption a
    /// forecast depends on: no face of proven trash can change what is left
    /// to play (p4v0s1 #46: Alice's clued yellow 1 could also be yellow 3).
    literal: bool,
    dependencies: Vec<super::hypothesis::AssumptionDependency>,
}

/// A conditional reasoning input, deliberately not a `PlayerView`. The
/// deductions below describe the stated assumptions, not simulator truth.
pub(super) struct ConditionalObserverProjection {
    pub(super) deductions: LogicalDeductions,
    pub(super) replay: HGroupState,
    pub(super) assumptions: Vec<super::plan::PerspectiveAssumption>,
    /// The source's own clued cards this observer sees but the source
    /// cannot identify, with the identities the source still allows.
    pub(super) source_ambiguous: Vec<(CardId, crate::IdentitySet)>,
}

impl<'a> PerspectiveProjector<'a> {
    pub(super) const fn new(source: &'a PlayerView, profile: HGroupProfile) -> Self {
        Self {
            source,
            profile,
            source_known_cards: OnceLock::new(),
        }
    }

    pub(super) fn project(
        &self,
        observer: PlayerId,
        depth: PerspectiveDepth,
    ) -> Option<(LogicalDeductions, HGroupState)> {
        let projected = self.project_with_evidence(observer, depth)?;
        Some((projected.deductions, projected.replay))
    }

    /// The source's knowledge of its own hand, computed on first use.
    fn source_knowledge(&self) -> &SourceKnowledge {
        self.source_known_cards
            .get_or_init(|| self.inferred_source_cards())
    }

    /// Whether `observer`'s projection must model the source's own hidden
    /// hand from the source's reading of it.
    fn models_source(&self, observer: PlayerId, depth: PerspectiveDepth) -> bool {
        depth.models_other_players()
            && observer != self.source.observer
            && !self.source.hands[self.source.observer.index()]
                .iter()
                .all(|card| card.identity.is_some())
    }

    /// Whether any recorded clue touched the card.
    fn ever_clued(&self, card: CardId) -> bool {
        super::was_clued_before(self.source, u32::MAX, card)
    }

    fn inferred_source_cards(&self) -> SourceKnowledge {
        // Hypothesize what another player sees if our convention
        // promises are right. This map must not become observed truth.
        let mut source_observation = self.source.clone();
        for card in &mut source_observation.hands[self.source.observer.index()] {
            card.identity = None;
        }
        let Some(source_deductions) = LogicalDeductions::new(source_observation).ok() else {
            return SourceKnowledge {
                known: HashMap::new(),
                own_finesses: Vec::new(),
                ambiguous: Vec::new(),
            };
        };
        let source_replay = replay_h_group_inner(
            &source_deductions,
            self.profile,
            PerspectiveDepth::ObserverOnly,
            false,
        );
        let notes = convention_card_inferences(&source_deductions, &source_replay);
        let ambiguous: Vec<(CardId, crate::IdentitySet)> = notes
            .iter()
            .filter(|note| note.identities.len() > 1 && self.ever_clued(note.card))
            .map(|note| (note.card, note.identities))
            .collect();
        let mut known = notes
            .into_iter()
            .filter_map(|note| {
                if note.identities.len() != 1 {
                    return None;
                }
                let identity = note.identities.iter().next()?;
                let literal = source_deductions
                    .possible_identities(note.card)
                    .is_some_and(|domain| {
                        domain.len() == 1
                            || domain.iter().all(|face| {
                                !super::identity::is_eventually_useful(self.source, face)
                            })
                    });
                let dependencies = if literal {
                    Vec::new()
                } else {
                    super::hypothesis::identity_dependencies(self.source, &source_replay, note.card)
                };
                Some((
                    note.card,
                    AssumedIdentity {
                        identity,
                        literal,
                        dependencies,
                    },
                ))
            })
            .collect::<HashMap<_, _>>();
        let own_finesses =
            self.assume_own_connectors(&source_deductions, &source_replay, &mut known);
        let ambiguous = ambiguous
            .into_iter()
            .filter(|(card, _)| !known.contains_key(card))
            .collect();
        SourceKnowledge {
            known,
            own_finesses,
            ambiguous,
        }
    }

    /// The source's own pending connection names the clued card it will
    /// play for that identity, such as the leftmost clued 3 a Prompt
    /// selects, even when the card's note alone still has alternatives.
    /// Every teammate sees that face, so under the same hypothesis they
    /// see the connector rather than a blank card: such clued cards join
    /// `known`. Unclued Finesse slots are left to the notes: a forecast's
    /// blank draws can occupy them, so naming a slot is not evidence of its
    /// face. Those are returned as own Finesses instead.
    /// <https://hanabi.github.io/level-2/#the-prompt>
    fn assume_own_connectors(
        &self,
        source_deductions: &LogicalDeductions,
        source_replay: &HGroupState,
        known: &mut HashMap<CardId, AssumedIdentity>,
    ) -> Vec<OwnFinesse> {
        let own_hand = &self.source.hands[self.source.observer.index()];
        let mut own_finesses = Vec::new();
        for connection in source_replay.pending_connections.iter() {
            // A later step of a chain still names its card; it is merely
            // waiting for an earlier connector.
            if connection.actor != self.source.observer {
                continue;
            }
            let Some(&card) = connection.cards.first() else {
                continue;
            };
            let clued = self.ever_clued(card);
            if known.contains_key(&card)
                || own_hand.iter().all(|observed| observed.id != card)
                || known
                    .values()
                    .any(|assumed| assumed.identity == connection.expected)
                || !source_deductions
                    .possible_identities(card)
                    .is_some_and(|domain| domain.contains(connection.expected))
            {
                continue;
            }
            let assumed = AssumedIdentity {
                identity: connection.expected,
                literal: false,
                dependencies: super::hypothesis::identity_dependencies(
                    self.source,
                    source_replay,
                    card,
                ),
            };
            if clued {
                known.insert(card, assumed);
            } else if connection.kind == super::model::HGroupConnectionKind::Finesse
                && source_replay.pending_connections.is_active(connection)
                && source_replay
                    .pending_connections
                    .provenance(connection.promise)
                    .is_some_and(|origin| self.source_saw_every_other_hand_at(origin.created_turn))
            {
                own_finesses.push(OwnFinesse {
                    card,
                    focus: connection.focus,
                    assumed,
                });
            }
        }
        own_finesses
    }

    /// Whether the source could see every other player's card that was in
    /// a hand when the clue of `turn` was given. A source that is itself a
    /// model of a player has hidden cards in other hands; its reading that
    /// a Finesse is "on me" is then only a guess. Later blank draws cannot
    /// be that clue's connector and do not matter. Neither can the clue
    /// giver's own unseen cards: they do not know them, so a Finesse on
    /// them was never given (p4v0s415 branch #35: in Cathy's forecast of 4
    /// to Alice, Bob cannot see Cathy's hand, yet both connectors are his).
    fn source_saw_every_other_hand_at(&self, turn: u32) -> bool {
        let giver = self
            .source
            .history
            .iter()
            .find_map(|entry| match &entry.event {
                ObservedEvent::Clued { giver, .. } if entry.turn == turn => Some(giver.index()),
                _ => None,
            });
        self.source
            .hands
            .iter()
            .enumerate()
            .filter(|(player, _)| {
                *player != self.source.observer.index() && Some(*player) != giver
            })
            .flat_map(|(_, hand)| hand)
            .filter(|card| card.identity.is_none())
            .all(|card| {
                self.source.history.iter().any(|entry| {
                    entry.turn > turn
                        && matches!(entry.event, ObservedEvent::Drew { card: drawn, .. } if drawn == card.id)
                })
            })
    }

    /// The source sees every other hand, so a Finesse it reads on its own
    /// unclued card is on no one else. A modelled teammate cannot see the
    /// source's hand in the model and would take the same Finesse on their
    /// own hand, then misplay (p4v0s2 #8: Donald holds the promised red 3;
    /// his model of Bob played Bob's chop as red 3). Only in that case does
    /// the teammate see the promised face on the source's card.
    pub(super) fn project_with_evidence(
        &self,
        observer: PlayerId,
        depth: PerspectiveDepth,
    ) -> Option<ConditionalObserverProjection> {
        let first = self.project_given(observer, depth, &[])?;
        if !self.models_source(observer, depth) {
            return Some(first);
        }
        let misplaced = self
            .source_knowledge()
            .own_finesses
            .iter()
            .filter(|own| {
                !first.replay.pending_connections.iter().any(|connection| {
                    connection.actor == self.source.observer
                        && connection.focus == own.focus
                        && connection.expected == own.assumed.identity
                })
            })
            .cloned()
            .collect::<Vec<_>>();
        if misplaced.is_empty() {
            return Some(first);
        }
        self.project_given(observer, depth, &misplaced)
            .or(Some(first))
    }

    fn project_given(
        &self,
        observer: PlayerId,
        depth: PerspectiveDepth,
        own_finesses: &[OwnFinesse],
    ) -> Option<ConditionalObserverProjection> {
        let source_knowledge = self
            .models_source(observer, depth)
            .then(|| self.source_knowledge());
        let source_ambiguous =
            source_knowledge.map_or_else(Vec::new, |knowledge| knowledge.ambiguous.clone());
        let mut view = self.source.clone();
        let mut assumptions = Vec::new();
        reobserve(
            &mut view,
            observer,
            |card| {
                self.source.identity(card).or_else(|| {
                    let inferred = source_knowledge
                        .and_then(|knowledge| knowledge.known.get(&card))
                        .or_else(|| {
                            own_finesses
                                .iter()
                                .find(|own| own.card == card)
                                .map(|own| &own.assumed)
                        })?;
                    if inferred
                        .dependencies
                        .iter()
                        .any(|dependency| dependency.would_prove_itself(observer, self.source.turn))
                    {
                        return None;
                    }
                    let identity = inferred.identity;
                    if inferred.literal {
                        return Some(identity);
                    }
                    assumptions.push(super::plan::PerspectiveAssumption {
                        turn: self.source.turn,
                        source_observer: self.source.observer,
                        modeled_observer: observer,
                        card,
                        identity,
                        dependencies: inferred.dependencies.clone(),
                    });
                    Some(identity)
                })
            },
            |card| self.source.identity(card),
        );
        let deductions = LogicalDeductions::new(view).ok()?;
        // Preserve an actor's pre-existing reverse-finesse obligation when
        // projecting a later clue. Do not promote a newly imagined empathy
        // connection into an established promise while admitting that clue.
        let ordinary = replay_h_group_inner(&deductions, self.profile, depth, false);
        let replay = if observer == deductions.view().current_player
            && depth == PerspectiveDepth::NestedRecipients
            && !ordinary.pending_connections.actor_has_active(observer)
        {
            let resolved = super::replay_h_group_at_depth(&deductions, self.profile, depth);
            let established = resolved.pending_connections.active().any(|connection| {
                connection.actor == observer
                    && resolved
                        .pending_connections
                        .provenance(connection.promise)
                        .is_some_and(|origin| {
                            origin.created_turn.saturating_add(1) < deductions.view().turn
                        })
            });
            if established { resolved } else { ordinary }
        } else {
            ordinary
        };
        Some(ConditionalObserverProjection {
            deductions,
            replay,
            assumptions,
            source_ambiguous,
        })
    }

    /// Projects an owned fully resolved sampled world without cloning it a
    /// second time. Nested hand-world validation has already assigned every
    /// current hand identity consistently.
    pub(super) fn project_resolved_owned(
        mut view: PlayerView,
        profile: HGroupProfile,
        observer: PlayerId,
    ) -> Option<(LogicalDeductions, HGroupState)> {
        if view
            .hands
            .iter()
            .flatten()
            .any(|card| card.identity.is_none())
        {
            // Symbolic continuations deliberately represent hypothetical draws
            // as blank cards. A source-hand assignment resolves only the
            // source observer's hidden cards, so it cannot turn such a partial
            // continuation into the complete sampled world required here.
            return None;
        }
        let identities: [Option<Card>; hanabi_core::STANDARD_DECK_SIZE] =
            core::array::from_fn(|index| view.identity(CardId::new(index)));
        reobserve(
            &mut view,
            observer,
            |card| identities[card.index()],
            |card| identities[card.index()],
        );
        let deductions = LogicalDeductions::new(view).ok()?;
        let replay = replay_h_group_inner(
            &deductions,
            profile,
            PerspectiveDepth::NestedRecipients,
            false,
        );
        Some((deductions, replay))
    }

    /// Visits complete source-hand worlds for nested recipient reasoning.
    /// Assignments respect direct clues, visible copies, and joint copy counts.
    pub(super) fn visit_source_hand_worlds(
        &self,
        limit: usize,
        mut visitor: impl FnMut(&PlayerView) -> bool,
    ) -> Option<HandAssignmentVisit> {
        let deductions = LogicalDeductions::new(self.source.clone()).ok()?;
        Some(deductions.visit_hand_assignments(limit, |assignment| {
            let mut world = self.source.clone();
            for (card, identity) in assignment {
                if let Some(observed) = world.hands[self.source.observer.index()]
                    .iter_mut()
                    .find(|candidate| candidate.id == *card)
                {
                    observed.identity = Some(*identity);
                }
            }
            visitor(&world)
        }))
    }
}

/// Re-observes `view` as `observer`: their own hand and draws become
/// hidden, and every other hand card and draw shows the identity
/// `hand_identity` or `drawn_identity` gives it.
fn reobserve(
    view: &mut PlayerView,
    observer: PlayerId,
    mut hand_identity: impl FnMut(CardId) -> Option<Card>,
    drawn_identity: impl Fn(CardId) -> Option<Card>,
) {
    view.observer = observer;
    for (player, hand) in view.hands.iter_mut().enumerate() {
        for card in hand {
            card.identity = (player != observer.index())
                .then(|| hand_identity(card.id))
                .flatten();
        }
    }
    for entry in &mut view.history {
        if let ObservedEvent::Drew {
            player,
            card,
            identity,
        } = &mut entry.event
        {
            *identity = (*player != observer)
                .then(|| drawn_identity(*card))
                .flatten();
        }
    }
}

/// How a card leaves its owner's hand.
#[derive(Clone, Copy, Eq, PartialEq)]
enum CardOutcome {
    Play,
    Misplay,
    Discard,
}

/// Applies public hypothetical transitions without consulting simulator truth.
pub(super) struct ProspectiveTransition;

impl ProspectiveTransition {
    pub(super) fn clue(
        source: &PlayerView,
        target: PlayerId,
        clue: Clue,
        touched: &[CardId],
    ) -> PlayerView {
        Self::symbolic_clue_by(source, source.observer, target, clue, touched)
    }

    pub(super) fn clue_by(
        source: &PlayerView,
        giver: PlayerId,
        target: PlayerId,
        clue: Clue,
        touched: &[CardId],
    ) -> PlayerView {
        let untouched = source.hands[target.index()]
            .iter()
            .map(|card| card.id)
            .filter(|card| !touched.contains(card))
            .collect::<Vec<_>>();
        let mut after = source.clone();
        for card in &mut after.hands[target.index()] {
            if touched.contains(&card.id) {
                card.clues.add_positive_clue(clue);
            } else {
                card.clues.add_negative_clue(clue);
            }
        }
        after.history.push(ObservedHistoryEntry {
            turn: source.turn,
            event: ObservedEvent::Clued {
                giver,
                target,
                clue,
                touched: touched.to_vec(),
                untouched,
            },
        });
        after.clue_tokens = after.clue_tokens.saturating_sub(1);
        Self::finish_turn(source, &mut after, giver);
        after
    }

    /// Forecast only known touches. A blank draw provides neither positive nor
    /// negative clue information; the ordinary transition remains exhaustive.
    pub(super) fn symbolic_clue_by(
        source: &PlayerView,
        giver: PlayerId,
        target: PlayerId,
        clue: Clue,
        touched: &[CardId],
    ) -> PlayerView {
        let unresolved = source.hands[target.index()]
            .iter()
            .filter(|card| {
                if card.identity.is_some() {
                    return false;
                }
                let domain = crate::IdentitySet::from_facts(card.clues);
                domain.iter().any(|identity| clue.matches(identity))
                    && domain.iter().any(|identity| !clue.matches(identity))
            })
            .collect::<Vec<_>>();
        let mut after = Self::clue_by(source, giver, target, clue, touched);
        for prior in &unresolved {
            if let Some(card) = after.hands[target.index()]
                .iter_mut()
                .find(|card| card.id == prior.id)
            {
                card.clues = prior.clues;
            }
        }
        if let Some(ObservedHistoryEntry {
            event: ObservedEvent::Clued { untouched, .. },
            ..
        }) = after.history.last_mut()
        {
            untouched.retain(|card| !unresolved.iter().any(|prior| prior.id == *card));
        }
        after
    }

    /// Applies a successful play and the public shape of its subsequent draw.
    /// The new identity remains unknown because it was in the source observer's
    /// deck, but its stable card id and hand position are public after drawing.
    pub(super) fn successful_play(
        source: &PlayerView,
        player: PlayerId,
        card: CardId,
        identity: Card,
    ) -> PlayerView {
        Self::card_action(source, player, card, identity, CardOutcome::Play)
    }

    pub(super) fn discard(
        source: &PlayerView,
        player: PlayerId,
        card: CardId,
        identity: Card,
    ) -> PlayerView {
        Self::card_action(source, player, card, identity, CardOutcome::Discard)
    }

    pub(super) fn play(
        source: &PlayerView,
        player: PlayerId,
        card: CardId,
        identity: Card,
        successful: bool,
    ) -> PlayerView {
        let outcome = if successful {
            CardOutcome::Play
        } else {
            CardOutcome::Misplay
        };
        Self::card_action(source, player, card, identity, outcome)
    }

    fn card_action(
        source: &PlayerView,
        player: PlayerId,
        card: CardId,
        identity: Card,
        outcome: CardOutcome,
    ) -> PlayerView {
        let mut after = source.clone();
        let event = match outcome {
            CardOutcome::Play | CardOutcome::Misplay => ObservedEvent::Played {
                player,
                card,
                identity,
                successful: outcome == CardOutcome::Play,
            },
            CardOutcome::Discard => ObservedEvent::Discarded {
                player,
                card,
                identity,
            },
        };
        after.history.push(ObservedHistoryEntry {
            turn: source.turn,
            event,
        });
        after.hands[player.index()].retain(|candidate| candidate.id != card);
        match outcome {
            CardOutcome::Play => {
                after.play_stacks[identity.suit.index()].push((card, identity));
                if identity.rank == Rank::Five {
                    after.clue_tokens = hanabi_core::refunded_clues(after.clue_tokens);
                }
            }
            CardOutcome::Misplay => {
                after.discard_pile.push((card, identity));
                after.strikes = after.strikes.saturating_add(1);
            }
            CardOutcome::Discard => {
                after.discard_pile.push((card, identity));
                after.clue_tokens = hanabi_core::refunded_clues(after.clue_tokens);
            }
        }
        after.status = hanabi_core::status_after_play(
            after.play_stacks.iter().map(Vec::len).sum(),
            after.strikes,
        );
        if source.deck_size > 0 && after.status == GameStatus::InProgress {
            let drawn = CardId::new(hanabi_core::STANDARD_DECK_SIZE - source.deck_size);
            after.hands[player.index()].push(ObservedCard {
                id: drawn,
                identity: None,
                clues: ClueFacts::default(),
            });
            after.history.push(ObservedHistoryEntry {
                turn: source.turn,
                event: ObservedEvent::Drew {
                    player,
                    card: drawn,
                    identity: None,
                },
            });
            after.deck_size -= 1;
            if after.deck_size == 0 {
                after.final_turns_remaining = Some(after.player_count());
            }
        }
        Self::finish_turn(source, &mut after, player);
        after
    }

    fn finish_turn(source: &PlayerView, after: &mut PlayerView, actor: PlayerId) {
        (
            after.current_player,
            after.status,
            after.final_turns_remaining,
        ) = hanabi_core::finish_public_turn(
            actor,
            source.player_count(),
            after.status,
            source.final_turns_remaining,
            after.final_turns_remaining,
        );
        after.turn = source.turn.saturating_add(1);
    }
}

#[cfg(test)]
mod tests;
