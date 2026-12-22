//! Phases 2 and 3 of a clue: its focus, its Play or Save reading and the
//! connections that reading needs.

use hanabi_core::{Card, CardId, Clue, MAX_CLUE_TOKENS, PlayerId, Rank, Suit, record_clue_facts};

use super::{
    ClueEvent, ReplayEvent, ReplayReducer, clue_connections::PlayCommit, clue_fix::FixPhase,
};
use crate::{
    HGroupProfile, IdentitySet,
    h_group::{
        bluff::{
            BluffTargetKind, bluff_play_connects, bluff_target_kind_at, bluff_target_order_is_legal,
        },
        claims::claimed_identities_at_clue,
        connection::ConnectionTransitionReason,
        connection_planning::{
            ConnectionPlanningContext, CurrentClueTouches, PromptableBeforeClue,
        },
        hand::{chop, finesse_position_id, five_chop_moved_card, focus},
        identity::{is_delayed_at, is_playable_at, is_trash_at},
        interpretation,
        interpretation::{
            SnapshotContext, elimination_finesse_card, snapshot_good_touch_identities,
            snapshot_play_identities, snapshot_save_identities,
        },
        journal::push_signal,
        ledger::EffectSource,
        model::{
            CardSet, ClueConnectionStep, ClueInterpretationHypothesis, HGroupClueInterpretation,
            HGroupClueKind, HGroupConnectionKind,
        },
        move_kind::HGroupMoveKind,
        primary,
        primary::{ClueInterpretationPlan, PrimaryClueInputs},
        rules::{HGroupRuleId, rule_enabled},
        turn_context::HistoricalView,
        was_clued_before_with,
    },
};

