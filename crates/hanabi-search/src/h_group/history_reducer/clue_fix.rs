//! Phase 1 of a clue: stalls that add only literal information, and
//! required Fixes with the promises they repair.

use hanabi_core::{
    Card, CardId, Clue, MAX_CLUE_TOKENS, ObservedEvent, ObservedHistoryEntry, PlayerId, PlayerView,
    Rank, last_action,
};

use super::{ClueEvent, ReplayEvent, ReplayReducer};
use crate::{
    IdentitySet,
    h_group::{
        connection::{ConnectionObligation, PromiseId},
        hand::chop,
        identity::{is_playable_at, is_trash_at},
        interpretation::{HistoricalHands, loaded_plan},
        journal::push_signal,
        ledger::EffectSource,
        model::{
            CardSet, HGroupClueInterpretation, HGroupClueKind, HGroupConnectionKind,
            unique_in_order,
        },
        move_kind::HGroupMoveKind,
        prospective::{SubjectiveReplayRequest, subjective_action_context_before},
        rules::{HGroupRuleId, rule_enabled},
        turn_context::HistoricalView,
        was_clued_before_with,
    },
};

/// What the Fix phase of a clue hands to the interpretation phase.
pub(super) struct FixPhase {
    pub(super) priority_load: IdentitySet,
    pub(super) is_required_fix: bool,
    pub(super) out_of_order_repairs: Vec<ConnectionObligation>,
}

