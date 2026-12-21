//! Ordered connection planning: the Prompt and Finesse graph a clue's focus
//! needs, searched in convention order and committed once.

use hanabi_core::{Card, CardId, Clue, ClueFacts, ObservedEvent, PlayerId, PlayerView, Rank, Suit};

use super::{
    connection::{ConnectionManager, ConnectionObligation, ConnectionTransitionReason, PromiseId},
    facts::{ConventionFacts, IdentityClaimRelation},
    hand::finesse_position_id,
    identity::{is_playable_at, sight_of},
    interpretation::{
        elimination_finesse_card, elimination_finesse_connection, loaded_connection_plan,
    },
    ledger::{EffectSource, ProvenancedCardSet},
    model::{
        CardSet, ClueConnectionStep, ClueInterpretationHypothesis, HGroupClueInterpretation,
        HGroupConnectionKind, HGroupState, RequiredFix,
    },
    move_kind::HGroupMoveKind,
    rules::{HGroupRuleId, rule_enabled},
    turn_context::HistoricalView,
    was_clued_before,
};
use crate::{HGroupProfile, IdentitySet};

/// Builds the shared ordered connection graph used by the named Prompt and
/// Finesse forms. A named form is represented by the graph shape (actor order,
/// Prompt versus blind connection, ambiguity, and layering), rather than by a
/// second bespoke transition system.
///
/// Sources:
/// - <https://hanabi.github.io/level-1/#the-prompt>
/// - <https://hanabi.github.io/level-1/#the-finesse>
/// - <https://hanabi.github.io/level-2/#the-double-prompt--triple-prompt--quadruple-prompt>
/// - <https://hanabi.github.io/level-2/#the-double-finesse--triple-finesse--quadruple-finesse>
/// - <https://hanabi.github.io/level-2/#the-prompt--finesse>
/// - <https://hanabi.github.io/level-2/#the-reverse-finesse>
/// - <https://hanabi.github.io/level-2/#the-self-finesse>
/// - <https://hanabi.github.io/level-5/#the-hidden-finesse>
/// - <https://hanabi.github.io/level-5/#the-layered-finesse>
/// - <https://hanabi.github.io/level-5/#the-clandestine-finesse>
/// - <https://hanabi.github.io/level-5/#the-queued-finesse>
/// - <https://hanabi.github.io/level-5/#the-ambiguous-finesse>
#[derive(Clone, Copy)]
pub(super) struct PromptableBeforeClue<'a>(pub(super) &'a CardSet);

#[derive(Clone, Copy)]
pub(super) struct CurrentClueTouches<'a>(pub(super) &'a [CardId]);

/// Immutable inputs shared by speculative connection planning and the single
/// canonical commit. Keeping pre-clue promptability and current-clue touches
/// in distinct types prevents a newly touched card from becoming its own
/// historical Prompt.
/// What the reverse stage of the connection search needs from the loop.
#[derive(Clone, Copy)]
struct ReverseConnectionQuery<'a> {
    actor_index: usize,
    ordinary_search_len: usize,
    expected: Card,
    focus_identity: Card,
    invisibly_clued: &'a ProvenancedCardSet,
    scheduled_cards: &'a CardSet,
    scheduled_connections: &'a [ConnectionObligation],
    pending: &'a ConnectionManager,
}

/// A connection step the search settled on, ready to commit.
struct FoundConnectionStep {
    actor: PlayerId,
    cards: Vec<CardId>,
    kind: HGroupConnectionKind,
    expected: Card,
    focus_identity: Card,
    offset: u8,
    /// The Prompt this Finesse falls back to when the visible player
    /// declines it.
    deferred_prompt: Option<(PlayerId, Vec<CardId>)>,
    recipient_has_direct_play: bool,
}

pub(super) struct ConnectionPlanningContext<'a> {
    pub(super) profile: HGroupProfile,
    pub(super) view: &'a PlayerView,
    pub(super) turn: u32,
    pub(super) giver: PlayerId,
    pub(super) target: PlayerId,
    pub(super) focus: CardId,
    pub(super) clue: Clue,
    pub(super) touches: CurrentClueTouches<'a>,
    pub(super) hands: &'a [Vec<CardId>],
    pub(super) facts: &'a [ClueFacts],
    pub(super) facts_before: &'a [ClueFacts],
    pub(super) clues: &'a [HGroupClueInterpretation],
    pub(super) promptable_before: PromptableBeforeClue<'a>,
    pub(super) protected_before: &'a CardSet,
    pub(super) already_playing: &'a CardSet,
    pub(super) declined_direct_plays: &'a CardSet,
    pub(super) convention_facts: &'a ConventionFacts,
    pub(super) chop_moved: &'a CardSet,
    pub(super) stack_heights: [u8; 5],
    pub(super) allow_blind_reverse_empathy: bool,
}

impl ConnectionPlanningContext<'_> {
    pub(super) fn simulate(
        &self,
        identity: Card,
        pending: &ConnectionManager,
        invisibly_clued: &ProvenancedCardSet,
    ) -> ClueInterpretationHypothesis {
        let loaded = !self.convention_facts.fixed_cards().contains(&self.focus)
            && loaded_connection_plan(
                self.view,
                Some(self.hands),
                Some(self.facts),
                Some(&HistoricalView::new(self.view, self.turn)),
                self.giver,
                self.target,
                self.focus,
                identity,
                self.protected_before,
                self.already_playing,
                pending,
                self.stack_heights,
            )
            .is_some();
        let mut simulated_pending = pending.clone();
        let mut simulated_invisible = invisibly_clued.clone();
        let mut required_fix = None;
        let connections = self.schedule(
            Some(identity),
            &mut simulated_invisible,
            &mut simulated_pending,
            &mut required_fix,
        );
        ClueInterpretationHypothesis {
            focus_identity: identity,
            connection_steps: connections
                .into_iter()
                .map(|connection| ClueConnectionStep {
                    actor: connection.actor,
                    cards: connection.cards,
                    expected: connection.expected,
                    kind: connection.kind,
                })
                .collect(),
            required_fix,
            loaded,
        }
    }

    pub(super) fn commit(
        &self,
        identity: Option<Card>,
        pending: &mut ConnectionManager,
        invisibly_clued: &mut ProvenancedCardSet,
    ) -> (Vec<ConnectionObligation>, Option<RequiredFix>) {
        let mut required_fix = None;
        let connections = self.schedule(identity, invisibly_clued, pending, &mut required_fix);
        (connections, required_fix)
    }
}