impl ReplayReducer {
    #[expect(clippy::too_many_lines)]
    pub(super) fn reduce_clue(&mut self, frame: &mut ReplayEvent<'_>, event: ClueEvent<'_>) {
        let view = frame.view;
        let profile = frame.config.profile;
        let allow_blind_reverse_empathy = frame.config.allow_blind_reverse_empathy;
        let entry = frame.entry;
        let clue_tokens_before = frame.before.clue_tokens;
        let ClueEvent {
            giver,
            target,
            clue,
            touched,
            untouched,
        } = event;

        let Some(FixPhase {
            priority_load,
            is_required_fix,
            out_of_order_repairs,
        }) = self.settle_fix_before_clue(frame, event)
        else {
            return;
        };
        let historical = &frame.historical;
        let before = &frame.before;
        let active_invisible = self.active_invisible();
        let gotten = self.cards.protected_with(&active_invisible);
        let old_chop = chop(&self.hands[target.index()], &gotten);
        // Chop movement protects a card but does not give it a Good Touch
        // promise. Its first physical clue must create the same continuing
        // collateral promise as a first clue on any other unpromised card.
        // https://hanabi.github.io/level-6/#chop-moves--tempo-clues
        let newly_touched = touched
            .iter()
            .copied()
            .filter(|card| {
                !self.cards.explicitly_clued.contains(card) && !active_invisible.contains(card)
            })
            .collect::<Vec<_>>();
        let previously_promptable = self
            .cards
            .explicitly_clued
            .union(&active_invisible)
            .copied()
            .collect::<CardSet>();
        self.displace_giver_connections(giver, touched, historical, entry.turn);
        record_clue_facts(&mut self.facts, clue, touched, untouched);
        self.cards.explicitly_clued.extend(touched.iter().copied());
        if let Some(focus) = focus(&self.hands[target.index()], touched, old_chop, &gotten) {
            let focus_identity = historical.identity(focus);
            // Save meaning depends on the actual pre-clue chop, not
            // another card that could be a Positional Discard.
            // https://hanabi.github.io/level-1/#the-5-save
            let focus_was_chop = old_chop == Some(focus);
            let raw_focus_identities = self.identity_domain(historical, focus);
            // The Load Clue relocates the connector promised by Priority.
            // It does not introduce an unrelated delayed rank-clue branch.
            let raw_focus_identities = if priority_load.is_empty() {
                raw_focus_identities
            } else {
                raw_focus_identities.intersection(priority_load)
            };
            let mut focus_identities = raw_focus_identities;
            let mut claimed_identities = IdentitySet::default();
            if focus_identity.is_none() {
                // Good Touch lets a recipient eliminate identities
                // already promised on live cards elsewhere. Apply the
                // elimination to the whole focus domain, including
                // Save possibilities: a newly touched 2 beside an
                // existing saved Red 2 cannot itself be Red 2.
                claimed_identities = claimed_identities_at_clue(
                    focus,
                    &self.hands,
                    historical,
                    &self.facts,
                    self.signals.facts(),
                    &self.clues,
                    &gotten,
                    &self.pending_connections,
                );
                focus_identities = focus_identities.without(claimed_identities);
            }
            let active_connector_identity = self
                .pending_connections
                .active()
                .find(|connection| {
                    connection.actor == target
                        && connection.cards.first() == Some(&focus)
                        && clue.matches(connection.expected)
                })
                .map(|connection| connection.expected);
            let snapshot_context = SnapshotContext {
                profile,
                giver,
                target,
                focus,
                view,
                hands: &self.hands,
                facts: &self.facts,
                gotten: &previously_promptable,
                already_playing: &self.cards.already_playing,
                pending_connections: &self.pending_connections,
                convention_facts: self.signals.facts(),
                chop_moved: &self.cards.chop_moved,
                stack_heights: self.stack_heights,
                allow_blind_reverse_empathy,
            };
            let mut play_identities = active_connector_identity.map_or_else(
                || snapshot_play_identities(&snapshot_context, focus_identities, entry.turn),
                IdentitySet::singleton,
            );
            if focus_identity.is_none()
                && clue == Clue::Rank(Rank::Two)
                && !claimed_identities.is_empty()
            {
                // Good Touch rejects a duplicated direct play, but it
                // must not erase an independently valid delayed
                // connection before the recipient can retain that
                // branch in superposition. For example, a rank-2 clue
                // can still mean green 2 through a visible green-1
                // Reverse Finesse even when another touched card is
                // provisionally claimed as green 2. Candidate
                // validation decides whether the overall clue is a
                // useful duplication; rank-2 identity compilation must
                // first preserve every convention-readable branch.
                let delayed_claimed = raw_focus_identities
                    .intersection(claimed_identities)
                    .iter()
                    .filter(|identity| is_delayed_at(self.stack_heights, *identity))
                    .collect::<IdentitySet>();
                let delayed_claimed_plays =
                    snapshot_play_identities(&snapshot_context, delayed_claimed, entry.turn);
                focus_identities = focus_identities.union(delayed_claimed_plays);
                play_identities = play_identities.union(delayed_claimed_plays);
            }
            // Speculation reads this pre-clue convention snapshot. Pushing
            // the new Play signal may reactivate a previously fixed card,
            // and commit plans from the facts after that push; so commit
            // takes its Fix from the speculative hypothesis instead of
            // recomputing one, which would manufacture a loaded connection
            // and Fix that simulation never proposed.
            let convention_facts_before_clue = self.signals.facts().clone();
            let connection_context = ConnectionPlanningContext {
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
                promptable_before: PromptableBeforeClue(&previously_promptable),
                protected_before: &gotten,
                already_playing: &self.cards.already_playing,
                declined_direct_plays: self.declined_direct_plays.cards(),
                convention_facts: &convention_facts_before_clue,
                chop_moved: &self.cards.chop_moved,
                stack_heights: self.stack_heights,
                allow_blind_reverse_empathy,
            };
            let impossible_shorter_readings;
            (play_identities, impossible_shorter_readings) = self.longer_connection_readings(
                &connection_context,
                historical,
                focus_was_chop,
                focus_identities,
                play_identities,
            );
            let three_bluff_targets =
                self.three_bluff_targets(&connection_context, historical, focus_identities);
            let mut intermediate_bluff = !three_bluff_targets.is_empty();
            play_identities = play_identities.union(three_bluff_targets);
            let (interpretation_plan, low_score_number_five) = self.primary_reading(
                &connection_context,
                historical,
                focus_was_chop,
                focus_identities,
                play_identities,
                clue_tokens_before,
                is_required_fix,
            );
            let kind = interpretation_plan.kind;
            // An observer can recognize a visible Finesse prefix
            // without knowing the hidden continuation. Keep that
            // evidence separate from committed card identities.
            // https://hanabi.github.io/level-5/#the-ambiguous-finesse
            let unresolved_visible_prefix = if kind == HGroupClueKind::Unrecognized
                && interpretation_plan.suppression.is_none()
                && matches!(clue, Clue::Suit(_))
                && rule_enabled(profile, HGroupRuleId::BasicMoves)
            {
                self.visible_finesse_prefix(&connection_context, historical)
            } else {
                Vec::new()
            };
            play_identities = interpretation_plan.play_identities;
            let save_identities = interpretation_plan.save_identities;
            let target_already_loaded = self.pending_connections.actor_has_active(target);
            let direct_play = play_identities
                .iter()
                .filter(|identity| {
                    is_playable_at(self.stack_heights, *identity)
                        && !self.pending_connections.identity_is_queued(*identity)
                })
                .collect::<IdentitySet>();
            let mut connection_hypotheses = play_identities
                .iter()
                .map(|identity| {
                    connection_context.simulate(
                        identity,
                        &self.pending_connections,
                        &self.cards.invisibly_clued,
                    )
                })
                .collect::<Vec<_>>();
            // A rank-3 clue may superficially look like a Self 3
            // Bluff, but a complete two-card chain to the focus is a
            // Double Finesse instead. Bluff recognition is the
            // fallback only when the recipient cannot see that full
            // connecting line.
            // Sources:
            // - https://hanabi.github.io/level-2/#the-reverse-finesse
            // - https://hanabi.github.io/level-13/#the-3-bluff
            if intermediate_bluff
                && connection_hypotheses
                    .iter()
                    .any(|hypothesis| hypothesis.connection_steps.len() > 1)
            {
                intermediate_bluff = false;
            }
            for hypothesis in &connection_hypotheses {
                let Some(required) = hypothesis.required_fix else {
                    continue;
                };
                if focus_identity == Some(hypothesis.focus_identity) {
                    self.required_fixes.insert_unconditional(required);
                } else if focus_identity.is_none() {
                    self.required_fixes.insert_conditional(
                        entry.turn,
                        focus,
                        hypothesis.focus_identity,
                        required,
                    );
                }
            }
            // When the receiver reads the longer Double Finesse because every
            // copy of the shorter identity is visible, that shorter reading
            // is impossible: Alice sees both purple 4s at p4v0s1 #19, so her
            // purple card reads as purple 2 or purple 5 and the delayed
            // purple 5 connection is unique.
            if !impossible_shorter_readings.is_empty() {
                let possible = play_identities.without(impossible_shorter_readings);
                if !possible.is_empty() {
                    play_identities = possible;
                    connection_hypotheses
                        .retain(|hypothesis| play_identities.contains(hypothesis.focus_identity));
                }
            }
            let connection_identity = self.choose_connection_identity(
                profile,
                focus_identity,
                play_identities,
                &connection_hypotheses,
                target_already_loaded && !direct_play.is_empty(),
            );
            let focus_identities = if focus_was_chop {
                play_identities.union(save_identities)
            } else {
                play_identities
            };
            let new_non_focus = newly_touched
                .iter()
                .copied()
                .filter(|card| *card != focus)
                .collect::<Vec<_>>();
            let completing_suit = matches!(kind, HGroupClueKind::Play)
                .then(|| play_identities.single())
                .flatten()
                .filter(|identity| {
                    clue == Clue::Suit(identity.suit)
                        && identity.rank == Rank::Five
                        && is_playable_at(self.stack_heights, *identity)
                });
            let (non_focus_identities, non_focus_trash_identities) = self.non_focus_readings(
                &connection_context,
                historical,
                &new_non_focus,
                focus_identities,
                completing_suit.is_some(),
            );
            let current_clue = HGroupClueInterpretation {
                turn: entry.turn,
                giver,
                target,
                clue,
                touched: touched.to_vec(),
                stack_heights: self.stack_heights,
                focus,
                focus_was_chop,
                kind,
                focus_identities,
                play_identities,
                save_identities,
                new_non_focus,
                non_focus_identities,
                non_focus_trash_identities,
                // Prompt candidates need actual clue information.
                // A chop-moved card is protected for chop/layout
                // purposes, but remains an unknown card and cannot be
                // Prompted merely because it was moved.
                previously_gotten: previously_promptable.iter().copied().collect(),
                hypotheses: connection_hypotheses,
                unresolved_visible_prefix,
            };
            self.clues.push(current_clue.clone());
            let signal_kind = match kind {
                HGroupClueKind::Play | HGroupClueKind::PlayOrSave => Some(HGroupMoveKind::PlayClue),
                HGroupClueKind::Save(_) => Some(HGroupMoveKind::SaveClue),
                HGroupClueKind::Unrecognized => None,
            };
            if let Some(signal_kind) = signal_kind {
                let signal_identity = if signal_kind == HGroupMoveKind::PlayClue {
                    connection_identity.or(focus_identity)
                } else {
                    focus_identity
                };
                push_signal(
                    &mut self.signals,
                    entry,
                    giver,
                    Some(target),
                    signal_kind,
                    vec![focus],
                    signal_identity,
                );
            }
            if matches!(kind, HGroupClueKind::Play) && !low_score_number_five && !intermediate_bluff
            {
                self.commit_play_connections(
                    frame,
                    event,
                    &PlayCommit {
                        focus,
                        gotten: &gotten,
                        previously_promptable: &previously_promptable,
                        play_identities,
                        direct_play,
                        current_clue: &current_clue,
                        connection_identity,
                    },
                );
            }
            if is_required_fix {
                self.required_fixes.retain(|obligation| {
                    !obligation
                        .required
                        .is_fixed_by(giver, target, clue, touched)
                });
            }
        }
        for connection in out_of_order_repairs {
            self.pending_connections.cancel_where(
                entry.turn,
                ConnectionTransitionReason::Fixed,
                |old| old.focus == connection.focus && old.expected == connection.expected,
            );
            // The Fix disambiguates the original color clue. Its collateral
            // cannot keep the trash note derived from the rejected external
            // Finesse, and the original focus retains its Play promise.
            for prior in &mut self.clues {
                if prior.focus == connection.focus && prior.turn < entry.turn {
                    prior
                        .non_focus_trash_identities
                        .retain(|(card, _)| !connection.cards.contains(card));
                    for (card, identities) in &mut prior.non_focus_identities {
                        if connection.cards.contains(card) {
                            *identities = IdentitySet::singleton(connection.expected);
                        }
                    }
                }
            }
            push_signal(
                &mut self.signals,
                entry,
                giver,
                Some(target),
                HGroupMoveKind::PlayClue,
                vec![connection.focus],
                Some(connection.focus_identity),
            );
            push_signal(
                &mut self.signals,
                entry,
                giver,
                Some(target),
                HGroupMoveKind::Prompt,
                connection.cards.clone(),
                Some(connection.expected),
            );
            let focus = connection.focus;
            let promise = self.pending_connections.start(entry.turn, connection);
            self.cards
                .already_playing
                .insert_from(EffectSource::Promise(promise), focus);
        }
        self.historical_clue_tokens = self.historical_clue_tokens.saturating_sub(1);
    }