impl ReplayReducer {
    /// Phase 1 of a clue: retract superseded promises and decide whether the
    /// clue is a required Fix, repairing the promises it fixes. `None` when
    /// the clue is fully handled here (a fully clued endgame stall).
    #[expect(clippy::too_many_lines)]
    pub(super) fn settle_fix_before_clue(
        &mut self,
        frame: &mut ReplayEvent<'_>,
        event: ClueEvent<'_>,
    ) -> Option<FixPhase> {
        let view = frame.view;
        let profile = frame.config.profile;
        let entry = frame.entry;
        let historical = &frame.historical;
        let ClueEvent {
            giver,
            target,
            clue,
            touched,
            ..
        } = event;

        let priority_load = if rule_enabled(profile, HGroupRuleId::Priority) {
            self.retract_loaded_priority(entry)
        } else {
            IdentitySet::default()
        };

        if rule_enabled(profile, HGroupRuleId::Stalling)
            && self.required_fixes.is_empty()
            && crate::h_group::primary::fully_clued_endgame(
                self.stack_heights,
                self.historical_deck_size,
                self.hands.len(),
                self.hands.iter().flatten().map(|card| {
                    let identities = self.identity_domain(historical, *card);
                    let identities = if historical.identity(*card).is_none() {
                        identities
                            .iter()
                            .filter(|identity| historical.has_unseen_copy(*identity, &self.hands))
                            .collect::<IdentitySet>()
                    } else {
                        identities
                    };
                    let identities = if self.cards.explicitly_clued.contains(card)
                        && historical.identity(*card).is_none()
                        && identities.len() != 1
                        // Refining an entirely played domain cannot cover
                        // any missing rank in fully_clued_endgame. Avoid
                        // recursively rebuilding owner knowledge for it.
                        && identities.iter().any(|identity| {
                            !is_trash_at(self.stack_heights, identity)
                        }) {
                        subjective_action_context_before(
                            SubjectiveReplayRequest {
                                source: view,
                                profile,
                                observer: view.observer,
                                history: &view.history[..frame.entry_index],
                                hands: &self.hands,
                                facts: &self.facts,
                                deck_size: self.historical_deck_size,
                            },
                            *card,
                        )
                        .and_then(|context| context.known_identity)
                        .map_or(identities, IdentitySet::singleton)
                    } else {
                        identities
                    };
                    (self.cards.explicitly_clued.contains(card), identities)
                }),
            )
        {
            // Preserve literal information, but do not manufacture a new
            // convention promise after the team's remaining plays are clued.
            self.record_literal_clue(frame, event, &[HGroupMoveKind::Burn]);
            return None;
        }

        if let Some(stall) = (rule_enabled(profile, HGroupRuleId::Stalling)
            && self.required_fixes.is_empty())
        .then(|| self.stalling_situation_stall(frame, event))
        .flatten()
        {
            // A player in a stalling situation with no better clue to give
            // is stalling. The
            // clue adds its literal information only; it is not a Play Clue
            // and starts no Prompt or Finesse.
            // https://hanabi.github.io/level-9/#the-fill-in-clue
            self.record_literal_clue(frame, event, &[stall, HGroupMoveKind::Stall]);
            return None;
        }

        for card in touched {
            self.declined_direct_plays.retouch(*card);
        }
        let promised_card_fix = self.pending_connections.active().any(|connection| {
            connection.actor == target
                && !clue.matches(connection.expected)
                && connection
                    .cards
                    .first()
                    .is_some_and(|card| touched.contains(card))
        });
        let signaled_card_fix = touched.iter().any(|card| {
            !self.signals.facts().fixed_cards().contains(card)
                && self
                    .signals
                    .facts()
                    .identity_claims()
                    .iter()
                    .rev()
                    .any(|claim| {
                        // Historical claims are explanations, not live promises.
                        // An unrelated new layer can include the same physical
                        // card without reviving a cancelled older identity.
                        let live = self.pending_connections.active().any(|connection| {
                            connection.actor == target
                                && connection.cards.first() == Some(card)
                                && connection.expected == claim.identity
                        }) || self.cards.invisibly_clued.sources(*card).iter().any(
                            |source| {
                                matches!(source,
                            EffectSource::Event(turn) | EffectSource::Rule { turn, .. }
                                if *turn == claim.turn)
                            },
                        );
                        live && claim.turn < entry.turn
                            && claim.target == Some(target)
                            && claim.cards.first() == Some(card)
                            && !clue.matches(claim.identity)
                            && matches!(
                                claim.source,
                                HGroupMoveKind::Finesse
                                    | HGroupMoveKind::ReverseFinesse
                                    | HGroupMoveKind::SelfFinesse
                                    | HGroupMoveKind::LayeredFinesse
                                    | HGroupMoveKind::ClandestineFinesse
                                    | HGroupMoveKind::QueuedFinesse
                                    | HGroupMoveKind::AmbiguousFinesse
                            )
                    })
        });
        let pre_clue_active_invisible = self.active_invisible();
        let pre_clue_gotten = self.cards.protected_with(&pre_clue_active_invisible);
        let hypothetical_connection_fix = self.clues.iter().rev().any(|prior| {
            if !self.pending_connections.actor_had_pending_before(
                prior.target,
                prior.turn,
                prior.focus,
            ) {
                return false;
            }
            prior.play_identities.iter().any(|identity| {
                let first_connector = Card::new(
                    identity.suit,
                    Rank::from_number(prior.stack_heights[identity.suit.index()] + 1)
                        .expect("a played identity's stack is below 5"),
                );
                if matches!(prior.clue, Clue::Rank(_))
                    && !self
                        .pending_connections
                        .identity_was_demonstrated_after(first_connector, prior.turn)
                {
                    // A rank clue's delayed branch is not established
                    // merely by being structurally possible. A later
                    // clue fixes that branch only after its first
                    // connector publicly demonstrates it. Loaded color
                    // clues retain the immediate lie-component Fix
                    // exception.
                    return false;
                }
                loaded_plan(
                    view,
                    Some(HistoricalHands {
                        hands: &self.hands,
                        facts: &self.facts,
                        view: &HistoricalView::new(view, prior.turn),
                    }),
                    prior.giver,
                    prior.target,
                    prior.focus,
                    identity,
                    &pre_clue_gotten,
                    &self.cards.already_playing,
                    &self.pending_connections,
                    self.stack_heights,
                )
                .and_then(|plan| plan.required_fix)
                .is_some_and(|required| required.is_fixed_by(giver, target, clue, touched))
            })
        });
        let out_of_order_repairs = if rule_enabled(profile, HGroupRuleId::OutOfOrderPlay) {
            self.out_of_order_repairs(view, entry, giver, target, clue, touched)
        } else {
            Vec::new()
        };
        let is_required_fix = self.observed_hidden_prefix_fix(frame, event)
            || !out_of_order_repairs.is_empty()
            || promised_card_fix
            || signaled_card_fix
            || hypothetical_connection_fix
            || self.required_fixes.iter().any(|obligation| {
                let required = obligation.required;
                required.is_fixed_by(giver, target, clue, touched)
                    && !was_clued_before_with(view, entry.turn, required.focus, clue)
            });
        frame.outcome.declined_with_clue = Some(giver);
        frame.outcome.required_clue_deferral = is_required_fix;
        if is_required_fix {
            // https://hanabi.github.io/level-3/#the-fix-clue
            // Promise repair is decided and applied here, before the
            // per-level recognizers run. Journal the same transition
            // at its canonical mutation point so current facts do not
            // mistake the physical clue for a Play/Tempo promise.
            push_signal(
                &mut self.signals,
                entry,
                giver,
                Some(target),
                HGroupMoveKind::FixClue,
                touched.to_vec(),
                None,
            );
            let fixed_cards = touched.iter().copied().collect::<CardSet>();
            let mut occupied = self.cards.protected();
            occupied.extend(
                self.pending_connections
                    .iter()
                    .flat_map(|connection| connection.cards.iter().copied()),
            );
            self.pending_connections.repair_actor(
                entry.turn,
                target,
                |card| fixed_cards.contains(&card),
                |_| {
                    let next = self.hands[target.index()]
                        .iter()
                        .rev()
                        .copied()
                        .find(|card| !fixed_cards.contains(card) && !occupied.contains(card));
                    if let Some(next) = next {
                        occupied.insert(next);
                        self.cards.invisibly_clued.insert(next);
                    }
                    next
                },
            );
            for fixed in fixed_cards {
                self.cards.invisibly_clued.remove(&fixed);
            }
        }
        Some(FixPhase {
            priority_load,
            is_required_fix,
            out_of_order_repairs,
        })
    }

