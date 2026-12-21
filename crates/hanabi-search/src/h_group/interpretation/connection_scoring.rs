//! Scoring a Play Clue's connection: whether the Prompts and Finesses its
//! delayed focus needs exist, and what the clue is worth.

use super::{
    Card, CardId, CardSet, Clue, ClueFacts, ConnectionManager, ConventionFacts,
    HGroupCardInference, HGroupMoveKind, HGroupProfile, HGroupRuleId, HGroupState, HistoricalView,
    IdentitySet, ObservedCard, PlayerId, PlayerView, Rank, RequiredFix, clue_score,
    is_eventually_useful, is_playable_at, is_playable_now, rule_enabled,
};

/// Score added per already-known trash card a Play Clue also touches.
const KNOWN_TRASH_COLLATERAL_BONUS: u16 = 80;

/// The pre-clue promises a Play Clue's connection is scored against.
#[derive(Clone, Copy)]
pub(super) struct ConnectionScoreContext<'a> {
    pub(super) view: &'a PlayerView,
    pub(super) profile: HGroupProfile,
    pub(super) fixed_cards: &'a CardSet,
    /// The cards a Prompt may land on.
    pub(super) explicitly_clued: &'a CardSet,
    pub(super) already_playing: &'a CardSet,
    pub(super) pending_connections: &'a ConnectionManager,
    pub(super) convention_facts: &'a ConventionFacts,
    pub(super) chop_moved: &'a CardSet,
    pub(super) convention_cards: &'a [HGroupCardInference],
}

impl<'a> ConnectionScoreContext<'a> {
    /// The replay's own promises: its explicitly clued and already-playing
    /// cards, fixes, connections and notes.
    pub(super) fn from_replay(
        view: &'a PlayerView,
        profile: HGroupProfile,
        replay: &'a HGroupState,
        convention_cards: &'a [HGroupCardInference],
    ) -> Self {
        Self {
            view,
            profile,
            fixed_cards: replay.cards.facts.fixed_cards(),
            explicitly_clued: &replay.cards.explicitly_clued,
            already_playing: &replay.cards.already_playing,
            pending_connections: &replay.pending_connections,
            convention_facts: &replay.cards.facts,
            chop_moved: &replay.cards.chop_moved,
            convention_cards,
        }
    }
}

#[expect(clippy::too_many_arguments)]
pub(super) fn play_clue_score(
    cx: &ConnectionScoreContext<'_>,
    target: PlayerId,
    focus: CardId,
    focus_identity: Card,
    clue: Clue,
    newly_touched: &[CardId],
    clue_touched: &[CardId],
    invalidated_focuses: &CardSet,
) -> Option<u16> {
    let ConnectionScoreContext {
        view,
        profile,
        explicitly_clued,
        fixed_cards,
        already_playing,
        ..
    } = *cx;
    let trash_collateral = known_trash_collateral(view, focus, focus_identity, clue, newly_touched);
    // A fill-in on an existing play creates no new Play Clue. Let the
    // advanced classifier handle lawful Stall/Fill-In meanings instead.
    // https://hanabi.github.io/level-6/#the-tempo-clue
    if newly_touched.is_empty()
        && clue_touched
            .iter()
            .all(|card| already_playing.contains(card))
    {
        return None;
    }
    // Good Touch is validated over compiled effects at the common boundary.
    let height = view.play_stacks[focus_identity.suit.index()].len();
    let rank = usize::from(focus_identity.rank.number());
    if rank <= height {
        return None;
    }
    if target == view.current_player.next_player(view.hands.len()) && rank > height + 1 {
        let lower_touches = newly_touched
            .iter()
            .copied()
            .filter(|card| {
                crate::h_group::sight_of(view, *card).is_seen_as(|connector| {
                    connector.suit == focus_identity.suit
                        && usize::from(connector.rank.number()) > height
                        && connector.rank.number() < focus_identity.rank.number()
                })
            })
            .collect::<Vec<_>>();
        if !lower_touches.is_empty() {
            let compiled = crate::h_group::prospective::compiled_prospective_clue(
                view,
                profile,
                target,
                clue,
                clue_touched,
            );
            // A genuinely new connector still needs an Out-of-Order Fix.
            // Recipient-known trash is not a connector: use the same compiled
            // owner knowledge as common Good Touch validation, not its face.
            if !compiled
                .as_ref()
                .and_then(|c| c.projection(target))
                .is_some_and(|after| {
                    lower_touches
                        .iter()
                        .all(|card| after.knows_trash(*card, explicitly_clued))
                })
            {
                return None;
            }
        }
    }
    let base = if rank == height + 1 {
        clue_score::DIRECT_PLAY
    } else {
        delayed_connection_score(
            cx,
            target,
            focus,
            focus_identity,
            fixed_cards.contains(&focus) || invalidated_focuses.contains(&focus),
        )?
    };
    // Good Touch: a newly touched card that duplicates a card someone else
    // already has clued is a card the team must not play. It counts against
    // the clue instead of for it, so the clean clue on the same focus wins.
    // https://hanabi.github.io/level-1/#good-touch-principle
    let duplicated = newly_touched
        .iter()
        .filter(|card| {
            **card != focus
                && view.identity(**card).is_some_and(|identity| {
                    is_eventually_useful(view, identity)
                        && view.hands.iter().flatten().any(|other| {
                            other.id != **card
                                && explicitly_clued.contains(&other.id)
                                && !fixed_cards.contains(&other.id)
                                && view.identity(other.id) == Some(identity)
                        })
                })
        })
        .count();
    let duplicated = u16::try_from(duplicated).unwrap_or(0);
    let clean = u16::try_from(newly_touched.len())
        .unwrap_or(0)
        .saturating_sub(duplicated);
    Some(
        (base + 2 * clean).saturating_sub(2 * duplicated)
            + u16::from(matches!(clue, Clue::Suit(_)))
            + KNOWN_TRASH_COLLATERAL_BONUS
                .saturating_mul(u16::try_from(trash_collateral.len()).unwrap_or(u16::MAX)),
    )
}