    /// A giver who clues a card they were themselves promised to play has
    /// handed that play to the recipient: their own pending connections for
    /// the touched identities are cancelled.
    fn displace_giver_connections(
        &mut self,
        giver: PlayerId,
        touched: &[CardId],
        historical: &HistoricalView<'_>,
        turn: u32,
    ) {
        let displaced_connections = self
            .pending_connections
            .iter()
            .filter(|connection| connection.actor == giver)
            .filter(|connection| {
                touched
                    .iter()
                    .any(|card| historical.identity(*card) == Some(connection.expected))
            })
            .flat_map(|connection| connection.cards.iter().copied())
            .collect::<CardSet>();
        if !displaced_connections.is_empty() {
            self.pending_connections.cancel_where(
                turn,
                ConnectionTransitionReason::DisplacedByClue,
                |connection| {
                    connection.actor == giver
                        && touched
                            .iter()
                            .any(|card| historical.identity(*card) == Some(connection.expected))
                },
            );
            for displaced in displaced_connections {
                self.cards.already_playing.remove(&displaced);
                self.release_invisible(displaced);
            }
        }
    }

    /// Phase 2 of a clue: add the focus identities that need a longer
    /// connection than the one-connector snapshot proves.
    ///
    /// Returns the widened Play identities and the shorter readings the
    /// receiver can rule out because they see every blind connector.
    #[expect(clippy::too_many_lines)]
    fn longer_connection_readings(
        &self,
        connection_context: &ConnectionPlanningContext<'_>,
        historical: &HistoricalView<'_>,
        focus_was_chop: bool,
        focus_identities: IdentitySet,
        mut play_identities: IdentitySet,
    ) -> (IdentitySet, IdentitySet) {
        let view = connection_context.view;
        let profile = connection_context.profile;
        let (giver, target, clue) = (
            &connection_context.giver,
            &connection_context.target,
            &connection_context.clue,
        );
        let focus = connection_context.focus;
        let convention_facts_before_clue = connection_context.convention_facts;
        let focus_identity = historical.identity(focus);
        let mut impossible_shorter_readings = IdentitySet::default();

        // The snapshot shortcut handles one missing connector.
        // An Elimination Finesse can also start a longer sequence:
        // prove that sequence with the same planner that will
        // materialize its obligations, not a special clue score.
        // https://hanabi.github.io/level-18/#the-elimination-finesse
        for identity in focus_identities.without(play_identities).iter() {
            let height = self.stack_heights[identity.suit.index()];
            if identity.rank.number() <= height + 2 {
                continue;
            }
            let elimination_claimed = rule_enabled(profile, HGroupRuleId::Elimination)
                && convention_facts_before_clue
                    .identity_claims()
                    .iter()
                    .any(|claim| {
                        claim.source == HGroupMoveKind::Elimination
                            && claim.identity.suit == identity.suit
                            && claim.identity.rank.number() > height
                            && claim.identity.rank.number() < identity.rank.number()
                    });
            // Level 2 Double/Triple Finesses (and Prompt + Finesse) need
            // two or more connectors that the one-connector snapshot
            // cannot account for. Prove them with the same planner.
            // https://hanabi.github.io/level-2/#the-double-finesse--triple-finesse--quadruple-finesse
            // A chop focus keeps its Save/Charm meanings; only an
            // off-chop Play Clue extends to a longer blind sequence.
            if !elimination_claimed
                && (focus_was_chop || !rule_enabled(profile, HGroupRuleId::BasicMoves))
            {
                continue;
            }
            let hypothesis = connection_context.simulate(
                identity,
                &self.pending_connections,
                &self.cards.invisibly_clued,
            );
            let complete = self.connection_complete(connection_context, identity, &hypothesis);
            // Visible connectors must match. The blind reactor,
            // however, learns their own connection from the clue:
            // requiring prior identity knowledge would prevent an
            // Elimination Finesse from ever reaching its owner.
            // Only accept the ordered Finesse slots selected by
            // the shared planner, with literal/count feasibility.
            let evidenced = hypothesis.connection_steps.iter().all(|step| {
                step.cards.last().is_some_and(|card| {
                    historical.identity(*card) == Some(step.expected)
                        || self.facts[card.index()].pins(step.expected)
                        || convention_facts_before_clue.known_identity(*card) == Some(step.expected)
                        || (step.actor == view.observer
                            && *giver != view.observer
                            && step.kind == HGroupConnectionKind::Finesse
                            && step.cards.iter().all(|candidate| {
                                self.facts[candidate.index()].allows(step.expected)
                            })
                            && historical.has_unseen_copy(step.expected, &self.hands))
                }) || (step.actor == view.observer
                    && *giver != view.observer
                    && step.kind == HGroupConnectionKind::Prompt
                    && step
                        .cards
                        .iter()
                        .any(|candidate| self.facts[candidate.index()].allows(step.expected)))
            });
            let uses_elimination = hypothesis.connection_steps.iter().any(|step| {
                rule_enabled(profile, HGroupRuleId::Elimination)
                    && elimination_finesse_card(
                        step.actor,
                        &self.hands[step.actor.index()],
                        focus,
                        step.expected,
                        convention_facts_before_clue,
                        &self.cards.chop_moved,
                        |card| self.facts[card.index()].allows(step.expected),
                    )
                    .is_some_and(|card| step.cards == [card])
            });
            let blind_steps = hypothesis
                .connection_steps
                .iter()
                .filter(|step| step.kind == HGroupConnectionKind::Finesse)
                .count();
            // The receiver cannot see the focus but can see every blind
            // connector of this longer chain on teammates' hands. When
            // every copy of the next-lower identity is also visible, the
            // shorter reading is impossible and this Double Finesse is
            // the receiver's reading (p4v0s1 #19: Alice sees both purple
            // 4s, so her purple card is purple 5, not purple 4). While a
            // lower copy is unseen, the receiver reads the shorter chain
            // and waits for the optional last step instead.
            // https://hanabi.github.io/level-2/#the-double-finesse--triple-finesse--quadruple-finesse
            let shorter = Rank::ALL
                .get(usize::from(identity.rank.number()).saturating_sub(2))
                .map(|rank| Card::new(identity.suit, *rank));
            let receiver_sees_every_blind_connector = focus_identity.is_none()
                && *target == view.observer
                && shorter.is_some_and(|shorter| !historical.has_unseen_copy(shorter, &self.hands))
                && hypothesis.connection_steps.iter().all(|step| {
                    step.actor != view.observer
                        && step
                            .cards
                            .iter()
                            .all(|card| historical.identity(*card) == Some(step.expected))
                });
            // An observer cannot complete a chain that mixes their own
            // hidden blind plays with another player's: they keep only
            // its visible prefix until the plays resolve it. A chain held
            // entirely in the observer's hand (or fully visible) is
            // complete. https://hanabi.github.io/level-5/#the-ambiguous-finesse
            let observer_blind = hypothesis.connection_steps.iter().any(|step| {
                step.actor == view.observer && step.kind == HGroupConnectionKind::Finesse
            });
            let self_contained = !observer_blind
                || hypothesis.connection_steps.iter().all(|step| {
                    step.actor == view.observer || step.kind != HGroupConnectionKind::Finesse
                });
            // Too many blind plays from the very next player instead
            // mean a 5 Color Ejection (two or more on a 5) or a 4 Charm
            // (three or more on a 4). Prompts do not count.
            // https://hanabi.github.io/level-16/#the-5-color-ejection-5ce
            // https://hanabi.github.io/level-23/#the-4-charm
            let reactor = giver.next_player(self.hands.len());
            let reactor_blind_steps = hypothesis
                .connection_steps
                .iter()
                .filter(|step| step.actor == reactor && step.kind == HGroupConnectionKind::Finesse)
                .count();
            let ejects = match identity.rank {
                Rank::Five => matches!(clue, Clue::Suit(_)) && reactor_blind_steps >= 2,
                Rank::Four => reactor_blind_steps >= 3,
                _ => false,
            };
            if complete
                && evidenced
                && (uses_elimination
                    || (!elimination_claimed
                        && (focus_identity == Some(identity)
                            || receiver_sees_every_blind_connector)
                        && blind_steps >= 2
                        && !ejects
                        && self_contained))
            {
                play_identities.insert(identity);
                if receiver_sees_every_blind_connector
                    && focus_identity != Some(identity)
                    && let Some(shorter) = shorter
                {
                    impossible_shorter_readings.insert(shorter);
                }
            }
        }
        (play_identities, impossible_shorter_readings)
    }