    /// A newly observed Fix can explain a loaded clue even when the modeled
    /// observer cannot see the repaired card. Reconstruct only the immediate
    /// lie-component repair; do not assign the hypothetical face to knowledge.
    fn observed_hidden_prefix_fix(&self, frame: &ReplayEvent<'_>, event: ClueEvent<'_>) -> bool {
        if !rule_enabled(frame.config.profile, HGroupRuleId::Extras) {
            return false;
        }
        let ClueEvent {
            giver,
            target,
            clue,
            touched,
            ..
        } = event;
        let Some(prior) = self.clues.last() else {
            return false;
        };
        if prior.turn + 1 != frame.entry.turn
            || giver != prior.giver.next_player(self.hands.len())
            || target == frame.view.observer
            || !self.pending_connections.actor_had_pending_before(
                prior.target,
                prior.turn,
                prior.focus,
            )
        {
            return false;
        }
        let Some(focus_identity) = frame.historical.identity(prior.focus) else {
            return false;
        };
        let gotten = self.cards.protected();
        // One copy of the view, with each hidden touched card in turn given
        // each identity it could have.
        let mut conditional = frame.view.clone();
        for card in touched
            .iter()
            .filter(|card| frame.historical.identity(**card).is_none())
        {
            let Some(slot) = conditional.hands[target.index()]
                .iter()
                .position(|slot| slot.id == *card)
            else {
                continue;
            };
            let shown = conditional.hands[target.index()][slot].identity;
            for identity in IdentitySet::from_facts(self.facts[card.index()])
                .iter()
                .filter(|identity| {
                    clue.matches(*identity)
                        && !is_playable_at(self.stack_heights, *identity)
                        && frame.historical.has_unseen_copy(*identity, &self.hands)
                })
            {
                conditional.hands[target.index()][slot].identity = Some(identity);
                if loaded_plan(
                    &conditional,
                    Some(HistoricalHands {
                        hands: &self.hands,
                        facts: &self.facts,
                        view: &HistoricalView::new(&conditional, prior.turn),
                    }),
                    prior.giver,
                    prior.target,
                    prior.focus,
                    focus_identity,
                    &gotten,
                    &self.cards.already_playing,
                    &self.pending_connections,
                    self.stack_heights,
                )
                .and_then(|plan| plan.required_fix)
                .is_some_and(|required| {
                    required.actor == giver
                        && required.target == target
                        && required.focus == *card
                        && clue.matches(required.identity)
                }) {
                    return true;
                }
            }
            conditional.hands[target.index()][slot].identity = shown;
        }
        false
    }