fn known_trash_collateral(
    view: &PlayerView,
    focus: CardId,
    focus_identity: Card,
    clue: Clue,
    newly_touched: &[CardId],
) -> Vec<CardId> {
    if clue != Clue::Suit(focus_identity.suit)
        || focus_identity.rank != Rank::Five
        || !is_playable_now(view, focus_identity)
    {
        return Vec::new();
    }
    newly_touched
        .iter()
        .copied()
        .filter(|card| *card != focus)
        .filter(|card| {
            crate::h_group::sight_of(view, *card)
                .is_seen_as(|identity| !is_eventually_useful(view, identity))
        })
        .collect()
}

/// Selects the oldest eligible Elimination-noted card before considering its face.
/// All note sources materialize as Elimination claims; later draws are absent
/// from those claims. Skip Chop-Moved cards unless every candidate is moved.
/// Source: <https://hanabi.github.io/level-18/#the-elimination-finesse>
pub(in crate::h_group) fn elimination_finesse_card(
    actor: PlayerId,
    hand: &[CardId],
    focus: CardId,
    expected: Card,
    convention_facts: &ConventionFacts,
    chop_moved: &CardSet,
    allows: impl Fn(CardId) -> bool,
) -> Option<CardId> {
    let eligible = |card: CardId| {
        card != focus
            && allows(card)
            && convention_facts.identity_claims().iter().any(|claim| {
                claim.source == HGroupMoveKind::Elimination
                    && claim.target == Some(actor)
                    && claim.identity == expected
                    && claim.cards.contains(&card)
            })
    };
    hand.iter()
        .copied()
        .find(|card| eligible(*card) && !chop_moved.contains(card))
        .or_else(|| hand.iter().copied().find(|card| eligible(*card)))
}