    /// Whether every connector between the stack and `identity` is already
    /// queued, accounted for before the clue, or a step of `plan`.
    fn connection_complete(
        &self,
        context: &ConnectionPlanningContext<'_>,
        identity: Card,
        plan: &ClueInterpretationHypothesis,
    ) -> bool {
        identity
            .connectors(self.stack_heights[identity.suit.index()])
            .all(|expected| {
                self.pending_connections.identity_is_queued(expected)
                    || interpretation::snapshot_accounted(
                        expected,
                        context.focus,
                        context.view,
                        &self.hands,
                        &self.facts,
                        context.promptable_before.0,
                    )
                    || plan
                        .connection_steps
                        .iter()
                        .any(|step| step.expected == expected)
            })
    }

    /// The single identity whose connection this clue commits, if any: the
    /// visible focus, a unique play identity, a unique delayed identity, or
    /// the best loaded line.
    fn choose_connection_identity(
        &self,
        profile: HGroupProfile,
        focus_identity: Option<Card>,
        play_identities: IdentitySet,
        connection_hypotheses: &[ClueInterpretationHypothesis],
        direct_play_to_loaded_target: bool,
    ) -> Option<Card> {
        let inferred_connection_identity = focus_identity
            .or_else(|| play_identities.single())
            .or_else(|| {
                // The recipient can initially have both a direct
                // and a delayed identity in their note. Preserve a
                // unique delayed interpretation so intervening
                // blind plays can demonstrate and resolve it.
                let delayed = play_identities
                    .iter()
                    .filter(|identity| is_delayed_at(self.stack_heights, *identity))
                    .collect::<IdentitySet>();
                delayed.single()
            })
            .or_else(|| {
                // A loaded clue can leave the recipient with
                // several delayed identities. Prefer a clean line
                // over one that first requires a Fix, then compare
                // full executable line lengths, including playable
                // layers before a connector. Rank alone cannot
                // distinguish a plain Purple-2 Finesse from a
                // Red-2 Clandestine Finesse through Purple 1.
                rule_enabled(profile, HGroupRuleId::Extras)
                    .then(|| {
                        connection_hypotheses
                            .iter()
                            .filter(|hypothesis| hypothesis.loaded)
                            .max_by_key(|hypothesis| {
                                let identity = hypothesis.focus_identity;
                                let base = identity
                                    .rank
                                    .number()
                                    .saturating_sub(self.stack_heights[identity.suit.index()]);
                                let layers = hypothesis
                                    .connection_steps
                                    .iter()
                                    .map(|connection| connection.cards.len().saturating_sub(1))
                                    .sum::<usize>();
                                (
                                    hypothesis.required_fix.is_none(),
                                    usize::from(base) + layers,
                                    core::cmp::Reverse(identity.index()),
                                )
                            })
                            .map(|hypothesis| hypothesis.focus_identity)
                    })
                    .flatten()
            });
        if focus_identity.is_none()
            && direct_play_to_loaded_target
            && !inferred_connection_identity.is_some_and(|identity| {
                connection_hypotheses.iter().any(|hypothesis| {
                    hypothesis.focus_identity == identity
                        && hypothesis.loaded
                        && hypothesis.required_fix.is_some()
                })
            })
        {
            // A new direct Play Clue to a loaded player gives them
            // another explicit play. It does not manufacture a
            // second speculative finesse from delayed identities
            // that happen to match the same rank/color clue.
            None
        } else {
            inferred_connection_identity
        }
    }

