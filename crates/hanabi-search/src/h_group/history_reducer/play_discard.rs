//! Plays and discards: the promises they fulfil, decline or disprove.
use super::{DiscardEvent, PlayEvent, ReplayEvent, ReplayReducer};
use crate::h_group::identity::is_trash_at;
use crate::h_group::{
    Card, CardId, CardSet, ClueConnectionStep, ClueInterpretationHypothesis, ConnectionObligation,
    ConnectionTransitionReason, DirectPlayDeclines, EffectSource, HGroupClueKind,
    HGroupConnectionKind, HGroupMoveKind, HGroupRuleId, IdentitySet, ObservedEvent,
    ObservedHistoryEntry, PlayerId, PromiseId, Rank, SubjectiveReplayRequest, chop,
    finesse_position_id, is_playable_at, public_layers, push_signal, record_declined_direct_plays,
    remove_card, rule_enabled, subjective_action_context_before, unique_in_order, was_clued_before,
};

impl ReplayReducer {
    /// A Bluff must be revealed by its target's immediate blind-play. If the
    /// target's next action is anything else, the Bluff reading was wrong:
    /// cancel its blind-play obligation and withdraw its identity claim.
    /// The card may still have that identity; nothing is excluded.
    /// <https://hanabi.github.io/level-11/#lie-principle>
    pub(super) fn withdraw_unrevealed_bluffs(&mut self, entry: &ObservedHistoryEntry) {
        let Some(actor) = entry.event.acting_player() else {
            return;
        };
        let played = match entry.event {
            ObservedEvent::Played { card, .. } => Some(card),
            _ => None,
        };
        let unrevealed = self
            .signals
            .facts()
            .identity_claims()
            .iter()
            .filter(|claim| {
                claim.source == HGroupMoveKind::Bluff
                    && claim.target == Some(actor)
                    && claim.turn < entry.turn
                    && played.is_none_or(|card| !claim.cards.contains(&card))
            })
            .map(|claim| (claim.actor, claim.cards.clone(), claim.identity))
            .collect::<Vec<_>>();
        for (giver, cards, identity) in unrevealed {
            self.pending_connections.cancel_where(
                entry.turn,
                ConnectionTransitionReason::Superseded,
                |connection| {
                    connection.actor == actor
                        && connection.expected == identity
                        && connection.cards.iter().all(|card| cards.contains(card))
                },
            );
            for card in &cards {
                if !self
                    .pending_connections
                    .iter()
                    .any(|connection| connection.cards.contains(card))
                {
                    self.cards
                        .already_playing
                        .retract_card(*card, ConnectionTransitionReason::Superseded);
                    if !self.cards.explicitly_clued.contains(card) {
                        self.cards
                            .invisibly_clued
                            .retract_card(*card, ConnectionTransitionReason::Superseded);
                    }
                }
            }
            push_signal(
                &mut self.signals,
                entry,
                giver,
                Some(actor),
                HGroupMoveKind::UnrevealedBluff,
                cards,
                Some(identity),
            );
        }
    }