/// Search for the connectors a focus identity needs, in convention order.
impl ConnectionPlanningContext<'_> {
    #[allow(clippy::too_many_lines)]
    fn schedule(
        &self,
        focus_identity: Option<Card>,
        invisibly_clued: &mut ProvenancedCardSet,
        pending: &mut ConnectionManager,
        required_fix: &mut Option<RequiredFix>,
    ) -> Vec<ConnectionObligation> {
        let profile = self.profile;
        let view = self.view;
        let turn = self.turn;
        let giver = self.giver;
        let target = self.target;
        let focus = self.focus;
        let clue = self.clue;
        let same_clue_touched = self.touches.0;
        let hands = self.hands;
        let facts = self.facts;
        let facts_before = self.facts_before;
        let clues = self.clues;
        let promptable_before_clue = self.promptable_before.0;
        let already_playing = self.already_playing;
        let declined_direct_plays = self.declined_direct_plays;
        let convention_facts = self.convention_facts;
        let chop_moved = self.chop_moved;
        let stack_heights = self.stack_heights;
        let mut scheduled_connections = Vec::new();
        let Some(focus_identity) = focus_identity else {
            return scheduled_connections;
        };
        let height = stack_heights[focus_identity.suit.index()];
        if focus_identity.rank.number() <= height + 1 {
            return scheduled_connections;
        }
        // A previously fixed focus has no live Play obligation for a new clue to
        // load. Its physical clues remain, but the Fix retracted their convention
        // meaning; the new clue establishes a fresh interpretation instead.
        let loaded_plan = (rule_enabled(profile, HGroupRuleId::Extras)
            && !convention_facts.fixed_cards().contains(&focus))
        .then(|| {
            loaded_connection_plan(
                view,
                Some(hands),
                Some(facts),
                Some(&HistoricalView::new(view, turn)),
                giver,
                target,
                focus,
                focus_identity,
                promptable_before_clue,
                already_playing,
                pending,
                stack_heights,
            )
        });
        if let Some(Some(Some(fix))) = loaded_plan {
            *required_fix = Some(fix);
        }
        let target_loaded = loaded_plan.is_some_and(|plan| plan.is_some())
            || (promptable_before_clue.contains(&focus)
                && IdentitySet::from_facts(facts[focus.index()]).len() == 1);
        let connection_count = if rule_enabled(profile, HGroupRuleId::BasicMoves) {
            focus_identity.rank.number().saturating_sub(height + 1)
        } else {
            1
        };
        let mut actor_index = (giver.index() + 1) % hands.len();
        // A Self-Finesse is a last resort. Public claims must predate this clue;
        // neither a visible duplicate nor this clue's own interpretation rules
        // out the recipient's direct-play alternative.
        // https://hanabi.github.io/level-2/#the-self-finesse
        let recipient_has_direct_play = Suit::ALL.into_iter().any(|suit| {
            let Some(rank) = Rank::from_number(stack_heights[suit.index()] + 1) else {
                return false;
            };
            let identity = Card::new(suit, rank);
            clue.matches(identity)
                && facts[focus.index()].allows(identity)
                && !hands.iter().flatten().any(|card| {
                    *card != focus
                        && promptable_before_clue.contains(card)
                        && convention_facts.known_identity_before(*card, turn) == Some(identity)
                })
        });
        let mut scheduled_cards = CardSet::default();
        let mut reverse_cycle_started = false;
        for offset in 0..connection_count {
            let expected_rank = usize::from(height + offset);
            let expected = Card::new(focus_identity.suit, Rank::ALL[expected_rank]);
            let matches_expected = |card: CardId| {
                view.identity(card) == Some(expected)
                    || clues.iter().rev().any(|clue| {
                        clue.focus == card
                            && clue.focus_identities == IdentitySet::singleton(expected)
                    })
            };
            // Level1: already-known connectors are not new Prompts. Literal
            // identity can be established on collateral without an already_playing
            // marker. Use pre-clue facts so this clue cannot prove its own premise.
            let already_known = |card: CardId| {
                already_playing.contains(&card)
                    || facts_before[card.index()].pins(expected)
                    || convention_facts.known_identity_before(card, turn) == Some(expected)
            };
            let gotten_match_is_still_waiting = promptable_before_clue
                .iter()
                .any(|card| !already_known(*card) && matches_expected(*card));
            let expected_is_already_playing = !gotten_match_is_still_waiting
                && hands.iter().flatten().any(|card| {
                    !declined_direct_plays.contains(card)
                        && already_known(*card)
                        && (matches_expected(*card)
                            || facts_before[card.index()].pins(expected)
                            || convention_facts.known_identity_before(*card, turn)
                                == Some(expected))
                });
            if pending.identity_is_queued(expected) {
                let giver_is_deferring_this_connection = pending.active().any(|connection| {
                    connection.actor == giver
                        && connection.expected == expected
                        && is_playable_at(stack_heights, expected)
                });
                if giver_is_deferring_this_connection {
                    // By giving the connecting clue instead of taking their own
                    // queued play, the giver demonstrates that the old route is
                    // being replaced by the new clue's connection graph.
                    // <https://hanabi.github.io/level-5/#the-layered-finesse>
                    pending.cancel_where(
                        turn,
                        ConnectionTransitionReason::DisplacedByClue,
                        |connection| connection.actor == giver && connection.expected == expected,
                    );
                } else {
                    if rule_enabled(profile, HGroupRuleId::SpecialFinesses)
                        && !clue.matches(expected)
                        && let Some(connection) = extend_queued_finesse_with_playable_layers(
                            view,
                            giver,
                            target,
                            expected,
                            hands,
                            promptable_before_clue,
                            invisibly_clued,
                            stack_heights,
                            pending,
                            turn,
                        )
                    {
                        scheduled_connections.push(connection);
                    }
                    continue;
                }
            }
            if expected_is_already_playing {
                continue;
            }
            let elimination_card_for = |actor: PlayerId| {
                rule_enabled(profile, HGroupRuleId::Elimination)
                    .then(|| {
                        elimination_finesse_card(
                            actor,
                            &hands[actor.index()],
                            focus,
                            expected,
                            convention_facts,
                            chop_moved,
                            |card| facts[card.index()].allows(expected),
                        )
                    })
                    .flatten()
            };
            let mut found = None;
            let ordinary_search_len = if rule_enabled(profile, HGroupRuleId::BasicMoves) {
                (target.index() + hands.len() - actor_index) % hands.len() + 1
            } else {
                1
            };
            let direct_reverse_connection = rule_enabled(profile, HGroupRuleId::BasicMoves)
                && !target_loaded
                && self.reverse_connection_available(
                    &ReverseConnectionQuery {
                        actor_index,
                        ordinary_search_len,
                        expected,
                        focus_identity,
                        invisibly_clued,
                        scheduled_cards: &scheduled_cards,
                        scheduled_connections: &scheduled_connections,
                        pending,
                    },
                    &elimination_card_for,
                );
            if direct_reverse_connection {
                reverse_cycle_started = true;
            }
            let search_len = if target_loaded || reverse_cycle_started {
                hands.len()
            } else {
                ordinary_search_len
            };
            let directly_clued = hands[target.index()]
                .iter()
                .rev()
                .copied()
                .filter(|card| {
                    *card != focus
                        && same_clue_touched.contains(card)
                        && promptable_before_clue.contains(card)
                        && !chop_moved.contains(card)
                        && !scheduled_cards.contains(card)
                        && pending_card_allows_identity(
                            pending,
                            convention_facts,
                            *card,
                            expected,
                            stack_heights,
                        )
                        && view.identity(*card) == Some(expected)
                })
                .collect::<Vec<_>>();
            if !directly_clued.is_empty() {
                found = Some((target, directly_clued, HGroupConnectionKind::Prompt));
                actor_index = target.index();
            }
            // A visible Prompt anywhere in turn order takes precedence over making
            // an earlier player blind-play a Finesse. Searching both connection
            // kinds in a single player loop incorrectly stopped at that earlier
            // Finesse and never reached an existing clued connector.
            // A third-party ambiguous Prompt in our own hand does not override a visible
            // Finesse before its owner has had a chance to demonstrate it.
            // The clue recipient's hypothetical Self-Prompts remain alternatives
            // in the focus-identity interpretation, not this external deferral.
            // User-reviewed p4v0s3 turn 17; the fallback becomes active only on
            // an unexcused decline, not on a prerequisite play.
            // https://hanabi.github.io/level-5/#the-ambiguous-finesse
            let visible_prompt_alternative = (0..search_len).find_map(|distance| {
                let index = (actor_index + distance) % hands.len();
                let actor = PlayerId::from_index(index);
                if actor == giver || actor == target || actor == view.observer {
                    return None;
                }
                let card = hands[index].iter().rev().copied().find(|card| {
                    *card != focus
                        && !promptable_before_clue.contains(card)
                        && !invisibly_clued.contains(card)
                        && !scheduled_cards.contains(card)
                })?;
                (view.identity(card) == Some(expected)
                    && !already_playing.contains(&card)
                    && !pending
                        .iter()
                        .any(|connection| connection.cards.contains(&card)))
                .then_some((actor, card))
            });
            let mut deferred_prompt = None;
            for distance in 0..search_len {
                if found.is_some() {
                    break;
                }
                let candidate_index = (actor_index + distance) % hands.len();
                let actor = PlayerId::from_index(candidate_index);
                if actor == giver {
                    continue;
                }
                let prompt_cards = hands[candidate_index]
                    .iter()
                    .rev()
                    .copied()
                    .filter(|card| {
                        *card != focus
                            && promptable_before_clue.contains(card)
                            && !chop_moved.contains(card)
                            && !already_playing.contains(card)
                            && !scheduled_cards.contains(card)
                            // A card awaiting a Finesse for another identity is
                            // not Prompted: the player's Finesse Position moves
                            // past it, and a new connection queues behind it.
                            // Source: https://hanabi.github.io/level-5/#the-queued-finesse
                            && !pending.iter().any(|connection| {
                                connection.kind == HGroupConnectionKind::Finesse
                                    && connection.cards == [*card]
                                    && connection.expected != expected
                            })
                            && pending_card_allows_identity(
                                pending,
                                convention_facts,
                                *card,
                                expected,
                                stack_heights,
                            )
                            && view.identity(*card).map_or_else(
                                || {
                                    if actor == view.observer && giver == view.observer {
                                        // A clue giver cannot knowingly build a Prompt through
                                        // one of their own merely-compatible hidden cards. From
                                        // their perspective, that card must already be established
                                        // as the connector. Other observers must still respect an
                                        // ambiguous Prompt in their own hand.
                                        facts[card.index()].pins(expected)
                                            || convention_focus_is_live_identity(
                                                *card,
                                                expected,
                                                view,
                                                clues,
                                                already_playing,
                                                stack_heights,
                                                false,
                                            )
                                    } else {
                                        facts[card.index()].allows(expected)
                                            && HistoricalView::new(view, turn)
                                                .has_unseen_copy(expected, hands)
                                    }
                                },
                                |actual| actual == expected,
                            )
                    })
                    .collect::<Vec<_>>();
                if !prompt_cards.is_empty() {
                    if actor == view.observer
                        && actor != target
                        && visible_prompt_alternative.is_some()
                        && prompt_cards.iter().all(|card| {
                            !facts[card.index()].pins(expected)
                                && convention_facts.known_identity(*card) != Some(expected)
                        })
                    {
                        deferred_prompt = Some((actor, prompt_cards));
                        continue;
                    }
                    found = Some((actor, prompt_cards, HGroupConnectionKind::Prompt));
                    actor_index = candidate_index;
                    break;
                }
            }
            if found.is_none()
                && deferred_prompt.is_some()
                && let Some((actor, card)) = visible_prompt_alternative
            {
                found = Some((actor, vec![card], HGroupConnectionKind::Finesse));
                actor_index = actor.index();
            }
            if found.is_none() {
                for distance in 0..search_len {
                    let candidate_index = (actor_index + distance) % hands.len();
                    let actor = PlayerId::from_index(candidate_index);
                    if actor == giver {
                        continue;
                    }
                    let queued = hands[candidate_index]
                        .iter()
                        .rev()
                        .copied()
                        .filter(|card| {
                            *card != focus
                                && already_playing.contains(card)
                                && !declined_direct_plays.contains(card)
                                && !scheduled_cards.contains(card)
                                && pending_card_allows_identity(
                                    pending,
                                    convention_facts,
                                    *card,
                                    expected,
                                    stack_heights,
                                )
                                && (view.identity(*card) == Some(expected)
                                    || facts[card.index()].pins(expected)
                                    || (actor == view.observer
                                        && facts[card.index()].allows(expected)
                                        && is_playable_at(stack_heights, expected))
                                    || convention_focus_is_live_identity(
                                        *card,
                                        expected,
                                        view,
                                        clues,
                                        already_playing,
                                        stack_heights,
                                        actor == view.observer,
                                    ))
                        })
                        // Good Touch gives an existing physically clued play
                        // precedence over an otherwise-compatible invisible
                        // candidate. Creating a second connector would duplicate
                        // the established promise and make the player abandon the
                        // card the team already expects to play.
                        .min_by_key(|card| !was_clued_before(view, turn, *card));
                    if let Some(card) = queued {
                        found = Some((actor, vec![card], HGroupConnectionKind::Prompt));
                        actor_index = candidate_index;
                        break;
                    }
                }
            }
            if found.is_none() {
                found = self.find_finesse(
                    expected,
                    (offset, connection_count),
                    (actor_index, search_len),
                    recipient_has_direct_play,
                    &scheduled_cards,
                    invisibly_clued,
                    *required_fix,
                );
                if let Some((actor, _, _)) = &found {
                    actor_index = actor.index();
                }
            }
            if found.is_none()
                && rule_enabled(profile, HGroupRuleId::Elimination)
                && let Some((actor, card, elimination_identity)) = elimination_finesse_connection(
                    view,
                    hands,
                    Some(facts),
                    Some(&HistoricalView::new(view, turn)),
                    convention_facts,
                    chop_moved,
                    focus,
                    expected,
                )
                && actor == target
                && elimination_identity == expected
                && !scheduled_cards.contains(&card)
            {
                actor_index = actor.index();
                found = Some((actor, vec![card], HGroupConnectionKind::Finesse));
            }
            let Some((actor, cards, kind)) = found else {
                break;
            };
            let step = FoundConnectionStep {
                actor,
                cards,
                kind,
                expected,
                focus_identity,
                offset,
                deferred_prompt: deferred_prompt.filter(|_| {
                    visible_prompt_alternative.is_some_and(|(visible, _)| visible == actor)
                }),
                recipient_has_direct_play,
            };
            if let Some(connection) =
                self.commit_step(step, invisibly_clued, pending, &mut scheduled_cards)
            {
                scheduled_connections.push(connection);
            }
            actor_index = (actor_index + 1) % hands.len();
        }
        scheduled_connections
    }

    /// The reverse stage of the connection search: whether a player after
    /// the clue's recipient can supply `expected`, by a visible Prompt, a
    /// visible Finesse, or the observer's own unseen Finesse Position.
    /// <https://hanabi.github.io/level-2/#the-reverse-finesse>
    #[allow(clippy::too_many_lines)]
    fn reverse_connection_available(
        &self,
        query: &ReverseConnectionQuery<'_>,
        elimination_card_for: &dyn Fn(PlayerId) -> Option<CardId>,
    ) -> bool {
        let ReverseConnectionQuery {
            actor_index,
            ordinary_search_len,
            expected,
            focus_identity,
            invisibly_clued,
            scheduled_cards,
            scheduled_connections,
            pending,
        } = *query;
        let (profile, view, turn, giver, target, focus, hands, facts) = (
            self.profile,
            self.view,
            self.turn,
            self.giver,
            self.target,
            self.focus,
            self.hands,
            self.facts,
        );
        let promptable_before_clue = self.promptable_before.0;
        let already_playing = self.already_playing;
        let convention_facts = self.convention_facts;
        let chop_moved = self.chop_moved;
        let stack_heights = self.stack_heights;
        let allow_blind_reverse_empathy = self.allow_blind_reverse_empathy;
        let reverse_finesse_positions = (ordinary_search_len..hands.len())
            .filter_map(|distance| {
                let candidate_index = (actor_index + distance) % hands.len();
                (candidate_index != target.index() && candidate_index != giver.index())
                    .then(|| {
                        elimination_card_for(PlayerId::from_index(candidate_index))
                            .or_else(|| {
                                hands[candidate_index].iter().rev().copied().find(|card| {
                                    *card != focus
                                        && !promptable_before_clue.contains(card)
                                        && !invisibly_clued.contains(card)
                                        && !scheduled_cards.contains(card)
                                })
                            })
                            .map(|card| (candidate_index, card))
                    })
                    .flatten()
            })
            .collect::<Vec<_>>();
        let visible_reverse_finesse =
            reverse_finesse_positions
                .iter()
                .any(|(candidate_index, card)| {
                    !visible_reverse_candidate_was_just_declined(
                        view,
                        turn,
                        PlayerId::from_index(*candidate_index),
                        *card,
                        expected,
                        allow_blind_reverse_empathy,
                    ) && (view.identity(*card) == Some(expected)
                        || (*candidate_index == view.observer.index()
                            && (facts[card.index()].pins(expected)
                                || elimination_card_for(view.observer) == Some(*card))))
                })
                || rule_enabled(profile, HGroupRuleId::SpecialFinesses)
                    && (ordinary_search_len..hands.len()).any(|distance| {
                        let candidate_index = (actor_index + distance) % hands.len();
                        if candidate_index == target.index() || candidate_index == giver.index() {
                            return false;
                        }
                        let actor = PlayerId::from_index(candidate_index);
                        let gotten = promptable_before_clue
                            .union(invisibly_clued)
                            .copied()
                            .collect::<CardSet>();
                        let unclued = hands[candidate_index]
                            .iter()
                            .rev()
                            .copied()
                            .filter(|card| {
                                !gotten.contains(card)
                                    && !scheduled_cards.contains(card)
                                    && *card != focus
                            })
                            .collect::<Vec<_>>();
                        unclued
                            .iter()
                            .position(|card| {
                                !visible_reverse_candidate_was_just_declined(
                                    view,
                                    turn,
                                    actor,
                                    *card,
                                    expected,
                                    allow_blind_reverse_empathy,
                                ) && (view.identity(*card) == Some(expected)
                                    || (candidate_index == view.observer.index()
                                        && facts[card.index()].pins(expected)))
                            })
                            .is_some_and(|position| {
                                position > 0
                                    && unclued[..position].iter().all(|card| {
                                        sight_of(view, *card).is_seen_as(|identity| {
                                            is_playable_at(stack_heights, identity)
                                        })
                                    })
                            })
                    });
        // When the observer sees the focus, every earlier connector is a
        // Prompt (so no Bluff is possible), and no other hand can hold the
        // next connector, the
        // observer's own Finesse Position must: Cathy, seeing no red 4
        // anywhere, reads Bob's red to Alice as a Finesse on her slot 1
        // behind Donald's Prompted red 3 (p4v0s1 #31). That elimination does
        // not depend on whose turn it is; other blind reverse readings still
        // wait for the empathy pass.
        // <https://hanabi.github.io/level-2/#the-reverse-finesse>
        let observer_has_compatible_prompt = hands[view.observer.index()].iter().any(|card| {
            *card != focus
                && promptable_before_clue.contains(card)
                && !already_playing.contains(card)
                && facts[card.index()].allows(expected)
        });
        let blind_reverse_finesse = !visible_reverse_finesse
            && reverse_finesse_positions
                .iter()
                .any(|(candidate_index, card)| {
                    *candidate_index == view.observer.index()
                        && facts[card.index()].allows(expected)
                        && (blind_reverse_finesse_is_eligible(
                            view,
                            giver,
                            allow_blind_reverse_empathy,
                        ) || (giver != view.observer
                            && view.identity(focus) == Some(focus_identity)
                            && !scheduled_connections.is_empty()
                            && scheduled_connections
                                .iter()
                                .all(|connection| connection.kind == HGroupConnectionKind::Prompt)
                            && !observer_has_compatible_prompt
                            && observer_must_hold_reverse_connector(
                                view, turn, hands, facts, *card, expected,
                            )))
                });
        let visible_reverse_prompt = (ordinary_search_len..hands.len()).any(|distance| {
            let candidate_index = (actor_index + distance) % hands.len();
            if candidate_index == target.index() || candidate_index == giver.index() {
                return false;
            }
            hands[candidate_index].iter().rev().copied().any(|card| {
                card != focus
                    && promptable_before_clue.contains(&card)
                    && !chop_moved.contains(&card)
                    && !already_playing.contains(&card)
                    && !scheduled_cards.contains(&card)
                    && pending_card_allows_identity(
                        pending,
                        convention_facts,
                        card,
                        expected,
                        stack_heights,
                    )
                    && !finessed_for_another_identity(pending, card, expected)
                    && (view.identity(card) == Some(expected)
                        || (candidate_index == view.observer.index()
                            && observer_must_hold_reverse_connector(
                                view, turn, hands, facts, card, expected,
                            )))
            })
        });
        visible_reverse_prompt || visible_reverse_finesse || blind_reverse_finesse
    }

    /// The commit stage of the connection search: start the promise for the
    /// step the search settled on, attach the readings it may fall back to
    /// (a deferred Prompt, a dormant Self-Finesse), and mark a Finesse's
    /// cards as invisibly clued.
    fn commit_step(
        &self,
        step: FoundConnectionStep,
        invisibly_clued: &mut ProvenancedCardSet,
        pending: &mut ConnectionManager,
        scheduled_cards: &mut CardSet,
    ) -> Option<ConnectionObligation> {
        let FoundConnectionStep {
            actor,
            cards,
            kind,
            expected,
            focus_identity,
            offset,
            deferred_prompt,
            recipient_has_direct_play,
        } = step;
        let (view, turn, giver, target, focus, hands, facts) = (
            self.view,
            self.turn,
            self.giver,
            self.target,
            self.focus,
            self.hands,
            self.facts,
        );
        let same_clue_touched = self.touches.0;
        let promptable_before_clue = self.promptable_before.0;
        scheduled_cards.extend(cards.iter().copied());
        let connection_cards = cards.clone();
        let promise = pending.start(
            turn,
            ConnectionObligation {
                promise: PromiseId::UNASSIGNED,
                actor,
                cards,
                expected,
                focus_identity,
                kind,
                focus,
                step: offset,
            },
        );
        if kind == HGroupConnectionKind::Finesse
            && let Some((actor, cards)) = deferred_prompt
        {
            pending.defer_connection(
                promise,
                ConnectionObligation {
                    promise: PromiseId::UNASSIGNED,
                    actor,
                    cards,
                    expected,
                    focus_identity,
                    kind: HGroupConnectionKind::Prompt,
                    focus,
                    step: offset,
                },
            );
        }
        if kind == HGroupConnectionKind::Finesse
            && target == view.observer
            && actor == giver.next_player(hands.len())
            && actor != target
            && !recipient_has_direct_play
        {
            // The recipient initially trusts the visible connector. If the
            // immediately following player takes an ordinary clued play
            // instead of showing the blind response, the recipient can infer
            // the Self-Finesse. Keep this dormant until that evidence arrives.
            let cards = hands[target.index()]
                .iter()
                .rev()
                .copied()
                .filter(|card| {
                    *card != focus
                        && !same_clue_touched.contains(card)
                        && !promptable_before_clue.contains(card)
                        && !invisibly_clued.contains(card)
                        && !scheduled_cards.contains(card)
                })
                .take(1)
                .filter(|card| facts[card.index()].allows(expected))
                .collect::<Vec<_>>();
            if !cards.is_empty() {
                pending.defer_connection(
                    promise,
                    ConnectionObligation {
                        promise: PromiseId::UNASSIGNED,
                        actor: target,
                        cards,
                        expected,
                        focus_identity,
                        kind: HGroupConnectionKind::Finesse,
                        focus,
                        step: offset,
                    },
                );
            }
        }
        if promise == PromiseId::UNASSIGNED {
            return None;
        }
        if kind == HGroupConnectionKind::Finesse {
            invisibly_clued.extend_from(EffectSource::Promise(promise), connection_cards);
        }
        pending
            .iter()
            .find(|connection| connection.promise == promise)
            .cloned()
    }

    /// The Finesse stage of the connection search: the first player from
    /// `actor_index` whose Finesse Position can hold `expected`, preferring a
    /// visible copy, honoring the Ambiguous Finesse, and falling back to the
    /// observer's own unseen card.
    /// <https://hanabi.github.io/level-2/#the-finesse>
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn find_finesse(
        &self,
        expected: Card,
        (offset, connection_count): (u8, u8),
        (actor_index, search_len): (usize, usize),
        recipient_has_direct_play: bool,
        scheduled_cards: &CardSet,
        invisibly_clued: &ProvenancedCardSet,
        required_fix: Option<RequiredFix>,
    ) -> Option<(PlayerId, Vec<CardId>, HGroupConnectionKind)> {
        let profile = self.profile;
        let view = self.view;
        let turn = self.turn;
        let giver = self.giver;
        let target = self.target;
        let focus = self.focus;
        let hands = self.hands;
        let facts = self.facts;
        let promptable_before_clue = self.promptable_before.0;
        let convention_facts = self.convention_facts;
        let chop_moved = self.chop_moved;
        let stack_heights = self.stack_heights;
        let allow_blind_reverse_empathy = self.allow_blind_reverse_empathy;
        let elimination_card_for = |actor: PlayerId| {
            rule_enabled(profile, HGroupRuleId::Elimination)
                .then(|| {
                    elimination_finesse_card(
                        actor,
                        &hands[actor.index()],
                        focus,
                        expected,
                        convention_facts,
                        chop_moved,
                        |card| facts[card.index()].allows(expected),
                    )
                })
                .flatten()
        };
        let mut unknown_observer_fallback = None;
        let mut found = None;
        // A visible recipient connector can resolve the ambiguity only
        // when the recipient cannot mistake the focus for a direct play.
        // Mere visibility of another copy is insufficient: require an
        // established, clue-time identity claim on a physically clued card.
        // Otherwise the recipient may play immediately and the intervening
        // player must demonstrate the connection first.
        // https://hanabi.github.io/level-2/#the-self-finesse
        let recipient_can_self_finesse = !recipient_has_direct_play;
        // If several visible players have the same connector on Finesse
        // Position, the earlier player trusts that the clue is directed
        // at the later visible copy. The clue giver and recipient must
        // therefore schedule that later copy too; otherwise their shared
        // connection graph disagrees with the blind players' Ambiguous
        // Finesse interpretation.
        // Source: https://hanabi.github.io/level-5/#the-ambiguous-finesse
        let visible_finesse_actors = (0..search_len)
            .filter_map(|distance| {
                let candidate_index = (actor_index + distance) % hands.len();
                if (candidate_index == target.index() && !recipient_can_self_finesse)
                    || candidate_index == giver.index()
                {
                    return None;
                }
                let card = hands[candidate_index].iter().rev().copied().find(|card| {
                    !promptable_before_clue.contains(card)
                        && !invisibly_clued.contains(card)
                        && !scheduled_cards.contains(card)
                        && *card != focus
                        && !visible_reverse_candidate_was_just_declined(
                            view,
                            turn,
                            PlayerId::from_index(candidate_index),
                            *card,
                            expected,
                            allow_blind_reverse_empathy,
                        )
                })?;
                (view.identity(card) == Some(expected)).then_some((candidate_index, card))
            })
            .collect::<Vec<_>>();
        let ambiguous_visible_actor = (visible_finesse_actors.len() > 1)
            .then(|| visible_finesse_actors.last().map(|(actor, _)| *actor))
            .flatten();
        for distance in 0..search_len {
            let candidate_index = (actor_index + distance) % hands.len();
            let actor = PlayerId::from_index(candidate_index);
            if (target == actor && !recipient_can_self_finesse) || giver == actor {
                continue;
            }
            let gotten = promptable_before_clue
                .union(invisibly_clued)
                .copied()
                .collect::<CardSet>();
            let unclued = hands[candidate_index]
                .iter()
                .rev()
                .copied()
                .filter(|card| {
                    !gotten.contains(card) && !scheduled_cards.contains(card) && *card != focus
                })
                .collect::<Vec<_>>();
            if unclued.first().is_some_and(|card| {
                visible_reverse_candidate_was_just_declined(
                    view,
                    turn,
                    actor,
                    *card,
                    expected,
                    allow_blind_reverse_empathy,
                )
            }) {
                continue;
            }
            let cards = if let Some(card) = elimination_card_for(actor) {
                // Elimination changes this actor's Finesse position, not
                // the validity of the whole clue. Select before checking
                // visibility so a wrong selected card cannot be skipped.
                (!scheduled_cards.contains(&card)
                    && (actor == view.observer || view.identity(card) == Some(expected)))
                .then_some(card)
                .into_iter()
                .collect()
            } else if rule_enabled(profile, HGroupRuleId::SpecialFinesses) {
                if actor == view.observer {
                    if giver == view.observer {
                        unclued
                            .iter()
                            .position(|card| {
                                IdentitySet::from_facts(facts[card.index()])
                                    == IdentitySet::singleton(expected)
                            })
                            .map_or_else(Vec::new, |position| unclued[..=position].to_vec())
                    } else {
                        // In a multi-rank sequence, each rank begins at
                        // one finesse position. If that position is a lie,
                        // the intervening Fix advances this obligation to
                        // the next position. The final rank may still be a
                        // normal layered finesse with several candidates.
                        let current_len = if offset.saturating_add(1) < connection_count {
                            1
                        } else {
                            unclued.len()
                        };
                        unclued[..current_len.min(unclued.len())].to_vec()
                    }
                } else {
                    unclued
                        .iter()
                        .position(|card| view.identity(*card) == Some(expected))
                        .filter(|position| {
                            // Visibility alone does not make a connector
                            // eligible. It must be on Finesse Position, or
                            // reachable through successful layered plays.
                            // An unplayable intervening card cannot make
                            // the observer defer their own blind play.
                            // A separately planned Fix may remove a lie
                            // component; mere visibility cannot invent it.
                            // https://hanabi.github.io/beginner/finesse/#finesse-position
                            // https://hanabi.github.io/level-5/#the-layered-finesse
                            let mut heights = stack_heights;
                            unclued[..*position].iter().all(|card| {
                                sight_of(view, *card).is_seen_as(|identity| {
                                    if !is_playable_at(heights, identity) {
                                        return required_fix.is_some_and(|fix| {
                                            fix.target == actor && fix.focus == *card
                                        });
                                    }
                                    heights[identity.suit.index()] = identity.rank.number();
                                    true
                                })
                            })
                        })
                        .map_or_else(Vec::new, |position| unclued[..=position].to_vec())
                }
            } else if actor == view.observer && giver == view.observer {
                unclued
                    .first()
                    .copied()
                    .filter(|card| {
                        IdentitySet::from_facts(facts[card.index()])
                            == IdentitySet::singleton(expected)
                    })
                    .into_iter()
                    .collect()
            } else {
                unclued.first().copied().into_iter().collect()
            };
            if !cards.is_empty() {
                if ambiguous_visible_actor.is_some_and(|chosen| chosen != candidate_index)
                    && cards.len() == 1
                    && cards
                        .first()
                        .is_some_and(|card| view.identity(*card) == Some(expected))
                {
                    continue;
                }
                if actor == view.observer && giver != view.observer {
                    // From the possible blind player's perspective their
                    // own identities are unknown. Prefer a later, visible
                    // connector when one exists: under Ambiguous Finesse,
                    // the earlier player trusts that the clue is directed
                    // at the teammate whose connection they can see.
                    unknown_observer_fallback.get_or_insert((
                        actor,
                        cards,
                        HGroupConnectionKind::Finesse,
                    ));
                    continue;
                }
                found = Some((actor, cards, HGroupConnectionKind::Finesse));
                break;
            }
        }
        if found.is_none()
            && let Some((actor, cards, kind)) = unknown_observer_fallback
        {
            found = Some((actor, cards, kind));
        }
        found
    }
}