    /// A reactor who fills the delayed focus instead of playing tells the
    /// recipient to use their own touched connector (the OOO Corollary).
    /// <https://hanabi.github.io/level-20/#the-out-of-order-corollary>
    fn out_of_order_repairs(
        &self,
        view: &PlayerView,
        entry: &ObservedHistoryEntry,
        giver: PlayerId,
        target: PlayerId,
        clue: Clue,
        touched: &[CardId],
    ) -> Vec<ConnectionObligation> {
        self.pending_connections
            .active()
            .filter_map(|connection| {
                if connection.actor != giver
                    || !touched.contains(&connection.focus)
                    || connection.kind != HGroupConnectionKind::Finesse
                    || !clue.matches(connection.focus_identity)
                    || was_clued_before_with(view, entry.turn, connection.focus, clue)
                {
                    return None;
                }
                let prior = self.clues.iter().rev().find(|prior| {
                    prior.focus == connection.focus
                        && prior.target == target
                        && prior.clue == Clue::Suit(connection.expected.suit)
                        && prior.turn < entry.turn
                })?;
                let mut focus_facts = self.facts[connection.focus.index()];
                focus_facts.add_positive_clue(clue);
                if !focus_facts.pins(connection.focus_identity) {
                    return None;
                }
                // Public response supplies the convention evidence; no hidden
                // face is consulted. A visible nonmatching connector cannot be
                // skipped to manufacture a successful Prompt.
                let card = self.hands[target.index()]
                    .iter()
                    .rev()
                    .copied()
                    .find(|card| {
                        prior.new_non_focus.contains(card)
                            && self.facts[card.index()].allows(connection.expected)
                    })?;
                if crate::h_group::identity::sight_of(view, card)
                    .is_seen_as(|identity| identity != connection.expected)
                {
                    return None;
                }
                Some(ConnectionObligation {
                    promise: PromiseId::UNASSIGNED,
                    actor: target,
                    cards: vec![card],
                    kind: HGroupConnectionKind::Prompt,
                    ..connection.clone()
                })
            })
            .collect()
    }

    /// A Fill-In Clue or Hard Burn from a player in a Double Discard
    /// situation, with a Locked Hand or at 8 clues: it only touches cards
    /// that are already clued or Chop Moved, and the reader can see no
    /// higher-precedence clue the giver could have given instead (a Play
    /// Clue, a Save Clue or a 5 Stall). "Players in stalling situations are
    /// not able to give tricky-looking Finesses, because everyone else will
    /// think that they are just giving a stall clue."
    /// - <https://hanabi.github.io/level-9/#stalling-situations>
    /// - <https://hanabi.github.io/level-9/#double-discard-avoidance-dda>
    fn stalling_situation_stall(
        &self,
        frame: &ReplayEvent<'_>,
        event: ClueEvent<'_>,
    ) -> Option<HGroupMoveKind> {
        let ClueEvent {
            giver,
            clue,
            touched,
            ..
        } = event;
        let gotten = |card: &CardId| {
            self.cards.explicitly_clued.contains(card) || self.cards.chop_moved.contains(card)
        };
        if touched.is_empty() || !touched.iter().all(gotten) {
            return None;
        }
        let gotten_cards = self
            .hands
            .iter()
            .flatten()
            .copied()
            .filter(|card| gotten(card))
            .collect::<CardSet>();
        let history = &frame.view.history[..frame.entry_index];
        let (discarded, _) = self.losses_and_five_clue(history);
        let locked = self.hands[giver.index()].iter().all(gotten);
        let at_eight = self.historical_clue_tokens == MAX_CLUE_TOKENS && frame.entry.turn > 0;
        // The previous player discarded or misplayed a card, and the giver's
        // own chop could be its last copy.
        let double_discard = last_action(history)
            .and_then(|prior| prior.event.lost_identity())
            .is_some_and(|identity| {
                !is_trash_at(self.stack_heights, identity)
                    && discarded[identity.index()] + 1 == identity.rank.copies()
                    && chop(&self.hands[giver.index()], &gotten_cards)
                        .is_some_and(|card| self.facts[card.index()].allows(identity))
            });
        if !(locked || at_eight || double_discard) {
            return None;
        }
        let adds_information = touched.iter().any(|card| {
            let mut after = self.facts[card.index()];
            after.add_positive_clue(clue);
            after.identity_mask() != self.facts[card.index()].identity_mask()
        });
        let better_clue_is_visible = self.hands.iter().enumerate().any(|(player, hand)| {
            if player == giver.index() {
                return false;
            }
            let chop = chop(hand, &gotten_cards);
            hand.iter().any(|card| {
                if gotten(card) {
                    return false;
                }
                let Some(identity) = frame.historical.identity(*card) else {
                    return false;
                };
                let needed = !is_trash_at(self.stack_heights, identity);
                let on_chop = chop == Some(*card);
                is_playable_at(self.stack_heights, identity)
                    || (needed
                        && on_chop
                        && (identity.rank.number() == 2
                            || discarded[identity.index()] + 1 >= identity.rank.copies()))
                    || (needed && identity.rank.number() == 5)
            })
        });
        (!better_clue_is_visible).then_some(if adds_information {
            HGroupMoveKind::FillInClue
        } else {
            HGroupMoveKind::Burn
        })
    }