    #[expect(clippy::too_many_lines)]
    pub(super) fn reduce_play(&mut self, frame: &ReplayEvent<'_>, event: PlayEvent) {
        let view = frame.view;
        let profile = frame.config.profile;
        let entry = frame.entry;
        let PlayEvent {
            player,
            card,
            identity,
            successful,
        } = &event;

        if rule_enabled(profile, HGroupRuleId::SpecialFinesses)
            && let Some(proof) = public_layers::demonstrated_hidden_layer(
                view,
                entry,
                &self.hands,
                &self.clues,
                &self.facts,
                &self.cards.explicitly_clued,
                &self.cards.forced_playable,
                &self.pending_connections,
                self.stack_heights,
            )
        {
            let clue = &mut self.clues[proof.clue_index];
            self.pending_connections.cancel_where(
                entry.turn,
                ConnectionTransitionReason::Superseded,
                |connection| connection.focus == clue.focus,
            );
            for old in clue
                .focus_identities
                .iter()
                .filter(|identity| *identity != proof.focus_identity)
            {
                push_signal(
                    &mut self.signals,
                    entry,
                    clue.giver,
                    Some(clue.target),
                    HGroupMoveKind::Retraction,
                    vec![clue.focus],
                    Some(old),
                );
            }
            clue.kind = HGroupClueKind::Play;
            clue.focus_identities = IdentitySet::singleton(proof.focus_identity);
            clue.play_identities = clue.focus_identities;
            clue.hypotheses = vec![ClueInterpretationHypothesis {
                focus_identity: proof.focus_identity,
                connection_steps: vec![ClueConnectionStep {
                    actor: proof.actor,
                    cards: proof.cards.clone(),
                    expected: proof.expected,
                    kind: HGroupConnectionKind::Finesse,
                }],
                required_fix: None,
                loaded: false,
            }];
            let promise = self.pending_connections.start(
                clue.turn,
                ConnectionObligation {
                    promise: PromiseId::UNASSIGNED,
                    actor: proof.actor,
                    cards: proof.cards.clone(),
                    expected: proof.expected,
                    focus_identity: proof.focus_identity,
                    kind: HGroupConnectionKind::Finesse,
                    focus: clue.focus,
                    step: 0,
                },
            );
            self.cards.invisibly_clued.extend_from(
                EffectSource::Promise(promise),
                proof
                    .cards
                    .iter()
                    .copied()
                    .filter(|candidate| candidate != card),
            );
            push_signal(
                &mut self.signals,
                entry,
                clue.giver,
                Some(clue.target),
                HGroupMoveKind::Context,
                vec![clue.focus],
                Some(proof.focus_identity),
            );
            push_signal(
                &mut self.signals,
                entry,
                clue.giver,
                Some(proof.actor),
                HGroupMoveKind::LayeredFinesse,
                proof.cards,
                Some(proof.expected),
            );
        }
        // A successful off-suit blind play can demonstrate that a
        // visible, later Finesse connector was only one branch of an
        // Ambiguous Layered Finesse. The player immediately after the
        // blind play must then test their own Finesse Position before
        // the visible connector acts. This refinement is necessarily
        // observer-relative: everyone else can see that hidden card
        // and scheduled it from the original clue, while the possible
        // blind player initially had to trust the later visible copy.
        //
        // Sources:
        // - https://hanabi.github.io/level-5/#the-layered-finesse
        // - https://hanabi.github.io/level-5/#the-ambiguous-finesse
        // A blind play straight after a clue from the player before answers
        // that clue (a Bluff or a Finesse of its own). It demonstrates
        // nothing about an older clue's connector (p4v0s2 #12: Bob's Bluffed
        // purple 4 must not put Cathy's red 3 Finesse on her own hand).
        let answered_clue = self.clues.last().filter(|clue| {
            clue.turn + 1 == entry.turn
                && clue.giver.next_player(self.hands.len()) == *player
                && clue.target != *player
        });
        let demonstrated_layer = (*successful
            && rule_enabled(profile, HGroupRuleId::SpecialFinesses)
            && player.next_player(self.hands.len()) == view.observer
            && !was_clued_before(view, entry.turn, *card)
            && !self
                .pending_connections
                .active_starting_with(*player, *card))
        .then(|| {
            self.pending_connections
                .active()
                .find(|connection| {
                    connection.kind == HGroupConnectionKind::Finesse
                        // Transfers share the scheduling kind, but are not
                        // ambiguous clue connections. An unrelated blind
                        // play cannot add a layer to an exact GD recipient.
                        && !connection.cards.iter().any(|card| {
                            self.signals
                                .facts()
                                .is_exact_transfer(*card, connection.expected)
                        })
                        && connection.actor != *player
                        && connection.actor != view.observer
                        && connection.actor == view.observer.next_player(self.hands.len())
                        && connection.expected != *identity
                        && answered_clue.is_none_or(|clue| clue.focus == connection.focus)
                })
                .cloned()
        })
        .flatten();
        if let Some(prior) = demonstrated_layer {
            let active_invisible = self.active_invisible();
            let mut gotten = self.cards.protected_with(&active_invisible);
            gotten.extend(self.cards.already_playing.iter().copied());
            if let Some(next_card) =
                finesse_position_id(&self.hands[view.observer.index()], &gotten, 0)
            {
                let promise = self.pending_connections.start(
                    entry.turn,
                    ConnectionObligation {
                        promise: PromiseId::UNASSIGNED,
                        actor: view.observer,
                        cards: vec![next_card],
                        expected: prior.expected,
                        focus_identity: prior.focus_identity,
                        kind: HGroupConnectionKind::Finesse,
                        focus: prior.focus,
                        step: prior.step,
                    },
                );
                if promise != PromiseId::UNASSIGNED {
                    self.cards
                        .invisibly_clued
                        .insert_from(EffectSource::Promise(promise), next_card);
                }
            }
        }
        let advance = self.pending_connections.advance_play(
            entry.turn,
            *player,
            *card,
            *identity,
            *successful,
        );
        self.pending_connections
            .prioritize_active_prompts(entry.turn, |connection, candidate| {
                self.cards.explicitly_clued.contains(&candidate)
                    && self.facts[candidate.index()].allows(connection.expected)
            });
        let failed_connections = advance.failed_focuses;
        let released_candidates = advance.released_candidates;
        for focus in failed_connections {
            self.cards.already_playing.remove(&focus);
            self.cards.forced_playable.remove(&focus);
            self.invalidated_focuses.insert(focus);
        }
        for released in released_candidates {
            self.release_invisible(released);
        }
        self.remove_from_hand(*player, *card);
        if *successful {
            self.stack_heights[identity.suit.index()] = identity.rank.number();
            if identity.rank == Rank::Five {
                self.historical_clue_tokens =
                    hanabi_core::refunded_clues(self.historical_clue_tokens);
            }
            let satisfied_elsewhere = self
                .pending_connections
                .iter()
                .filter(|connection| connection.expected == *identity)
                .flat_map(|connection| connection.cards.iter().copied())
                .collect::<CardSet>();
            let disproved_prompts = unique_in_order(
                self.pending_connections
                    .iter()
                    .filter(|connection| {
                        connection.expected == *identity
                            && connection.kind == HGroupConnectionKind::Prompt
                    })
                    .flat_map(|connection| connection.cards.iter().copied()),
            );
            if !disproved_prompts.is_empty() {
                push_signal(
                    &mut self.signals,
                    entry,
                    *player,
                    None,
                    HGroupMoveKind::Retraction,
                    disproved_prompts,
                    Some(*identity),
                );
            }
            self.pending_connections.cancel_where(
                entry.turn,
                ConnectionTransitionReason::IdentitySatisfiedElsewhere,
                |connection| connection.expected == *identity,
            );
            for satisfied in satisfied_elsewhere {
                self.cards.already_playing.remove(&satisfied);
                self.cards.forced_playable.remove(&satisfied);
                self.release_invisible(satisfied);
            }
        } else {
            self.public_removed[identity.index()] += 1;
        }
        self.must_clue.remove(player);
    }

