//! Phase 4 of a clue: committing a Play reading's connection graph, now
//! or once later evidence settles it.

use hanabi_core::{Card, CardId, Clue, ObservedHistoryEntry, PlayerView};

use super::{ClueEvent, ReplayEvent, ReplayReducer};
use crate::{
    IdentitySet,
    h_group::{
        bluff::bluff_play_connects,
        connection::{ConnectionObligation, PromiseId},
        connection_planning::{
            ConnectionPlanningContext, CurrentClueTouches, PromptableBeforeClue,
        },
        hand::finesse_position_id,
        identity::is_trash_at,
        journal::{ConventionJournal, push_signal},
        ledger::{EffectSource, reconcile_connection_fact_lifecycles},
        model::{
            CardSet, ClueConnectionStep, HGroupClueInterpretation, HGroupClueKind,
            HGroupConnectionKind,
        },
        move_kind::HGroupMoveKind,
        rules::{HGroupRuleId, rule_enabled},
        turn_context::HistoricalView,
    },
};

/// The Play reading selected for a clue, handed to the commit phase.
#[derive(Clone, Copy)]
pub(super) struct PlayCommit<'a> {
    pub(super) focus: CardId,
    pub(super) gotten: &'a CardSet,
    pub(super) previously_promptable: &'a CardSet,
    pub(super) play_identities: IdentitySet,
    pub(super) direct_play: IdentitySet,
    pub(super) current_clue: &'a HGroupClueInterpretation,
    pub(super) connection_identity: Option<Card>,
}

/// Level 2: a receiver who cannot see the focus but sees the next connector
/// on the last blind actor's Finesse Position keeps the Double Finesse open
/// ("she sees that when the clue happened, there was a red 2 next to the
/// red 1. Thus, Cathy discards, giving Bob a chance to blind-play the red
/// 2"). Returns that optional last step.
/// <https://hanabi.github.io/level-2/#the-double-finesse--triple-finesse--quadruple-finesse>
#[expect(clippy::too_many_arguments)]
fn double_finesse_extension(
    reading: Card,
    clue: Clue,
    focus: CardId,
    chain: &[ConnectionObligation],
    hands: &[Vec<CardId>],
    gotten: &CardSet,
    already_playing: &CardSet,
    historical: &HistoricalView<'_>,
    focus_facts: hanabi_core::ClueFacts,
) -> Option<ConnectionObligation> {
    let last_blind = chain
        .iter()
        .filter(|step| step.focus == focus && step.kind == HGroupConnectionKind::Finesse)
        .max_by_key(|step| step.step)?;
    let extended = reading.successor()?;
    if !clue.matches(extended) || !focus_facts.allows(extended) {
        return None;
    }
    let mut excluded = gotten.clone();
    excluded.extend(already_playing.iter().copied());
    for step in chain {
        excluded.extend(step.cards.iter().copied());
    }
    let next = finesse_position_id(&hands[last_blind.actor.index()], &excluded, 0)?;
    (historical.identity(next) == Some(reading)).then(|| ConnectionObligation {
        promise: PromiseId::UNASSIGNED,
        actor: last_blind.actor,
        cards: vec![next],
        expected: reading,
        focus_identity: extended,
        kind: HGroupConnectionKind::Finesse,
        focus,
        step: chain
            .iter()
            .filter(|step| step.focus == focus)
            .map(|step| step.step)
            .max()
            .unwrap_or(0)
            + 1,
    })
}

/// The receiver's optional Double Finesse step was blind-played: the focus is
/// the higher identity, not the fallback.
pub(super) fn frame_reread_double_finesse(
    signals: &mut ConventionJournal,
    clues: &mut [HGroupClueInterpretation],
    entry: &ObservedHistoryEntry,
    extension: crate::h_group::connection::DoubleFinesseExtension,
) {
    let Some(clue) = clues
        .iter_mut()
        .rev()
        .find(|clue| clue.focus == extension.focus)
    else {
        return;
    };
    push_signal(
        signals,
        entry,
        clue.giver,
        Some(clue.target),
        HGroupMoveKind::Retraction,
        vec![extension.focus],
        Some(extension.fallback),
    );
    push_signal(
        signals,
        entry,
        clue.giver,
        Some(clue.target),
        HGroupMoveKind::PlayClue,
        vec![extension.focus],
        Some(extension.extended),
    );
    clue.focus_identities = IdentitySet::singleton(extension.extended);
    clue.play_identities = clue.focus_identities;
    let extended = clue
        .hypotheses
        .iter()
        .find(|hypothesis| hypothesis.focus_identity == extension.extended)
        .cloned()
        .or_else(|| {
            let mut longer = clue
                .hypotheses
                .iter()
                .find(|hypothesis| hypothesis.focus_identity == extension.fallback)?
                .clone();
            longer.focus_identity = extension.extended;
            longer.connection_steps.push(ClueConnectionStep {
                actor: extension.actor,
                cards: vec![extension.card],
                expected: extension.fallback,
                kind: HGroupConnectionKind::Finesse,
            });
            Some(longer)
        });
    clue.hypotheses = extended.into_iter().collect();
}