/// Extends an already queued Finesse when a later clue demonstrates playable
/// cards in front of its current Finesse Position.
///
/// [Layered Finesse](https://hanabi.github.io/level-5/#the-layered-finesse)
/// semantics are cumulative: the old connector remains due, but each visible
/// playable card in front of it must now be played first. Treating the queued
/// identity as an unconditional reason to skip connection scheduling loses
/// precisely this kind of higher-efficiency follow-up.
#[allow(clippy::too_many_arguments)]
fn extend_queued_finesse_with_playable_layers(
    view: &PlayerView,
    giver: PlayerId,
    target: PlayerId,
    expected: Card,
    hands: &[Vec<CardId>],
    promptable_before_clue: &CardSet,
    invisibly_clued: &mut ProvenancedCardSet,
    stack_heights: [u8; 5],
    pending: &mut ConnectionManager,
    turn: u32,
) -> Option<ConnectionObligation> {
    let connection = pending
        .active()
        .find(|connection| {
            connection.expected == expected && connection.kind == HGroupConnectionKind::Finesse
        })?
        .clone();
    let current_position = *connection.cards.first()?;
    let gotten = promptable_before_clue
        .union(invisibly_clued)
        .copied()
        .collect::<CardSet>();
    let player_count = hands.len();
    let queued_distance = giver.seat_distance(connection.actor, player_count);
    let nearer_visible_connector = (1..queued_distance).any(|distance| {
        let player = giver.seat_after(distance, player_count);
        player != target
            && finesse_position_id(&hands[player.index()], &gotten, 0)
                .is_some_and(|card| view.identity(card) == Some(expected))
    });
    if nearer_visible_connector {
        return None;
    }
    let mut layers = Vec::new();
    let mut reached_current_position = false;
    for card in hands[connection.actor.index()].iter().rev().copied() {
        if card == current_position {
            reached_current_position = true;
            break;
        }
        if gotten.contains(&card) {
            continue;
        }
        let identity = view.identity(card)?;
        if !is_playable_at(stack_heights, identity) {
            return None;
        }
        layers.push(card);
    }
    if !reached_current_position || layers.is_empty() {
        return None;
    }
    invisibly_clued.extend_from(
        EffectSource::Promise(connection.promise),
        layers.iter().copied(),
    );
    pending.prepend_layers(turn, connection.promise, &layers)
}