/// Finds a visible or owner-relative Elimination connector for `expected`.
///
/// Elimination notes are disjunctive: the noted identity is somewhere among
/// the cards recorded by the original signal. A Finesse on the next card in
/// that suit promises the oldest still-possible noted card, skipping
/// Chop-Moved cards unless every remaining candidate is Chop-Moved.
#[expect(clippy::too_many_arguments)]
pub(in crate::h_group) fn elimination_finesse_connection(
    view: &PlayerView,
    hands: &[Vec<CardId>],
    clue_facts: Option<&[ClueFacts]>,
    historical: Option<&HistoricalView<'_>>,
    convention_facts: &ConventionFacts,
    chop_moved: &CardSet,
    focus: CardId,
    expected: Card,
) -> Option<(PlayerId, CardId, Card)> {
    let direct_facts = |card: CardId| {
        clue_facts.map_or_else(
            || {
                view.hands
                    .iter()
                    .flatten()
                    .find(|candidate| candidate.id == card)
                    .map_or_else(ClueFacts::default, |candidate| candidate.clues)
            },
            |facts| facts[card.index()],
        )
    };
    let visible_identity = |card: CardId| {
        historical.map_or_else(|| view.identity(card), |history| history.identity(card))
    };

    convention_facts
        .identity_claims()
        .iter()
        .rev()
        .find_map(|claim| {
            if claim.source != HGroupMoveKind::Elimination || claim.identity != expected {
                return None;
            }
            let player = claim.target?;
            let hand = hands.get(player.index())?;
            let promised = elimination_finesse_card(
                player,
                hand,
                focus,
                expected,
                convention_facts,
                chop_moved,
                |card| direct_facts(card).allows(expected),
            )?;
            (player == view.observer || visible_identity(promised) == Some(expected))
                .then_some((player, promised, expected))
        })
}

/// Whether an already-queued connector plays before `target` acts, counting
/// seats after the current giver up to and including the target. The giver's
/// own queued cards play only after this clue, so they do not count.
fn identity_plays_before_target(
    view: &PlayerView,
    target: PlayerId,
    already_playing: &CardSet,
    pending: &ConnectionManager,
    identity: Card,
) -> bool {
    let player_count = view.hands.len();
    let giver = view.current_player;
    let distance = |player: PlayerId| giver.seat_distance(player, player_count);
    let target_distance = distance(target);
    let acts_before_target = |player: PlayerId| {
        let distance = distance(player);
        distance != 0 && distance <= target_distance
    };
    let owner = |card: CardId| {
        view.hands
            .iter()
            .position(|hand| hand.iter().any(|candidate| candidate.id == card))
            .map(PlayerId::from_index)
    };
    pending
        .iter()
        .any(|connection| connection.expected == identity && acts_before_target(connection.actor))
        || already_playing.iter().any(|card| {
            view.identity(*card) == Some(identity) && owner(*card).is_some_and(acts_before_target)
        })
}

