//! Clue-time ("snapshot") readings: what a clue meant when it was given,
//! judged from the hands, clue facts and promises of that moment rather than
//! from a finished replay. The history reducer calls these while it builds
//! the replay. `claims.rs` answers the matching questions about exact
//! identity claims, both for a finished replay (`IdentityClaims`) and at clue
//! time (`claimed_identities_at_clue`).

use super::super::blind_reverse_finesse_is_eligible;
use super::{
    Card, CardId, CardSet, Clue, ClueFacts, ConnectionManager, ConventionFacts, HGroupProfile,
    HGroupRuleId, HistoricalHands, HistoricalView, IdentitySet, PlayerId, PlayerView, Rank, chop,
    elimination_finesse_connection, is_playable_at, loaded_plan, pending_card_allows_identity,
    rule_enabled,
};
use hanabi_core::IDENTITY_COUNT;

/// The pre-clue position a snapshot reading is judged against: who gave the
/// clue to whom, and what every player had been promised before it.
#[derive(Clone, Copy)]
pub(in crate::h_group) struct SnapshotContext<'a> {
    pub(in crate::h_group) profile: HGroupProfile,
    pub(in crate::h_group) giver: PlayerId,
    pub(in crate::h_group) target: PlayerId,
    pub(in crate::h_group) focus: CardId,
    pub(in crate::h_group) view: &'a PlayerView,
    pub(in crate::h_group) hands: &'a [Vec<CardId>],
    pub(in crate::h_group) facts: &'a [ClueFacts],
    /// The cards that were Promptable before the clue.
    pub(in crate::h_group) gotten: &'a CardSet,
    pub(in crate::h_group) already_playing: &'a CardSet,
    pub(in crate::h_group) pending_connections: &'a ConnectionManager,
    pub(in crate::h_group) convention_facts: &'a ConventionFacts,
    pub(in crate::h_group) chop_moved: &'a CardSet,
    pub(in crate::h_group) stack_heights: [u8; 5],
    pub(in crate::h_group) allow_blind_reverse_empathy: bool,
}

#[allow(clippy::too_many_arguments)]
pub(in crate::h_group) fn snapshot_play_identities(
    cx: &SnapshotContext<'_>,
    identities: IdentitySet,
    historical_turn: u32,
) -> IdentitySet {
    let SnapshotContext {
        profile,
        target,
        focus,
        view,
        hands,
        facts,
        gotten,
        stack_heights,
        ..
    } = *cx;
    // `gotten` must describe the pre-clue Promptable cards. Cards first
    // touched by the clue being interpreted cannot simultaneously serve as
    // lower connectors for its focus: a Prompt must have been clued already.
    // https://hanabi.github.io/level-1/#the-prompt
    // A recipient with no direct-play alternative may supply the one missing
    // connector from their own Finesse Position. This must also survive a
    // nested perspective in which an external player's hand is hidden.
    // https://hanabi.github.io/level-2/#the-self-finesse
    let self_finesse_possible = target == view.observer
        && rule_enabled(profile, HGroupRuleId::BasicMoves)
        && !identities
            .iter()
            .any(|identity| identity.rank.number() == stack_heights[identity.suit.index()] + 1);
    let connected = identities
        .iter()
        .filter(|identity| {
            snapshot_playable(cx, *identity, &HistoricalView::new(view, historical_turn))
        })
        .collect::<IdentitySet>();
    // Prompts take precedence over Finesses, and Occam's Razor prefers the
    // meaning with the fewest blind plays. The Self-Finesse fallback is only
    // for a clue with no otherwise connected meaning (p4v0s1 #28); it must not
    // add a blind-play alternative beside a Prompt such as Donald's clued
    // purple 3 for Bob's 4 in p4v0s1 #17.
    // https://hanabi.github.io/level-1/#the-prompt
    // https://hanabi.github.io/level-15/#interaction-between-bobs-truth-principle-and-occams-razor
    if !connected.is_empty() || !self_finesse_possible {
        return connected;
    }
    identities
        .iter()
        .filter(|identity| {
            identity.rank.number() == stack_heights[identity.suit.index()] + 2
                && hands[target.index()]
                    .iter()
                    .rev()
                    .copied()
                    .find(|card| *card != focus && !gotten.contains(card))
                    .is_some_and(|card| {
                        facts[card.index()].allows(Card::new(
                            identity.suit,
                            Rank::from_number(stack_heights[identity.suit.index()] + 1)
                                .expect("the identity is two ranks above its stack"),
                        ))
                    })
        })
        .collect()
}