/// A card awaiting a Finesse for another identity (as any of its candidates)
/// cannot be the observer's unseen Reverse Prompt.
/// <https://hanabi.github.io/level-5/#the-queued-finesse>
fn finessed_for_another_identity(
    pending: &ConnectionManager,
    card: CardId,
    expected: Card,
) -> bool {
    pending.iter().any(|connection| {
        connection.kind == HGroupConnectionKind::Finesse
            && connection.cards.contains(&card)
            && connection.expected != expected
    })
}

/// The observer's own clued card is a Reverse Prompt when no other hand
/// shows the connecting identity: they cannot be waiting on anyone else.
/// A modelled view with an unknown face elsewhere proves nothing.
/// <https://hanabi.github.io/level-2/#the-reverse-finesse>
fn observer_must_hold_reverse_connector(
    view: &PlayerView,
    turn: u32,
    hands: &[Vec<CardId>],
    facts: &[ClueFacts],
    card: CardId,
    expected: Card,
) -> bool {
    facts[card.index()].allows(expected)
        && HistoricalView::new(view, turn).has_unseen_copy(expected, hands)
        && hands.iter().enumerate().all(|(player, hand)| {
            // Another player's card is hidden from this observer only in a
            // modelled view, where it belongs to the forecaster. The observer
            // really sees it; under Prompt precedence an unseen card cannot
            // outrank the observer's own clued connector, so only a visible
            // copy breaks the elimination.
            // <https://hanabi.github.io/level-2/#the-prompt>
            player == view.observer.index()
                || hand
                    .iter()
                    .all(|other| sight_of(view, *other).may_be(|identity| identity != expected))
        })
}