#[expect(clippy::too_many_lines)]
pub(super) fn delayed_connection_score(
    cx: &ConnectionScoreContext<'_>,
    target: PlayerId,
    focus: CardId,
    focus_identity: Card,
    focus_was_fixed: bool,
) -> Option<u16> {
    let ConnectionScoreContext {
        view,
        profile,
        fixed_cards,
        explicitly_clued,
        already_playing,
        pending_connections,
        convention_facts,
        chop_moved,
        convention_cards,
        ..
    } = *cx;
    let stack_height = view.stack_heights()[focus_identity.suit.index()];
    if focus_identity.rank.number() <= stack_height + 1
        || usize::from(stack_height) >= Rank::ALL.len()
    {
        return None;
    }
    let pending_wholly_queued = focus_identity
        .connectors(stack_height)
        .all(|needed| pending_connections.identity_is_queued(needed));
    let queued_score = || {
        // A queued predecessor that plays only after the recipient's next
        // turn still admits the delayed clue (Reverse Finesse timing), but
        // the recipient must wait a rotation: the clue then creates a single
        // later play and must not outrank an immediately playable Play Clue.
        // https://hanabi.github.io/beginner/delayed-play-clues
        let all_before_target = focus_identity.connectors(stack_height).all(|needed| {
            identity_plays_before_target(view, target, already_playing, pending_connections, needed)
        });
        if all_before_target {
            clue_score::QUEUED_DELAYED_PLAY
        } else {
            clue_score::DIRECT_PLAY
        }
    };
    if pending_wholly_queued {
        if explicitly_clued.contains(&focus) && !focus_was_fixed {
            // Every predecessor was already promised, so Good Touch would
            // make this already-gotten focus play without the fill-in. The
            // clue creates no action and fails Minimum Clue Value.
            // Source: https://hanabi.github.io/level-1/#minimum-clue-value-principle
            return None;
        }
        return Some(queued_score());
    }
    // Existing commitments remain part of the line even when the clue
    // touches several cards. Focus and collateral-touch validity are checked
    // separately; neither can erase an already-scheduled predecessor.
    // A delayed/Reverse Finesse may take more than one rotation. Existing
    // promises after the recipient's next turn still supply predecessors;
    // the recipient compiler, not candidate discovery, schedules the wait.
    // https://hanabi.github.io/level-2/#the-reverse-finesse
    let already_queued = |needed| {
        pending_connections.identity_is_queued(needed)
            || view
                .hands
                .iter()
                .flatten()
                .any(|card| already_playing.contains(&card.id) && card.identity == Some(needed))
            || view.hands[view.observer.index()].iter().any(|card| {
                explicitly_clued.contains(&card.id)
                    && convention_cards.iter().any(|note| {
                        note.card == card.id
                            && note.identity_status == crate::h_group::HGroupIdentityStatus::Settled
                            && note.identities == IdentitySet::singleton(needed)
                    })
            })
    };
    let first_unqueued = focus_identity
        .connectors(stack_height)
        .find(|needed| !already_queued(*needed));
    let Some(connector) = first_unqueued else {
        if explicitly_clued.contains(&focus) && !focus_was_fixed {
            // `already_playing` can account for every predecessor without a
            // pending connection record. As above, identifying an
            // already-gotten successor does not create a Prompt or any other
            // new play commitment.
            return None;
        }
        // A newly touched successor still creates a future play commitment
        // when its predecessor was already scheduled. Only an already-gotten
        // focus is a no-value fill-in, and that case returned above. This is
        // the distinction between a legal rank-2 clue that gets a fresh Red 2
        // behind a known Red 1 and an illegal reclue of an existing Red 3.
        return Some(queued_score());
    };
    // Already-promised plays advance the delayed line. Search for the first
    // genuinely missing connector instead of trying to create a duplicate
    // Prompt/Finesse for an identity the team is already committed to play.
    if rule_enabled(profile, HGroupRuleId::Extras)
        && loaded_plan(
            view,
            None,
            view.current_player,
            target,
            focus,
            focus_identity,
            explicitly_clued,
            already_playing,
            pending_connections,
            view.stack_heights(),
        )
        .is_some()
    {
        return Some(365);
    }
    let first = view.current_player.next_player(view.hands.len());
    let ordinary_search_len = if rule_enabled(profile, HGroupRuleId::BasicMoves) {
        first.seat_distance(target, view.hands.len()) + 1
    } else {
        1
    };
    let prompt_allows = |card: &ObservedCard, identity: Card| {
        !fixed_cards.contains(&card.id)
            && convention_facts
                .known_identity(card.id)
                .map_or_else(|| card.clues.allows(identity), |known| known == identity)
    };
    let finesse_connects = |player: usize, needed: Card| {
        let actor = PlayerId::from_index(player);
        let hand = &view.hands[player];
        let layout = hand.iter().map(|card| card.id).collect::<Vec<_>>();
        if rule_enabled(profile, HGroupRuleId::Elimination)
            && let Some(card) = elimination_finesse_card(
                actor,
                &layout,
                focus,
                needed,
                convention_facts,
                chop_moved,
                |id| {
                    hand.iter()
                        .any(|card| card.id == id && card.clues.allows(needed))
                },
            )
        {
            return !already_playing.contains(&card) && view.identity(card) == Some(needed);
        }
        visible_finesse_connects(
            view,
            hand,
            needed,
            focus,
            explicitly_clued,
            already_playing,
            rule_enabled(profile, HGroupRuleId::SpecialFinesses),
        )
    };
    let direct_reverse_connection = rule_enabled(profile, HGroupRuleId::BasicMoves)
        && (ordinary_search_len..view.hands.len()).any(|distance| {
            let player = first.seat_after(distance, view.hands.len()).index();
            if player == target.index() {
                return false;
            }
            let prompt = view.hands[player].iter().rev().any(|card| {
                card.id != focus
                    && explicitly_clued.contains(&card.id)
                    && !already_playing.contains(&card.id)
                    && prompt_allows(card, connector)
                    && card.identity == Some(connector)
            });
            let finesse = finesse_connects(player, connector);
            prompt || finesse
        });
    let search_len = if explicitly_clued.contains(&focus) || direct_reverse_connection {
        // A fill-in clue on an already gotten delayed card cannot make its
        // recipient play immediately. Its connection may therefore wrap
        // beyond that recipient, as in a Green-4 reclue that finesses the
        // following player's Green 2 and Green 3. A newly clued card also
        // wraps when the recipient can see the exact connector either on a
        // later player's visible Finesse Position (including playable layers
        // before the connector) or as an already-clued Prompt. This prevents
        // hidden layers from manufacturing a reverse line while preserving
        // recipient-visible Reverse and Layered Finesses.
        view.hands.len()
    } else {
        ordinary_search_len
    };
    let player_order = (0..search_len)
        .map(|distance| first.seat_after(distance, view.hands.len()).index())
        .collect::<Vec<_>>();
    let has_prompt = player_order.iter().copied().any(|player| {
        let candidates = view.hands[player]
            .iter()
            .rev()
            .filter(|card| {
                card.id != focus
                    && explicitly_clued.contains(&card.id)
                    && !already_playing.contains(&card.id)
                    && prompt_allows(card, connector)
            })
            .collect::<Vec<_>>();
        prompt_reaches(
            &candidates,
            |card| card.identity == Some(connector),
            |card| {
                card.identity
                    .is_some_and(|identity| is_playable_now(view, identity))
            },
        )
    });
    let has_finesse = !has_prompt
        && player_order
            .iter()
            .copied()
            .any(|player| player != target.index() && finesse_connects(player, connector));
    if !has_prompt && !has_finesse {
        return None;
    }

    for needed in focus_identity.connectors(connector.rank.number()) {
        if already_queued(needed) {
            // A later connector can already be convention-bound even when an
            // earlier connector is the first missing step. Do not demand a
            // second Prompt/Finesse for an identity the team will already
            // play before the delayed focus.
            continue;
        }
        // A player assumes a Prompt on their own clued card only when they do
        // not see the connector elsewhere. A visible Finesse Position
        // connector in another player's hand (other than the giver's, which
        // the giver cannot promise) answers the clue for them. User ruling,
        // p4v0s1 #18: Cathy's clued 4 is not Prompted as purple 4 while she
        // sees it in Donald's Finesse Position behind his purple 2. A visibly
        // clued copy elsewhere likewise answers it (Good Touch).
        // https://hanabi.github.io/beginner/finesse
        let seen_elsewhere = |owner: usize| {
            player_order.iter().copied().any(|player| {
                player != owner && player != target.index() && finesse_connects(player, needed)
            }) || view.hands.iter().enumerate().any(|(player, hand)| {
                // Good Touch: a visibly clued copy elsewhere excludes it.
                player != owner
                    && hand.iter().any(|card| {
                        explicitly_clued.contains(&card.id) && card.identity == Some(needed)
                    })
            })
        };
        let false_prompt = view.hands.iter().enumerate().any(|(owner, hand)| {
            !seen_elsewhere(owner)
                && hand
                    .iter()
                    .rev()
                    .filter(|card| {
                        card.id != focus
                            && explicitly_clued.contains(&card.id)
                            && !already_playing.contains(&card.id)
                            && prompt_allows(card, needed)
                    })
                    .take_while(|card| card.identity != Some(needed))
                    .any(|card| {
                        card.identity
                            .is_some_and(|actual| !is_playable_now(view, actual))
                    })
        });
        if false_prompt {
            // Only cards before the correct connector in the hand's Prompt
            // order can obstruct it. An older matching card is not played
            // instead of an earlier correct Prompt.
            // https://hanabi.github.io/level-2/#the-double-prompt--triple-prompt--quadruple-prompt
            return None;
        }
        let explicitly_available = view
            .hands
            .iter()
            .flatten()
            .any(|card| explicitly_clued.contains(&card.id) && card.identity == Some(needed));
        let layered_finesse_available = player_order
            .iter()
            .copied()
            .any(|player| player != target.index() && finesse_connects(player, needed));
        if !explicitly_available && !layered_finesse_available {
            return None;
        }
    }
    Some(if has_prompt { 380 } else { 370 })
}