    /// What the newly touched cards other than the focus may be under Good
    /// Touch, and which of them the clue marks as known trash.
    /// <https://hanabi.github.io/level-1/#good-touch-principle>
    #[expect(clippy::type_complexity)]
    fn non_focus_readings(
        &self,
        context: &ConnectionPlanningContext<'_>,
        historical: &HistoricalView<'_>,
        new_non_focus: &[CardId],
        focus_identities: IdentitySet,
        completes_suit: bool,
    ) -> (Vec<(CardId, IdentitySet)>, Vec<(CardId, IdentitySet)>) {
        let view = context.view;
        let previously_promptable = context.promptable_before.0;
        let non_focus_identities = new_non_focus
            .iter()
            .copied()
            .map(|card| {
                let direct = self.identity_domain(historical, card);
                let good_touch = snapshot_good_touch_identities(
                    card,
                    direct,
                    view,
                    &self.hands,
                    previously_promptable,
                    self.stack_heights,
                    self.public_removed,
                );
                // Good Touch forbids an actual duplicate, but an
                // ambiguous focus does not claim every identity in
                // its domain. For a two-card rank-1 clue, the
                // non-focus card is still safe as the first play;
                // subtracting the focus's entire mask erased that
                // promise. Larger duplicate-rank clues retain
                // focused-play semantics: representing all their
                // pairwise distinctness requires correlated belief
                // branches rather than independent card masks.
                let claimed_focus = if focus_identities.len() == 1 || new_non_focus.len() != 1 {
                    focus_identities
                } else {
                    IdentitySet::default()
                };
                let good_touch = good_touch.without(claimed_focus);
                (card, good_touch)
            })
            .collect::<Vec<_>>();
        let non_focus_trash_identities = non_focus_identities
            .iter()
            .filter_map(|(card, good_touch)| {
                let direct = self.identity_domain(historical, *card);
                let trash = if completes_suit {
                    direct.without(focus_identities).without(*good_touch)
                } else if good_touch.is_empty() {
                    // Every useful identity is already accounted for
                    // (including the exact focus). Collateral can be
                    // known trash, including identities secured in other hands,
                    // not an impossible Good-Touch promise
                    // that falls back to the full literal domain.
                    // https://hanabi.github.io/level-1/#good-touch-principle
                    let useful = snapshot_good_touch_identities(
                        *card,
                        direct,
                        view,
                        &self.hands,
                        previously_promptable,
                        self.stack_heights,
                        self.public_removed,
                    );
                    direct.without(useful)
                } else {
                    IdentitySet::default()
                };
                (!trash.is_empty()).then_some((*card, trash))
            })
            .collect();
        (non_focus_identities, non_focus_trash_identities)
    }