    pub(super) fn reduce_discard(&mut self, frame: &mut ReplayEvent<'_>, event: DiscardEvent) {
        let view = frame.view;
        let profile = frame.config.profile;
        let perspective_depth = frame.config.perspective_depth;
        let entry_index = frame.entry_index;
        let entry = frame.entry;
        let action_is_settled = frame.action_is_settled;
        let DiscardEvent {
            player,
            card,
            identity,
        } = &event;

        let physically_clued = was_clued_before(view, entry.turn, *card);
        let needs_actor_projection = physically_clued
            || (perspective_depth.models_other_players() && *player != view.observer);
        let subjective = needs_actor_projection
            .then(|| {
                subjective_action_context_before(
                    SubjectiveReplayRequest {
                        source: view,
                        profile,
                        observer: *player,
                        history: &view.history[..entry_index],
                        hands: &self.hands,
                        facts: &self.facts,
                        deck_size: self.historical_deck_size,
                    },
                    *card,
                )
            })
            .flatten();
        if physically_clued {
            frame.outcome.actor_known_discard_identity =
                subjective.and_then(|context| context.known_identity);
        }
        if action_is_settled && !self.discard_now.contains(card) {
            self.decline_direct_plays(*player, entry.turn, Some(entry.turn));
        }
        // A discard declines every currently actionable blind-play
        // promise in the actor's hand. Keeping those one-turn
        // obligations alive made later clues appear unsafe because
        // the reducer still expected a Bluff/Finesse card that the
        // player had publicly declined several turns earlier.
        // Delayed connection steps are represented by the connection
        // graph rather than `forced_playable`, so clearing this set
        // does not erase a downstream obligation that is not due yet.
        for declined in &self.hands[player.index()] {
            self.cards.forced_playable.remove(declined);
        }
        let active_invisible = self.active_invisible();
        let gotten = self.cards.protected_with(&active_invisible);
        frame.outcome.actor_saw_normal_discard = chop(&self.hands[player.index()], &gotten)
            == Some(*card)
            || (perspective_depth.models_other_players()
                && *player != view.observer
                && subjective.and_then(|context| context.chop) == Some(*card));
        if chop(&self.hands[player.index()], &gotten) == Some(*card) {
            if self.early_game
                && frame.before.clue_tokens > 0
                && let Some(two) = self
                    .declined_two_save(frame, *player, &gotten)
                    .filter(|two| !self.unneeded_two_saves.contains(two))
            {
                self.unneeded_two_saves.push(two);
            }
            self.early_game = false;
        }
        // A clue that touched two copies of its focus still promises the
        // connectors after one copy is discarded: the other copy takes over
        // as the focus (p4v0s2 #41: Cathy's 4 touched both of Alice's green
        // 4s as a Finesse on Bob's green 3, and Alice discards one of them).
        let historical = &frame.historical;
        let surviving_copy = self
            .clues
            .iter()
            .rev()
            .find(|clue| clue.focus == *card)
            .and_then(|clue| {
                self.hands[player.index()].iter().copied().find(|other| {
                    other != card
                        && clue.touched.contains(other)
                        && self.facts[other.index()].allows(*identity)
                        && historical
                            .identity(*other)
                            .is_none_or(|seen| seen == *identity)
                })
            });
        self.pending_connections
            .discard(entry.turn, *player, *card, surviving_copy);
        self.remove_from_hand(*player, *card);
        self.public_removed[identity.index()] += 1;
        self.must_clue.remove(player);
        self.historical_clue_tokens = hanabi_core::refunded_clues(self.historical_clue_tokens);
    }