    /// Record a clue's literal information without any convention promise.
    fn record_literal_clue(
        &mut self,
        frame: &ReplayEvent<'_>,
        event: ClueEvent<'_>,
        kinds: &[HGroupMoveKind],
    ) {
        let entry = frame.entry;
        let ClueEvent {
            giver,
            target,
            clue,
            touched,
            untouched,
        } = event;
        let previously_gotten = self
            .cards
            .explicitly_clued
            .iter()
            .copied()
            .collect::<Vec<_>>();
        if let Some(focus) = touched.first().copied() {
            self.clues.push(HGroupClueInterpretation {
                turn: entry.turn,
                giver,
                target,
                clue,
                touched: touched.to_vec(),
                stack_heights: self.stack_heights,
                focus,
                focus_was_chop: false,
                kind: HGroupClueKind::Unrecognized,
                focus_identities: IdentitySet::default(),
                play_identities: IdentitySet::default(),
                save_identities: IdentitySet::default(),
                new_non_focus: Vec::new(),
                non_focus_identities: Vec::new(),
                non_focus_trash_identities: Vec::new(),
                previously_gotten,
                hypotheses: Vec::new(),
                unresolved_visible_prefix: Vec::new(),
            });
        }
        for card in touched {
            self.facts[card.index()].add_positive_clue(clue);
            self.cards.explicitly_clued.insert(*card);
        }
        for card in untouched {
            self.facts[card.index()].add_negative_clue(clue);
        }
        self.historical_clue_tokens = self.historical_clue_tokens.saturating_sub(1);
        for kind in kinds {
            push_signal(
                &mut self.signals,
                entry,
                giver,
                Some(target),
                *kind,
                touched.to_vec(),
                None,
            );
        }
    }
}

impl ReplayReducer {
    /// Load Clues rewind provisional Priority notes before ordinary clue
    /// meaning and Good Touch are computed, rather than after they have used
    /// stale claims.
    /// <https://hanabi.github.io/level-25/#the-load-clue>
    fn retract_loaded_priority(&mut self, entry: &ObservedHistoryEntry) -> IdentitySet {
        let hands = &self.hands;
        let forced_playable: &mut CardSet = &mut self.cards.forced_playable;
        let signals = &mut self.signals;
        if let ObservedEvent::Clued {
            target,
            clue,
            touched,
            ..
        } = &entry.event
        {
            // A clue matching a pending Priority connector but touching a
            // different card is the Load Clue that disproves the provisional
            // Finesse-Position interpretation.
            let convention_facts = signals.facts();
            let claims = convention_facts
                .identity_claims()
                .iter()
                .filter(|claim| {
                    claim.source == HGroupMoveKind::Priority
                        && claim.cards.iter().any(|card| {
                            hands[target.index()].contains(card)
                                && convention_facts.active_priority().contains(card)
                        })
                        && claim.target == Some(*target)
                        && clue.matches(claim.identity)
                        && claim.cards.iter().all(|card| !touched.contains(card))
                })
                .collect::<Vec<_>>();
            let canceled =
                unique_in_order(claims.iter().flat_map(|claim| claim.cards.iter().copied()));
            // Read live claims, not old journal entries for a card that may have
            // received a different Priority promise after an earlier retraction.
            let identities = claims
                .iter()
                .map(|claim| claim.identity)
                .collect::<IdentitySet>();
            for card in &canceled {
                forced_playable.remove(card);
            }
            if !canceled.is_empty() {
                push_signal(
                    signals,
                    entry,
                    *target,
                    Some(*target),
                    HGroupMoveKind::Retraction,
                    canceled,
                    None,
                );
            }
            return identities;
        }
        IdentitySet::default()
    }
}