impl ReplayReducer {
    /// Phase 4 of a clue: commit the chosen Play reading's connections.
    #[expect(clippy::too_many_lines)]
    pub(super) fn commit_play_connections(
        &mut self,
        frame: &ReplayEvent<'_>,
        event: ClueEvent<'_>,
        chosen: &PlayCommit<'_>,
    ) {
        let PlayCommit {
            focus,
            gotten,
            previously_promptable,
            play_identities,
            direct_play,
            current_clue,
            connection_identity,
        } = *chosen;
        let focus_identity = frame.historical.identity(focus);
        let event_connection_transition_start = frame.event_connection_transition_start;
        let view = frame.view;
        let profile = frame.config.profile;
        let allow_blind_reverse_empathy = frame.config.allow_blind_reverse_empathy;
        let entry = frame.entry;
        let historical = &frame.historical;
        let before = &frame.before;
        let ClueEvent {
            giver,
            target,
            clue,
            touched,
            ..
        } = event;

        let previous_connections = self.pending_connections.iter().cloned().collect::<Vec<_>>();
        let committed_plan = ConnectionPlanningContext {
            profile,
            view,
            turn: entry.turn,
            giver,
            target,
            focus,
            clue,
            touches: CurrentClueTouches(touched),
            hands: &self.hands,
            facts: &self.facts,
            facts_before: &before.facts,
            clues: &self.clues,
            promptable_before: PromptableBeforeClue(previously_promptable),
            protected_before: gotten,
            already_playing: &self.cards.already_playing,
            declined_direct_plays: self.declined_direct_plays.cards(),
            convention_facts: self.signals.facts(),
            chop_moved: &self.cards.chop_moved,
            stack_heights: self.stack_heights,
            allow_blind_reverse_empathy,
        };
        let new_connections = committed_plan.commit(
            connection_identity,
            &mut self.pending_connections,
            &mut self.cards.invisibly_clued,
        );
        // Anyone who cannot see the focus (the receiver, or a
        // modeled player who shares that blindness) waits for the
        // optional last blind play before settling the reading.
        if focus_identity.is_none()
            && let Some(reading) = connection_identity
            && let Some(extension) = double_finesse_extension(
                reading,
                clue,
                focus,
                &new_connections,
                &self.hands,
                gotten,
                &self.cards.already_playing,
                historical,
                self.facts[focus.index()],
            )
        {
            // The optional step's card is reserved like any
            // other blind connector until its actor declines it.
            if let Some(card) = self
                .pending_connections
                .start_double_finesse_extension(entry.turn, extension, reading)
            {
                self.cards.invisibly_clued.insert(card);
            }
        }
        // The hypothesis is the canonical speculative result.
        // Commit materializes its connection graph, but must
        // not independently invent a repair obligation after
        // clue-state mutations have occurred.
        let scheduled_fix = connection_identity.and_then(|identity| {
            current_clue
                .hypotheses
                .iter()
                .find(|hypothesis| hypothesis.focus_identity == identity)
                .and_then(|hypothesis| hypothesis.required_fix)
        });
        if let (Some(required), Some(identity)) = (scheduled_fix, connection_identity) {
            if focus_identity.is_some() {
                self.required_fixes.insert_unconditional(required);
            } else {
                self.required_fixes
                    .insert_conditional(entry.turn, focus, identity, required);
            }
        }
        reconcile_connection_fact_lifecycles(
            &self.pending_connections,
            event_connection_transition_start,
            &mut self.cards.invisibly_clued,
            &mut self.cards.already_playing,
            &mut self.cards.forced_playable,
        );
        for connection in &new_connections {
            let elimination_finesse = self.signals.facts().identity_claims().iter().any(|claim| {
                claim.source == HGroupMoveKind::Elimination
                    && claim.target == Some(connection.actor)
                    && claim.identity == connection.expected
                    && connection
                        .cards
                        .first()
                        .is_some_and(|card| claim.cards.contains(card))
            });
            push_signal(
                &mut self.signals,
                entry,
                giver,
                Some(connection.actor),
                if elimination_finesse {
                    HGroupMoveKind::EliminationFinesse
                } else if connection.kind == HGroupConnectionKind::Finesse
                    && connection.cards.len() > 1
                {
                    HGroupMoveKind::LayeredFinesse
                } else {
                    match connection.kind {
                        HGroupConnectionKind::Prompt => HGroupMoveKind::Prompt,
                        HGroupConnectionKind::Finesse => HGroupMoveKind::Finesse,
                    }
                },
                connection.cards.clone(),
                Some(connection.expected),
            );

            let player_count = self.hands.len();
            let target_distance = giver.seat_distance(target, player_count);
            let actor_distance = giver.seat_distance(connection.actor, player_count);
            if connection.kind == HGroupConnectionKind::Finesse && actor_distance > target_distance
            {
                // The executable graph is also the source of
                // the named Level-2 interpretation. Deriving
                // Reverse Finesse independently from the
                // focus identity failed whenever that identity
                // was hidden from the recipient.
                // Source: https://hanabi.github.io/level-2/#the-reverse-finesse
                push_signal(
                    &mut self.signals,
                    entry,
                    giver,
                    Some(connection.actor),
                    HGroupMoveKind::ReverseFinesse,
                    connection.cards.clone(),
                    Some(connection.expected),
                );
            }

            // The ordered graph is the executable mechanism,
            // but preserve the exact Level-5 name as an audit
            // signal. This keeps Hidden, Clandestine, Queued,
            // and Ambiguous Finesses distinguishable without
            // giving each one a second transition system.
            // Sources:
            // - https://hanabi.github.io/level-5/#the-hidden-finesse
            // - https://hanabi.github.io/level-5/#the-clandestine-finesse
            // - https://hanabi.github.io/level-5/#the-queued-finesse
            // - https://hanabi.github.io/level-5/#the-ambiguous-finesse
            if rule_enabled(profile, HGroupRuleId::SpecialFinesses)
                && connection.kind == HGroupConnectionKind::Finesse
            {
                let was_queued = previous_connections
                    .iter()
                    .any(|prior| prior.actor == connection.actor);
                let matching_finesse_positions = self
                    .hands
                    .iter()
                    .enumerate()
                    .filter(|(player, _)| *player != target.index())
                    .filter_map(|(player, hand)| {
                        finesse_position_id(hand, previously_promptable, 0)
                            .filter(|card| historical.identity(*card) == Some(connection.expected))
                            .map(|_| player)
                    })
                    .count();
                let first_actual = connection
                    .cards
                    .first()
                    .and_then(|card| historical.identity(*card));
                let exact = if was_queued {
                    Some(HGroupMoveKind::QueuedFinesse)
                } else if matching_finesse_positions > 1 {
                    Some(HGroupMoveKind::AmbiguousFinesse)
                } else if connection.cards.len() > 1
                    && first_actual.is_some_and(|identity| bluff_play_connects(clue, identity))
                {
                    Some(HGroupMoveKind::ClandestineFinesse)
                } else if connection.cards.len() > 1 {
                    Some(HGroupMoveKind::LayeredFinesse)
                } else if new_connections.iter().any(|other| {
                    // Hidden only when the Prompted card is not the
                    // promised card: it plays as something else and
                    // the Finesse follows. A correct Prompt beside a
                    // Finesse is the Level-2 Prompt + Finesse.
                    // https://hanabi.github.io/level-5/#the-hidden-finesse
                    other.actor == connection.actor
                        && other.kind == HGroupConnectionKind::Prompt
                        && other
                            .cards
                            .first()
                            .and_then(|card| historical.identity(*card))
                            .is_some_and(|identity| identity != other.expected)
                }) {
                    Some(HGroupMoveKind::HiddenFinesse)
                } else {
                    None
                };
                if let Some(exact) = exact {
                    push_signal(
                        &mut self.signals,
                        entry,
                        giver,
                        Some(connection.actor),
                        exact,
                        connection.cards.clone(),
                        Some(connection.expected),
                    );
                }
            }
        }
        // A Play interpretation is an executable promise only
        // when the focus can play now or the shared connection
        // graph contains the Prompt/Finesse path that makes it
        // playable later. Merely finding a delayed identity
        // mask is not enough; treating it as a persistent play
        // manufactured phantom obligations from otherwise
        // unresolved clues.
        if (!play_identities.is_empty() && direct_play == play_identities)
            || !new_connections.is_empty()
        {
            if new_connections.is_empty() {
                self.cards
                    .already_playing
                    .insert_from(EffectSource::Event(entry.turn), focus);
            } else {
                for connection in &new_connections {
                    self.cards
                        .already_playing
                        .insert_from(EffectSource::Promise(connection.promise), focus);
                }
            }
        }
    }