/// Whether the observer may infer that their own unknown Finesse Position is
/// the otherwise-unaccounted connector in a Reverse Finesse.
///
/// This empathy inference is actionable only for the player whose turn it is.
/// Receiving another clue does not erase an earlier connection. In particular,
/// a delayed clue can occupy this player's future while they fulfill a Reverse
/// Finesse now. Ordinary active connections retain precedence in `replay_h_group`;
/// Fixes and cancellations are handled by the connection lifecycle.
/// <https://hanabi.github.io/level-2/#the-reverse-finesse>
pub(super) fn blind_reverse_finesse_is_eligible(
    view: &PlayerView,
    giver: PlayerId,
    allow_blind_reverse_empathy: bool,
) -> bool {
    allow_blind_reverse_empathy && giver != view.observer && view.observer == view.current_player
}

/// In an Ambiguous Reverse Finesse, a visible player who clues instead of
/// taking their apparent blind play demonstrates that the connector is in a
/// later player's hidden hand. The acting recipient may therefore use the
/// blind-reverse empathy branch rather than continuing to trust the visible
/// duplicate. This is intentionally limited to the immediately preceding
/// clue: older actions need their own connection-lifecycle evidence.
/// <https://hanabi.github.io/level-5/#the-ambiguous-finesse>
fn visible_reverse_candidate_was_just_declined(
    view: &PlayerView,
    connection_turn: u32,
    actor: PlayerId,
    card: CardId,
    expected: Card,
    allow_blind_reverse_empathy: bool,
) -> bool {
    allow_blind_reverse_empathy
        && actor != view.observer
        && view.observer == view.current_player
        && view.hands[actor.index()]
            .iter()
            .any(|candidate| candidate.id == card)
        && view.play_stacks[expected.suit.index()].len() < usize::from(expected.rank.number())
        && view.history.last().is_some_and(|entry| {
            entry.turn > connection_turn
                && matches!(entry.event, ObservedEvent::Clued { giver, .. } if giver == actor)
        })
}