fn snapshot_playable(
    cx: &SnapshotContext<'_>,
    identity: Card,
    historical_view: &HistoricalView<'_>,
) -> bool {
    let SnapshotContext {
        profile,
        giver,
        target,
        focus,
        view,
        hands,
        facts,
        gotten,
        already_playing,
        pending_connections,
        convention_facts,
        chop_moved,
        stack_heights,
        ..
    } = *cx;
    let height = usize::from(stack_heights[identity.suit.index()]);
    let rank = usize::from(identity.rank.number());
    if rank <= height {
        return false;
    }
    if rule_enabled(profile, HGroupRuleId::Extras)
        && loaded_plan(
            view,
            Some(HistoricalHands {
                hands,
                facts,
                view: historical_view,
            }),
            giver,
            target,
            focus,
            identity,
            gotten,
            already_playing,
            pending_connections,
            stack_heights,
        )
        .is_some()
    {
        return true;
    }
    if rank == height + 1 {
        return true;
    }
    let missing = identity
        .connectors(stack_heights[identity.suit.index()])
        .filter(|needed| {
            let accounted = snapshot_accounted(*needed, focus, view, hands, facts, gotten)
                && giver_can_rely_on_connector(cx, *needed);
            !pending_connections.identity_is_queued(*needed) && !accounted
        })
        .collect::<Vec<_>>();
    if missing.is_empty() {
        return true;
    }
    let [connector] = missing.as_slice() else {
        return false;
    };
    if snapshot_accounted(*connector, focus, view, hands, facts, gotten)
        && giver_can_rely_on_connector(cx, *connector)
    {
        return true;
    }

    snapshot_connection_exists(cx, *connector)
        || (rule_enabled(profile, HGroupRuleId::Elimination)
            && elimination_finesse_connection(
                view,
                hands,
                Some(facts),
                Some(historical_view),
                convention_facts,
                chop_moved,
                focus,
                *connector,
            )
            .is_some())
}

/// A giver can only promise a delayed play through a clued card they know
/// about. Every other player's clued connector is visible to them. One in
/// their own hand counts only when they know what it is: it is already
/// promised to play, a convention fixed its identity, or its clues leave one
/// useful identity they cannot see elsewhere.
///
/// p4v0s3 #20 (user's line): Cathy clues 3 to Alice while holding green 2
/// under a bare 2 clue (red 2, green 2 or blue 2 to her). She cannot be
/// promising green 3 through it, so Alice reads purple 3 and plays it.
fn giver_can_rely_on_connector(cx: &SnapshotContext<'_>, identity: Card) -> bool {
    let SnapshotContext {
        giver,
        focus,
        view,
        hands,
        facts,
        gotten,
        already_playing,
        convention_facts,
        stack_heights,
        ..
    } = *cx;
    if giver == view.observer {
        return true;
    }
    let holders = hands
        .iter()
        .enumerate()
        .flat_map(|(player, hand)| hand.iter().map(move |card| (player, *card)))
        .filter(|(_, card)| {
            *card != focus && gotten.contains(card) && view.identity(*card) == Some(identity)
        })
        .collect::<Vec<_>>();
    if holders.is_empty() || holders.iter().any(|(player, _)| *player != giver.index()) {
        return true;
    }
    holders.iter().any(|(_, card)| {
        if already_playing.contains(card)
            || convention_facts.known_identity(*card) == Some(identity)
            // A colour clue on the card came with a play or a delayed play,
            // so its holder tracks it by suit. Only a bare rank clue (a
            // 2 Save, a 5 Save) leaves the suit open.
            || facts[card.index()].has_positive_clue(Clue::Suit(identity.suit))
        {
            return true;
        }
        let mut candidates =
            IdentitySet::from_facts(facts[card.index()])
                .iter()
                .filter(|candidate| {
                    let seen = view
                        .hands
                        .iter()
                        .enumerate()
                        .filter(|(player, _)| *player != giver.index())
                        .flat_map(|(_, hand)| hand.iter())
                        .filter(|held| held.identity == Some(*candidate))
                        .count()
                        + view
                            .discard_pile
                            .iter()
                            .filter(|(_, seen)| seen == candidate)
                            .count();
                    candidate.rank.number() > stack_heights[candidate.suit.index()]
                        && seen < usize::from(candidate.rank.copies())
                });
        candidates.next() == Some(identity) && candidates.next().is_none()
    })
}