    /// The focus identities a 3 clue could be Bluffing with: none unless the
    /// next player's Finesse Position holds a card that would play without
    /// connecting to the clue.
    /// <https://hanabi.github.io/level-13/#the-3-bluff>
    fn three_bluff_targets(
        &self,
        context: &ConnectionPlanningContext<'_>,
        historical: &HistoricalView<'_>,
        focus_identities: IdentitySet,
    ) -> IdentitySet {
        let clue = context.clue;
        if !rule_enabled(context.profile, HGroupRuleId::IntermediateBluffs)
            || clue != Clue::Rank(Rank::Three)
            || focus_identities
                .iter()
                .any(|identity| is_playable_at(self.stack_heights, identity))
        {
            return IdentitySet::default();
        }
        let actor = context.giver.next_player(self.hands.len());
        let bluff_card =
            finesse_position_id(&self.hands[actor.index()], context.protected_before, 0);
        let bluff_is_credible = bluff_card.is_some_and(|card| {
            historical
                .identity(card)
                .map_or(actor == context.view.observer, |identity| {
                    is_playable_at(self.stack_heights, identity)
                        && !bluff_play_connects(clue, identity)
                })
        });
        if !bluff_target_order_is_legal(clue, actor, context.target) || !bluff_is_credible {
            return IdentitySet::default();
        }
        focus_identities
            .iter()
            .filter(|identity| {
                bluff_target_kind_at(self.stack_heights, clue, *identity)
                    == Some(BluffTargetKind::Three)
            })
            .collect::<IdentitySet>()
    }