/// The hands and clue facts at a past clue, read through that turn's view.
#[derive(Clone, Copy)]
pub(super) struct HistoricalHands<'a> {
    pub(super) hands: &'a [Vec<CardId>],
    pub(super) facts: &'a [ClueFacts],
    pub(super) view: &'a HistoricalView<'a>,
}

/// A valid delayed line through an occupied player.
#[derive(Clone, Copy, Debug)]
pub(super) struct LoadedPlan {
    /// The one repairable lie inside the Finesse layer, if the line needs it.
    pub(super) required_fix: Option<RequiredFix>,
}

/// Untyped form of [`loaded_plan`] for callers that still pass its historical
/// inputs separately (all three or none).
#[expect(clippy::option_option, clippy::too_many_arguments)]
pub(in crate::h_group) fn loaded_connection_plan(
    view: &PlayerView,
    historical_hands: Option<&[Vec<CardId>]>,
    historical_facts: Option<&[ClueFacts]>,
    historical_view: Option<&HistoricalView<'_>>,
    giver: PlayerId,
    target: PlayerId,
    focus: CardId,
    focus_identity: Card,
    gotten: &CardSet,
    already_playing: &CardSet,
    pending: &ConnectionManager,
    stack_heights: [u8; 5],
) -> Option<Option<RequiredFix>> {
    let historical = match (historical_hands, historical_facts, historical_view) {
        (Some(hands), Some(facts), Some(view)) => Some(HistoricalHands { hands, facts, view }),
        (None, None, None) => None,
        _ => unreachable!("callers pass every historical input or none"),
    };
    loaded_plan(
        view,
        historical,
        giver,
        target,
        focus,
        focus_identity,
        gotten,
        already_playing,
        pending,
        stack_heights,
    )
    .map(|plan| plan.required_fix)
}