#[allow(clippy::too_many_arguments)]
fn snapshot_connection_exists(cx: &SnapshotContext<'_>, expected: Card) -> bool {
    let SnapshotContext {
        profile,
        giver,
        target,
        focus,
        view,
        hands,
        gotten,
        already_playing,
        stack_heights,
        ..
    } = *cx;
    let first_actor = giver.next_player(hands.len());
    let ordinary_search_len = if rule_enabled(profile, HGroupRuleId::BasicMoves) {
        first_actor.seat_distance(target, hands.len()) + 1
    } else {
        1
    };
    // A newly touched delayed focus normally searches only through its
    // recipient. A Level-2 Reverse Finesse is the exception: when the
    // recipient can see the exact connector in a later player's immediate
    // Finesse Position, the connection deliberately wraps past them. Keep
    // this snapshot test aligned with `schedule_connection`; previously only
    // candidate validation knew about this exception, so a clue could be
    // admitted as a Reverse Finesse but replayed as a Stall.
    // Source: https://hanabi.github.io/level-2/#the-reverse-finesse
    let direct_reverse_finesse = rule_enabled(profile, HGroupRuleId::BasicMoves)
        && snapshot_direct_reverse_finesse_exists(
            cx,
            expected,
            first_actor,
            ordinary_search_len,
            rule_enabled(profile, HGroupRuleId::SpecialFinesses),
        );
    let search_len = if direct_reverse_finesse {
        hands.len()
    } else {
        ordinary_search_len
    };
    let player_order = (0..search_len)
        .map(|distance| first_actor.seat_after(distance, hands.len()).index())
        .collect::<Vec<_>>();

    // Prompts take precedence over Finesses even when the prompted player is
    // later in turn order. This is the same ordering used when the connection
    // obligations are materialized by `schedule_connection` below.
    if snapshot_prompt_exists(cx, expected, &player_order) {
        return true;
    }

    let layered = rule_enabled(profile, HGroupRuleId::SpecialFinesses);
    let mut unknown_observer_finesse = false;
    for actor_index in player_order {
        if actor_index == target.index() || actor_index == giver.index() {
            continue;
        }
        let unclued = hands[actor_index]
            .iter()
            .rev()
            .copied()
            .filter(|card| {
                *card != focus && !gotten.contains(card) && !already_playing.contains(card)
            })
            .collect::<Vec<_>>();
        if unclued.is_empty() {
            continue;
        }
        if actor_index == view.observer.index() && giver != view.observer {
            unknown_observer_finesse = true;
            continue;
        }
        if super::finesse_reaches(
            unclued.iter().map(|card| view.identity(*card)),
            expected,
            layered,
            stack_heights,
        ) {
            return true;
        }
    }
    unknown_observer_finesse
}