fn convention_focus_is_live_identity(
    card: CardId,
    expected: Card,
    view: &PlayerView,
    clues: &[HGroupClueInterpretation],
    already_playing: &CardSet,
    stack_heights: [u8; 5],
    allow_ambiguous_owned_identity: bool,
) -> bool {
    let Some(clue) = clues.iter().rev().find(|clue| clue.focus == card) else {
        return false;
    };
    let mut live = clue
        .play_identities
        .iter()
        .filter(|identity| identity.rank.number() > stack_heights[identity.suit.index()])
        .collect::<IdentitySet>();
    for other in already_playing
        .iter()
        .copied()
        .filter(|other| *other != card)
    {
        let claimed = view.identity(other).or_else(|| {
            let clue = clues.iter().rev().find(|clue| clue.focus == other)?;
            let identities = clue
                .play_identities
                .iter()
                .filter(|identity| identity.rank.number() > stack_heights[identity.suit.index()])
                .collect::<IdentitySet>();
            identities.single()
        });
        if let Some(claimed) = claimed {
            live = live.without(IdentitySet::singleton(claimed));
        }
    }
    live == IdentitySet::singleton(expected)
        || (allow_ambiguous_owned_identity && live.contains(expected))
}

pub(super) fn pending_card_allows_identity(
    pending: &ConnectionManager,
    convention_facts: &ConventionFacts,
    card: CardId,
    identity: Card,
    stack_heights: [u8; 5],
) -> bool {
    // A Fix retracts the card's former Play meaning. Until a later Play clue
    // explicitly reactivates that card, it cannot become a Prompt merely
    // because its physical clues still allow the connecting identity. This is
    // essential for Reverse Finesses: the recipient must ignore an older
    // fixed card before looking for the visible connector in a later hand.
    // Source: https://hanabi.github.io/level-2/#the-reverse-finesse
    if convention_facts.fixed_cards().contains(&card) {
        return false;
    }
    let is_conditional_connection =
        |source: HGroupMoveKind| source.is_connection() || source.is_bluff();
    let mut hard_claims = convention_facts.identity_claims().iter().filter(|claim| {
        claim.relation == IdentityClaimRelation::Each
            && claim.cards.contains(&card)
            && !is_conditional_connection(claim.source)
    });
    if hard_claims.clone().any(|claim| claim.identity == identity) {
        // A later conditional connection cannot erase an identity already
        // established by a direct clue or another hard convention fact.
        return true;
    }
    let conflicts_with_hard_claim = hard_claims.any(|claim| claim.identity != identity);
    !conflicts_with_hard_claim
        && !convention_facts
            .excluded_identities(card)
            .contains(identity)
        && !pending.iter().any(|connection| {
            connection.cards.len() == 1
                && connection.cards.contains(&card)
                && connection.expected != identity
                && !is_playable_at(stack_heights, identity)
        })
}

pub(super) fn replay_identity_is_queued(
    view: &PlayerView,
    replay: &HGroupState,
    identity: Card,
) -> bool {
    let identity_is_still_useful =
        usize::from(identity.rank.number()) > view.play_stacks[identity.suit.index()].len();
    let card_is_still_held = |card: CardId| {
        view.hands
            .iter()
            .any(|hand| hand.iter().any(|candidate| candidate.id == card))
    };
    replay.pending_connections.identity_is_queued(identity)
        || replay.cards.already_playing.iter().any(|card| {
            view.identity(*card) == Some(identity)
                || replay.clues.iter().rev().any(|clue| {
                    clue.focus == *card && clue.focus_identities == IdentitySet::singleton(identity)
                })
        })
        || (identity_is_still_useful
            && replay.clues.iter().any(|clue| {
                clue.non_focus_identities.iter().any(|(card, identities)| {
                    card_is_still_held(*card) && *identities == IdentitySet::singleton(identity)
                })
            }))
}