/// Validates a delayed line through a player who is already occupied. Max
/// permits one repairable lie inside the finesse layer when the next player
/// can fill in that bad card before its owner acts.
#[expect(clippy::too_many_arguments, clippy::too_many_lines)]
pub(super) fn loaded_plan(
    view: &PlayerView,
    historical: Option<HistoricalHands<'_>>,
    giver: PlayerId,
    target: PlayerId,
    focus: CardId,
    focus_identity: Card,
    gotten: &CardSet,
    already_playing: &CardSet,
    pending: &ConnectionManager,
    mut stack_heights: [u8; 5],
) -> Option<LoadedPlan> {
    let historical_facts = historical.map(|history| history.facts);
    let visible_identity = |card| {
        historical.map_or_else(
            || view.identity(card),
            |history| history.view.identity(card),
        )
    };
    let current_hands;
    let hands = if let Some(history) = historical {
        history.hands
    } else {
        current_hands = view
            .hands
            .iter()
            .map(|hand| hand.iter().map(|card| card.id).collect::<Vec<_>>())
            .collect::<Vec<_>>();
        &current_hands
    };
    let target_loaded = pending.actor_has_active(target)
        || (gotten.contains(&focus)
            && historical_facts.is_some_and(|facts| facts[focus.index()].pins(focus_identity)));
    if !target_loaded {
        return None;
    }

    let fixer = giver.next_player(hands.len());
    let mut scheduled = CardSet::default();
    let mut required_fix = None;
    let height = stack_heights[focus_identity.suit.index()];
    for expected in focus_identity.connectors(height) {
        if pending.identity_is_queued(expected)
            || already_playing
                .iter()
                .any(|card| visible_identity(*card) == Some(expected))
        {
            stack_heights[expected.suit.index()] = expected.rank.number();
            continue;
        }

        let prompted = hands.iter().flatten().any(|card| {
            *card != focus
                && gotten.contains(card)
                && !already_playing.contains(card)
                && visible_identity(*card) == Some(expected)
        });
        if prompted {
            stack_heights[expected.suit.index()] = expected.rank.number();
            continue;
        }

        let mut found = false;
        let mut observer_fallback = None;
        for (actor_index, hand) in hands.iter().enumerate() {
            // The giver cannot see their own unclued cards, so they cannot
            // promise a blind play from them; their known cards connect as
            // Prompts above.
            if actor_index == target.index() || actor_index == giver.index() {
                continue;
            }
            let actor = PlayerId::from_index(actor_index);
            let candidates = hand
                .iter()
                .rev()
                .filter(|card| {
                    **card != focus
                        && !gotten.contains(card)
                        && !already_playing.contains(card)
                        && !scheduled.contains(card)
                })
                .collect::<Vec<_>>();
            if actor == view.observer && giver != view.observer {
                observer_fallback = observer_fallback.or_else(|| candidates.first().copied());
                continue;
            }
            let Some(position) = candidates
                .iter()
                .position(|card| visible_identity(**card) == Some(expected))
            else {
                continue;
            };
            let mut simulated = stack_heights;
            let mut candidate_fix = required_fix;
            let mut valid = true;
            for card in &candidates[..position] {
                let Some(identity) = visible_identity(**card) else {
                    valid = false;
                    break;
                };
                if is_playable_at(simulated, identity) {
                    simulated[identity.suit.index()] = identity.rank.number();
                    continue;
                }
                let actor_distance = giver.seat_distance(actor, hands.len());
                let clues = historical_facts.map_or_else(
                    || {
                        view.hands
                            .iter()
                            .flatten()
                            .find(|candidate| candidate.id == **card)
                            .map_or_else(ClueFacts::default, |candidate| candidate.clues)
                    },
                    |facts| facts[card.index()],
                );
                let repair_clue_available = [Clue::Suit(identity.suit), Clue::Rank(identity.rank)]
                    .into_iter()
                    .any(|clue| !clues.has_positive_clue(clue));
                if candidate_fix.is_some()
                    || fixer == actor
                    || actor_distance <= 1
                    || !repair_clue_available
                {
                    valid = false;
                    break;
                }
                candidate_fix = Some(RequiredFix {
                    actor: fixer,
                    target: actor,
                    focus: **card,
                    identity,
                });
            }
            if valid {
                scheduled.extend(candidates[..=position].iter().map(|card| **card));
                required_fix = candidate_fix;
                stack_heights = simulated;
                stack_heights[expected.suit.index()] = expected.rank.number();
                found = true;
                break;
            }
        }
        if !found && let Some(card) = observer_fallback {
            scheduled.insert(*card);
            stack_heights[expected.suit.index()] = expected.rank.number();
            found = true;
        }
        if !found {
            return None;
        }
    }
    Some(LoadedPlan { required_fix })
}