#[allow(clippy::too_many_arguments)]
fn snapshot_prompt_exists(
    cx: &SnapshotContext<'_>,
    expected: Card,
    player_order: &[usize],
) -> bool {
    let SnapshotContext {
        giver,
        focus,
        view,
        hands,
        facts,
        gotten,
        already_playing,
        pending_connections,
        convention_facts,
        stack_heights,
        ..
    } = *cx;
    let mut unknown_observer_prompt = false;
    for &actor_index in player_order {
        if actor_index == giver.index() {
            continue;
        }
        let candidates = hands[actor_index]
            .iter()
            .rev()
            .copied()
            .filter(|card| {
                *card != focus
                    && gotten.contains(card)
                    && !already_playing.contains(card)
                    && pending_card_allows_identity(
                        pending_connections,
                        convention_facts,
                        *card,
                        expected,
                        stack_heights,
                    )
                    && facts[card.index()].allows(expected)
            })
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            continue;
        }
        if actor_index == view.observer.index() && giver != view.observer {
            unknown_observer_prompt = true;
            continue;
        }
        if super::prompt_reaches(
            &candidates,
            |card| view.identity(card) == Some(expected),
            |card| {
                view.identity(card).map_or_else(
                    || {
                        IdentitySet::from_facts(facts[card.index()])
                            .all_nonempty(|identity| is_playable_at(stack_heights, identity))
                    },
                    |identity| is_playable_at(stack_heights, identity),
                )
            },
        ) {
            return true;
        }
    }
    unknown_observer_prompt
}

#[allow(clippy::too_many_arguments)]
fn snapshot_direct_reverse_finesse_exists(
    cx: &SnapshotContext<'_>,
    expected: Card,
    first_actor: PlayerId,
    ordinary_search_len: usize,
    layered: bool,
) -> bool {
    let SnapshotContext {
        giver,
        target,
        focus,
        view,
        hands,
        facts,
        gotten,
        already_playing,
        stack_heights,
        allow_blind_reverse_empathy,
        ..
    } = *cx;
    let finesse_candidates = (ordinary_search_len..hands.len())
        .filter_map(|distance| {
            let actor_index = first_actor.seat_after(distance, hands.len()).index();
            (actor_index != target.index() && actor_index != giver.index())
                .then(|| {
                    let cards = hands[actor_index]
                        .iter()
                        .rev()
                        .copied()
                        .filter(|card| {
                            *card != focus
                                && !gotten.contains(card)
                                && !already_playing.contains(card)
                        })
                        .collect::<Vec<_>>();
                    (!cards.is_empty()).then_some((actor_index, cards))
                })
                .flatten()
        })
        .collect::<Vec<_>>();
    // Unlike `finesse_reaches`, this walk skips a card it cannot place or
    // that would not play, rather than stopping there.
    let visible = finesse_candidates.iter().any(|(actor_index, cards)| {
        let mut simulated = stack_heights;
        cards.iter().enumerate().any(|(position, card)| {
            let identity = view.identity(*card).or_else(|| {
                (*actor_index == view.observer.index() && facts[card.index()].pins(expected))
                    .then_some(expected)
            });
            let Some(identity) = identity else {
                return false;
            };
            if identity == expected {
                return position == 0 || layered;
            }
            if !layered || !is_playable_at(simulated, identity) {
                return false;
            }
            simulated[identity.suit.index()] = identity.rank.number();
            false
        })
    });
    visible
        || (blind_reverse_finesse_is_eligible(view, giver, allow_blind_reverse_empathy)
            && finesse_candidates.iter().any(|(actor_index, cards)| {
                cards.first().is_some_and(|card| {
                    *actor_index == view.observer.index() && facts[card.index()].allows(expected)
                })
            }))
}