    /// Level 9 changes where a Save may be given, not what
    /// needs saving. Resolve secured identities from this
    /// event's information, never from later draws/reveals.
    /// <https://hanabi.github.io/level-9/#the-8-clue-save-8cs>
    fn eight_clue_save_identities(
        &self,
        context: &ConnectionPlanningContext<'_>,
        historical: &HistoricalView<'_>,
        focus_identities: IdentitySet,
    ) -> IdentitySet {
        let focus = context.focus;
        let gotten = context.protected_before;
        focus_identities
            .iter()
            .filter(|identity| {
                !is_trash_at(self.stack_heights, *identity)
                    && !gotten.iter().copied().any(|other| {
                        if other == focus {
                            return false;
                        }
                        historical.identity(other) == Some(*identity)
                            || primary::protected_identity_from_clues(
                                other,
                                context.facts_before[other.index()],
                                self.stack_heights,
                                self.clues.iter(),
                            ) == Some(*identity)
                    })
            })
            .collect::<IdentitySet>()
    }

    /// Reconfirming an existing play is a Burn/Fill-In, not a fresh Play or
    /// Tempo promise. Preserve the older promise.
    /// <https://hanabi.github.io/level-6/#the-tempo-clue>
    fn reclues_only_existing_plays(&self, context: &ConnectionPlanningContext<'_>) -> bool {
        let touched = context.touches.0;
        let previously_promptable = context.promptable_before.0;
        let convention_facts_before_clue = context.convention_facts;
        touched.iter().all(|card| {
            previously_promptable.contains(card)
                && (self.cards.already_playing.contains(card)
                    || primary::prior_play_is_ready(
                        *card,
                        context.facts_before[card.index()],
                        self.stack_heights,
                        self.clues.iter(),
                    )
                    || convention_facts_before_clue
                        .known_identity(*card)
                        .is_some_and(|identity| is_playable_at(self.stack_heights, identity)))
        })
    }