    /// A player who ends the Early Game by discarding saw nothing to clue.
    /// When the player directly before them has an unsaved, needed 2 on chop,
    /// that alone proves little: nobody is obliged to save the player who
    /// acts last before their own next turn, so the discarder may simply be
    /// leaving the 2 Save to the others. But when the very next player has a
    /// known playable card, leaving it to them would make them stop to save
    /// and lose tempo, so the discard instead shows the Visible Rule applies:
    /// the discarder sees the other copy of that 2 (user ruling, p4v0s3 #7
    /// forecast, 2026-12-13). Returns that 2 as the reader sees it; `None`
    /// when the reader holds the chop card.
    fn declined_two_save(
        &self,
        frame: &ReplayEvent<'_>,
        discarder: PlayerId,
        gotten: &CardSet,
    ) -> Option<Card> {
        let players = self.hands.len();
        let previous = discarder.previous_player(players).index();
        let next = discarder.next_player(players).index();
        if players < 3 {
            return None;
        }
        let identity = frame
            .historical
            .identity(chop(&self.hands[previous], gotten)?)?;
        if identity.rank != Rank::Two || is_trash_at(self.stack_heights, identity) {
            return None;
        }
        let next_has_known_play = self.hands[next].iter().any(|card| {
            let literal = crate::IdentitySet::from_facts(self.facts[card.index()]);
            let known = literal.single().or_else(|| {
                self.signals
                    .facts()
                    .known_identity_before(*card, frame.entry.turn)
            });
            known.is_some_and(|known| crate::h_group::is_playable_at(self.stack_heights, known))
        });
        next_has_known_play.then_some(identity)
    }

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
        record_declined_direct_plays(
            actor,
            temporary_from_turn,
            &self.hands,
            &self.clues,
            &self.cards.already_playing,
            &self.pending_connections,
            &mut DirectPlayDeclines {
                cards: &mut self.declined_direct_plays,
                turns: &mut self.declined_direct_play_turns,
                known_playable,
            },
        );
    }

    /// Takes a played or discarded card out of `player`'s hand and out of
    /// the promises that only a held card can carry.
    fn remove_from_hand(&mut self, player: PlayerId, card: CardId) {
        remove_card(&mut self.hands[player.index()], card);
        // A card that left the hand cannot still require a repair, nor
        // sustain a conditional repair of another card.
        self.required_fixes.remove_card(card);
        self.cards.invisibly_clued.remove(&card);
        self.cards.already_playing.remove(&card);
    }
}