pub(in crate::h_group) fn snapshot_accounted(
    identity: Card,
    excluded: CardId,
    view: &PlayerView,
    hands: &[Vec<CardId>],
    facts: &[ClueFacts],
    gotten: &CardSet,
) -> bool {
    hands.iter().flatten().copied().any(|card| {
        card != excluded
            && gotten.contains(&card)
            && if hands[view.observer.index()].contains(&card) {
                facts[card.index()].allows(identity)
            } else {
                view.identity(card) == Some(identity)
            }
    })
}

#[allow(clippy::too_many_arguments)]
pub(in crate::h_group) fn snapshot_save_identities(
    identities: IdentitySet,
    clue: Clue,
    giver: PlayerId,
    focus: CardId,
    focus_was_chop: bool,
    eight_clue_save: bool,
    view: &PlayerView,
    hands: &[Vec<CardId>],
    gotten: &CardSet,
    _play_identities: IdentitySet,
    stack_heights: [u8; 5],
    discarded: [u8; IDENTITY_COUNT],
) -> IdentitySet {
    if !focus_was_chop && !eight_clue_save {
        return IdentitySet::default();
    }
    let chops = hands
        .iter()
        .map(|hand| chop(hand, gotten))
        .collect::<Vec<_>>();
    identities
        .iter()
        .filter(|identity| {
            // No Save interpretation can protect a rank already on its stack.
            if identity.rank.number() <= stack_heights[identity.suit.index()] {
                return false;
            }
            if eight_clue_save {
                // The event compiler has already removed secured identities
                // using its historical perspective. Do not consult later
                // revealed faces here to repeat that accounting.
                return true;
            }
            match clue {
                Clue::Rank(Rank::Five) => identity.rank == Rank::Five,
                // The rank is above its stack, checked above.
                Clue::Rank(Rank::Two) if identity.rank == Rank::Two => {
                    snapshot_two_save_allowed(view, hands, giver, focus, *identity, &chops)
                }
                _ => {
                    identity.rank != Rank::Five
                    // A critical card on chop is a Save even when a delayed
                    // finesse line could eventually play it. Only an
                    // immediately playable focus takes Play precedence.
                    && !is_playable_at(stack_heights, *identity)
                    && discarded[identity.index()] + 1 == identity.rank.copies()
                    && !hands.iter().flatten().copied().any(|card| {
                        card != focus && view.identity(card) == Some(*identity)
                    })
                }
            }
        })
        .collect()
}

fn snapshot_two_save_allowed(
    view: &PlayerView,
    hands: &[Vec<CardId>],
    giver: PlayerId,
    focus: CardId,
    identity: Card,
    chops: &[Option<CardId>],
) -> bool {
    let visible = hands
        .iter()
        .enumerate()
        .filter(|(player, _)| *player != giver.index())
        .flat_map(|(_, hand)| hand)
        .copied()
        .filter(|card| *card != focus && view.identity(*card) == Some(identity))
        .collect::<Vec<_>>();
    visible.is_empty() || visible.iter().all(|card| chops.contains(&Some(*card)))
}

#[allow(clippy::too_many_arguments)]
pub(in crate::h_group) fn snapshot_good_touch_identities(
    card: CardId,
    identities: IdentitySet,
    view: &PlayerView,
    hands: &[Vec<CardId>],
    gotten: &CardSet,
    stack_heights: [u8; 5],
    discarded: [u8; IDENTITY_COUNT],
) -> IdentitySet {
    identities
        .iter()
        .filter(|identity| {
            let rank = identity.rank.number();
            rank > stack_heights[identity.suit.index()]
                && identity
                    .connectors(stack_heights[identity.suit.index()])
                    .all(|lower| discarded[lower.index()] < lower.rank.copies())
                && !hands.iter().flatten().copied().any(|candidate| {
                    candidate != card
                        && gotten.contains(&candidate)
                        && view.identity(candidate) == Some(*identity)
                })
        })
        .collect()
}