    /// Commits the connection graph of a Play clue once later public
    /// evidence leaves only one of its original hypotheses.
    ///
    /// A recipient who cannot see their own focus records one hypothesis per
    /// possible identity. Later blind plays, negative clue information and
    /// completed stacks remove hypotheses, so the remaining delayed meaning
    /// is as binding as if it had been unique when the clue was given. Its
    /// unplayed connectors (including finessed cards the recipient can see
    /// in a teammate's hand) are then reserved for this clue, like every
    /// other observer already reserved them.
    ///
    /// User ruling, p4v0s415 #12: Bob's #7 red clue to Donald could be red 1
    /// to red 4 for Donald. Alice's red 1 and Cathy's red 2 played, and Bob's
    /// #11 3 clue gave the red card negative 3, so it is red 4 and Cathy's
    /// red 3 is finessed for it.
    ///
    /// Sources:
    /// - <https://hanabi.github.io/level-2/#the-finesse>
    /// - <https://hanabi.github.io/level-5/#the-layered-finesse>
    pub(super) fn commit_settled_clue_hypotheses(&mut self, view: &PlayerView, turn: u32) {
        for clue in &self.clues {
            let focus = clue.focus;
            if clue.kind != HGroupClueKind::Play
                || clue.hypotheses.len() < 2
                || !self.hands.iter().any(|hand| hand.contains(&focus))
                || self
                    .pending_connections
                    .transitions()
                    .iter()
                    .any(|transition| transition.focus == focus)
            {
                continue;
            }
            let stacks = self.stack_heights;
            let unplayed = |identity: Card| !is_trash_at(stacks, identity);
            // Only public facts eliminate a hypothesis: negative clue
            // information, or its identity already being played (Good
            // Touch). A connector card leaving its hand is not proof,
            // because a Finesse Position moves with the hand.
            let mut live = clue.hypotheses.iter().filter(|hypothesis| {
                self.facts[focus.index()].allows(hypothesis.focus_identity)
                    && unplayed(hypothesis.focus_identity)
            });
            let (Some(settled), None) = (live.next(), live.next()) else {
                continue;
            };
            let settled = settled.clone();
            // Commit only connectors the observer can see. A hidden step's
            // clue-time card is a positional guess that later draws,
            // plays and discards may have invalidated.
            let Some(remaining) = settled
                .connection_steps
                .iter()
                .enumerate()
                .filter(|(_, step)| unplayed(step.expected))
                .map(|(step_index, step)| {
                    let hand = &self.hands[step.actor.index()];
                    let card = step.cards.iter().chain(hand).copied().find(|card| {
                        hand.contains(card) && view.identity(*card) == Some(step.expected)
                    })?;
                    Some((step_index, step, card))
                })
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            if remaining.is_empty() {
                continue;
            }
            for (step_index, step, card) in remaining {
                let cards = vec![card];
                let promise = self.pending_connections.start(
                    turn,
                    ConnectionObligation {
                        promise: PromiseId::UNASSIGNED,
                        actor: step.actor,
                        cards: cards.clone(),
                        expected: step.expected,
                        focus_identity: settled.focus_identity,
                        kind: step.kind,
                        focus,
                        step: u8::try_from(step_index).unwrap_or(u8::MAX),
                    },
                );
                if step.kind == HGroupConnectionKind::Finesse {
                    self.cards
                        .invisibly_clued
                        .extend_from(EffectSource::Promise(promise), cards);
                }
                self.cards
                    .already_playing
                    .insert_from(EffectSource::Promise(promise), focus);
            }
        }
    }
}