    /// Chooses the clue's primary reading (Play, Save, or neither) from the
    /// focus's possible identities, after the stalls and other readings that
    /// suppress it. Also reports a Low Score Phase number 5.
    #[expect(clippy::too_many_arguments)]
    fn primary_reading(
        &self,
        context: &ConnectionPlanningContext<'_>,
        historical: &HistoricalView<'_>,
        focus_was_chop: bool,
        focus_identities: IdentitySet,
        play_identities: IdentitySet,
        clue_tokens_before: u8,
        is_required_fix: bool,
    ) -> (ClueInterpretationPlan, bool) {
        let profile = context.profile;
        let view = context.view;
        let turn = context.turn;
        let (giver, target, clue) = (&context.giver, &context.target, &context.clue);
        let touched = context.touches.0;
        let focus = context.focus;
        let gotten = context.protected_before;
        let eight_clue_save_position = rule_enabled(profile, HGroupRuleId::Stalling)
            && !self.early_game
            && clue_tokens_before == MAX_CLUE_TOKENS
            && !gotten.contains(&focus)
            && self.hands[target.index()].last() != Some(&focus);
        let eight_save_identities = if eight_clue_save_position {
            self.eight_clue_save_identities(context, historical, focus_identities)
        } else {
            IdentitySet::default()
        };
        let eight_clue_save = !eight_save_identities.is_empty();
        let save_identities = snapshot_save_identities(
            if eight_clue_save_position {
                eight_save_identities
            } else {
                focus_identities
            },
            *clue,
            *giver,
            focus,
            focus_was_chop,
            eight_clue_save,
            view,
            &self.hands,
            gotten,
            self.stack_heights,
            self.public_removed,
        );
        let score = self
            .stack_heights
            .iter()
            .map(|height| usize::from(*height))
            .sum::<usize>();
        let low_score_number_five = rule_enabled(profile, HGroupRuleId::FiveTech)
                    && *clue == Clue::Rank(Rank::Five)
                    // Level 19 turns off Play Clues, not ordinary 5 Saves.
                    // https://hanabi.github.io/level-19/#no-play-clues-with-a-number-5-clue-in-the-low-score-phase
                    && save_identities.is_empty()
                    && score < 2 * Suit::ALL.len();
        let early_five_stall = rule_enabled(profile, HGroupRuleId::BasicMoves)
            && self.early_game
            && *clue == Clue::Rank(Rank::Five)
            && !focus_was_chop;
        let eight_clue_five_stall = rule_enabled(profile, HGroupRuleId::Stalling)
                    && !self.early_game
                    && clue_tokens_before == MAX_CLUE_TOKENS
                    && *clue == Clue::Rank(Rank::Five)
                    && !focus_was_chop
                    && !eight_clue_save
                    // Eight tokens allow a last-resort Stall; they do
                    // not erase a valid Play Clue on an off-chop five.
                    // https://hanabi.github.io/level-9/#5-stalls-are-a-last-resort
                    && play_identities.is_empty();
        let five_chop_move = rule_enabled(profile, HGroupRuleId::ChopMoves)
            && *clue == Clue::Rank(Rank::Five)
            && !early_five_stall
            && !eight_clue_five_stall
            && five_chop_moved_card(&self.hands[target.index()], touched, gotten).is_some();
        let no_information_reclue = touched
            .iter()
            .all(|card| was_clued_before_with(view, turn, *card, *clue));
        let already_playing_reclue = self.reclues_only_existing_plays(context);
        let interpretation_plan = ClueInterpretationPlan::resolve(PrimaryClueInputs {
            clue: *clue,
            play_identities,
            save_identities,
            stack_heights: self.stack_heights,
            eight_clue_save,
            suppressions: [
                is_required_fix.then_some(primary::PrimarySuppression::Fix),
                five_chop_move.then_some(primary::PrimarySuppression::FiveChopMove),
                low_score_number_five.then_some(primary::PrimarySuppression::LowScoreFive),
                early_five_stall.then_some(primary::PrimarySuppression::EarlyFiveStall),
                eight_clue_five_stall.then_some(primary::PrimarySuppression::EightClueFiveStall),
                no_information_reclue.then_some(primary::PrimarySuppression::NoInformationReclue),
                already_playing_reclue.then_some(primary::PrimarySuppression::AlreadyPlayingReclue),
            ],
        });
        debug_assert_eq!(
            interpretation_plan.suppression.is_some(),
            matches!(interpretation_plan.kind, HGroupClueKind::Unrecognized)
                && (is_required_fix
                    || five_chop_move
                    || low_score_number_five
                    || early_five_stall
                    || eight_clue_five_stall
                    || no_information_reclue
                    || already_playing_reclue)
        );
        (interpretation_plan, low_score_number_five)
    }

    /// An observer can recognize a visible Finesse prefix without knowing the
    /// hidden continuation. Returns the visible Finesse steps of a complete,
    /// feasible line to the focus, kept apart from committed identities.
    /// <https://hanabi.github.io/level-5/#the-ambiguous-finesse>
    fn visible_finesse_prefix(
        &self,
        connection_context: &ConnectionPlanningContext<'_>,
        historical: &HistoricalView<'_>,
    ) -> Vec<ClueConnectionStep> {
        let view = connection_context.view;
        let focus = connection_context.focus;
        historical
            .identity(focus)
            .and_then(|identity| {
                let height = self.stack_heights[identity.suit.index()];
                if identity.rank.number() <= height + 2 {
                    return None;
                }
                let context = ConnectionPlanningContext {
                    allow_blind_reverse_empathy: true,
                    ..*connection_context
                };
                let plan = context.simulate(
                    identity,
                    &self.pending_connections,
                    &self.cards.invisibly_clued,
                );
                let complete = self.connection_complete(&context, identity, &plan);
                let feasible = plan.connection_steps.iter().all(|step| {
                    step.cards.last().is_some_and(|card| {
                        historical.identity(*card) == Some(step.expected)
                            || (step.actor == view.observer
                                && step.cards.iter().all(|candidate| {
                                    self.facts[candidate.index()].allows(step.expected)
                                })
                                && historical.has_unseen_copy(step.expected, &self.hands))
                    })
                });
                (complete && feasible && plan.required_fix.is_none()).then(|| {
                    plan.connection_steps
                        .into_iter()
                        .take_while(|step| {
                            step.kind == HGroupConnectionKind::Finesse
                                && step.cards.last().is_some_and(|card| {
                                    historical.identity(*card) == Some(step.expected)
                                })
                        })
                        .collect::<Vec<_>>()
                })
            })
            .unwrap_or_default()
    }
}