/// Whether one visible hand supplies a valid Finesse or Layered Finesse up to
/// `expected`. Cards before the connector must themselves play successfully in
/// finesse order; otherwise the clue would create a known misplay.
fn visible_finesse_connects(
    view: &PlayerView,
    hand: &[ObservedCard],
    expected: Card,
    focus: CardId,
    gotten: &CardSet,
    already_playing: &CardSet,
    special_finesses: bool,
) -> bool {
    let stack_heights = view.stack_heights();
    visible_finesse_connects_at(
        hand,
        expected,
        Some(focus),
        gotten,
        already_playing,
        special_finesses,
        stack_heights,
    )
}

/// Historical-stack variant shared by convention precedence checks.
pub(in crate::h_group) fn visible_finesse_connects_at(
    hand: &[ObservedCard],
    expected: Card,
    focus: Option<CardId>,
    gotten: &CardSet,
    already_playing: &CardSet,
    special_finesses: bool,
    stack_heights: [u8; 5],
) -> bool {
    finesse_reaches(
        hand.iter()
            .rev()
            .filter(|card| {
                Some(card.id) != focus
                    && !gotten.contains(&card.id)
                    && !already_playing.contains(&card.id)
            })
            .map(|card| card.identity),
        expected,
        special_finesses,
        stack_heights,
    )
}

/// Whether a Finesse reaches `expected` through `identities`, one player's
/// unclued cards in Finesse Position order (`None` for an unseen card). The
/// first card is a Finesse; with `layered` (Layered Finesses), a later card is
/// reached when every card before it plays in turn. An unseen card stops it.
pub(super) fn finesse_reaches(
    identities: impl IntoIterator<Item = Option<Card>>,
    expected: Card,
    layered: bool,
    mut stack_heights: [u8; 5],
) -> bool {
    for (position, identity) in identities.into_iter().enumerate() {
        let Some(identity) = identity else {
            return false;
        };
        if identity == expected {
            return position == 0 || layered;
        }
        if position > 0 && !layered || !is_playable_at(stack_heights, identity) {
            return false;
        }
        stack_heights[identity.suit.index()] = identity.rank.number();
    }
    false
}

/// Whether a Prompt through `candidates`, one player's eligible clued cards in
/// Prompt order, reaches the `expected` card with every earlier card
/// `playing_first`. Only cards before the correct one can obstruct it.
/// <https://hanabi.github.io/level-2/#the-double-prompt--triple-prompt--quadruple-prompt>
pub(super) fn prompt_reaches<T: Copy>(
    candidates: &[T],
    expected: impl Fn(T) -> bool,
    playing_first: impl Fn(T) -> bool,
) -> bool {
    candidates
        .iter()
        .position(|card| expected(*card))
        .is_some_and(|correct| {
            candidates[..correct]
                .iter()
                .all(|card| playing_first(*card))
        })
}
