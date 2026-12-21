use hanabi_core::{Card, CardId, Clue, ClueFacts, ObservedCard, PlayerId, PlayerView, Rank};

use super::{
    CardSet, HGroupInferences, HGroupPhase, HGroupProfile, HGroupRuleId, IdentitySet,
    facts::ConventionFacts, identity::is_trash_at, rule_enabled,
};

/// Orders concurrently playable cards from the canonical action schedule and
/// Level 3 Priority rules. Interpretation produces obligations; this module is
/// the sole owner of their within-turn ordering.
pub(super) fn ordered_playable_cards(
    view: &PlayerView,
    inferred: &HGroupInferences,
    profile: HGroupProfile,
) -> Vec<CardId> {
    let mut cards = inferred.playable_now.clone();
    if !rule_enabled(profile, HGroupRuleId::BasicStrategy) || cards.len() < 2 {
        return cards;
    }
    let own_hand = &view.hands[view.observer.index()];
    let initial_hand_size = super::hand::hand_size_for(view.hands.len());
    let initial_cards = initial_hand_size * view.hands.len();
    let gotten = inferred.gotten();
    let ordering = PlayableOrderContext {
        view,
        inferred,
        profile,
        own_hand,
        initial_cards,
        gotten: &gotten,
    };
    cards.sort_by_key(|card| playable_order_key(&ordering, *card));
    cards
}

/// Both plays in this category hand a known continuation to a teammate.
/// Lower rank/age remain defaults, but are not a stronger obligation.
pub(super) fn has_teammate_play_priority(
    view: &PlayerView,
    inferred: &HGroupInferences,
    profile: HGroupProfile,
    card: CardId,
) -> bool {
    if !rule_enabled(profile, HGroupRuleId::Priority) || inferred.phase == HGroupPhase::EndGame {
        return false;
    }
    let gotten = inferred.gotten();
    let context = PlayableOrderContext {
        view,
        inferred,
        profile,
        own_hand: &view.hands[view.observer.index()],
        initial_cards: super::hand::hand_size_for(view.hands.len()) * view.hands.len(),
        gotten: &gotten,
    };
    let key = playable_order_key(&context, card);
    key.0 && key.1 && key.2 && !key.3
}

type PlayableOrderKey = (bool, bool, bool, bool, bool, usize, u8, u8);

struct PlayableOrderContext<'a> {
    view: &'a PlayerView,
    inferred: &'a HGroupInferences,
    profile: HGroupProfile,
    own_hand: &'a [ObservedCard],
    initial_cards: usize,
    gotten: &'a CardSet,
}

#[derive(Clone, Copy)]
struct PlayableOrderTraits {
    singleton: Option<Card>,
    blind: bool,
    accounted_rank_focus: bool,
    saved_five_focus: bool,
    rank: u8,
    position: usize,
}

fn playable_order_key(context: &PlayableOrderContext<'_>, card: CardId) -> PlayableOrderKey {
    let position = context
        .own_hand
        .iter()
        .position(|candidate| candidate.id == card)
        .unwrap_or(0);
    let note = context.inferred.card(card);
    let convention_singleton = note.and_then(|note| note.identities.single());
    let logical_singleton = context
        .own_hand
        .iter()
        .find(|candidate| candidate.id == card)
        .and_then(|candidate| IdentitySet::from_facts(candidate.clues).single());
    let singleton = convention_singleton.or(logical_singleton);
    let rank = singleton.map_or(6, |identity| identity.rank.number());
    let fresh_one = rank == 1 && card.index() >= context.initial_cards;
    let starting_one = rank == 1 && !fresh_one;
    let chop_focused = context
        .inferred
        .clues
        .iter()
        .any(|clue| clue.focus == card && clue.focus_was_chop);
    let saved_five_focus = context.inferred.clues.iter().any(|clue| {
        clue.focus == card && clue.focus_was_chop && clue.clue == Clue::Rank(Rank::Five)
    });
    let blind = note.is_some_and(|note| note.play_obligation.is_some());
    let accounted_rank_focus = context.inferred.priority_plays.contains(&card);
    if !rule_enabled(context.profile, HGroupRuleId::Priority)
        || context.inferred.phase == HGroupPhase::EndGame
    {
        let age = if fresh_one {
            usize::MAX - position
        } else if starting_one {
            0
        } else {
            position + 1
        };
        return (
            !blind,
            !accounted_rank_focus,
            !chop_focused,
            !fresh_one,
            false,
            age,
            0,
            0,
        );
    }
    priority_playable_order_key(
        context,
        card,
        PlayableOrderTraits {
            singleton,
            blind,
            accounted_rank_focus,
            saved_five_focus,
            rank,
            position,
        },
    )
}

fn priority_playable_order_key(
    context: &PlayableOrderContext<'_>,
    card: CardId,
    traits: PlayableOrderTraits,
) -> PlayableOrderKey {
    let PlayableOrderTraits {
        singleton,
        blind,
        accounted_rank_focus,
        saved_five_focus,
        rank,
        position,
    } = traits;
    let leads_other = singleton.and_then(Card::successor).is_some_and(|next| {
        let clued = context.inferred.clued_or_promised();
        context
            .view
            .hands
            .iter()
            .enumerate()
            .filter(|(player, _)| *player != context.view.observer.index())
            .any(|(_, hand)| {
                hand.iter().any(|candidate| {
                    candidate.identity == Some(next) && clued.contains(&candidate.id)
                })
            })
    });
    let leads_self = singleton.is_some_and(|identity| {
        let Some(next) = identity.successor() else {
            return false;
        };
        let known_playable_five = context.inferred.cards.iter().any(|candidate| {
            context.inferred.playable_now.contains(&candidate.card)
                && candidate.identities.len() == 1
                && candidate
                    .identities
                    .iter()
                    .any(|identity| identity.rank == Rank::Five)
        });
        if known_playable_five
            && completes_own_terminal_chain(identity, |successor| {
                context.inferred.cards.iter().any(|candidate| {
                    context.gotten.contains(&candidate.card)
                        && candidate.identities == IdentitySet::singleton(successor)
                })
            })
        {
            return false;
        }
        context.inferred.cards.iter().any(|candidate| {
            candidate.card != card
                && context.gotten.contains(&candidate.card)
                && candidate.identities.contains(next)
        })
    });
    (
        !blind,
        !accounted_rank_focus,
        !saved_five_focus,
        !leads_other,
        !leads_self,
        usize::from(rank != 5),
        rank,
        u8::try_from(context.own_hand.len().saturating_sub(position)).unwrap_or(u8::MAX),
    )
}

/// The 4's Priority Exception also covers a known 3 followed by one's own
/// known 4 and 5. Finishing this chain cannot hand the suit to a teammate;
/// another playable 5 should return its clue first. Share this predicate with
/// history recognition so the ordinary play does not signal a Priority move.
/// <https://hanabi.github.io/level-25/#2-the-4s-priority-exception>
pub(super) fn completes_own_terminal_chain(
    identity: Card,
    mut owns_known: impl FnMut(Card) -> bool,
) -> bool {
    matches!(identity.rank, Rank::Three | Rank::Four)
        && Rank::ALL[identity.rank.index() + 1..]
            .iter()
            .all(|rank| owns_known(Card::new(identity.suit, *rank)))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn has_higher_basic_priority(
    view: &PlayerView,
    hands: &[Vec<CardId>],
    facts: &[ClueFacts],
    forced_playable: &CardSet,
    explicitly_clued: &CardSet,
    convention_facts: &ConventionFacts,
    stack_heights: [u8; 5],
    actor: PlayerId,
    hand: &[CardId],
    candidate: CardId,
    candidate_identity: Card,
    played: CardId,
    played_identity: Card,
) -> bool {
    let priority_features = |card: CardId, identity: Card| {
        let exact = facts[card.index()].pins(identity);
        let blind = forced_playable.contains(&card) && !exact;
        let next = identity.successor();
        let leads_other = next.is_some_and(|next| {
            hands
                .iter()
                .enumerate()
                .filter(|(player, _)| *player != actor.index())
                .flat_map(|(_, other_hand)| other_hand)
                .any(|other| {
                    view.identity(*other) == Some(next)
                        && (forced_playable.contains(other)
                            || (explicitly_clued.contains(other)
                                && (convention_facts.known_identity(*other) == Some(next)
                                    || IdentitySet::from_facts(facts[other.index()])
                                        .iter()
                                        .filter(|id| !is_trash_at(stack_heights, *id))
                                        .collect::<Vec<_>>()
                                        == [next])))
                })
        });
        let terminal_chain = (candidate_identity.rank == Rank::Five
            || played_identity.rank == Rank::Five)
            && completes_own_terminal_chain(identity, |successor| {
                hand.iter()
                    .any(|other| facts[other.index()].pins(successor))
            });
        let leads_self = !terminal_chain
            && next.is_some_and(|next| {
                hand.iter().copied().any(|other| {
                    other != card
                        && (facts[other.index()].pins(next)
                            || convention_facts.known_identity(other) == Some(next))
                })
            });
        let position = hand
            .iter()
            .position(|in_hand| *in_hand == card)
            .unwrap_or(0);
        (blind, leads_other, leads_self, position)
    };

    let (candidate_blind, candidate_leads_other, candidate_leads_self, candidate_position) =
        priority_features(candidate, candidate_identity);
    let (played_blind, played_leads_other, played_leads_self, played_position) =
        priority_features(played, played_identity);
    if candidate_blind != played_blind {
        return candidate_blind;
    }
    if candidate_blind {
        // The ordering between multiple unresolved blind plays depends on the
        // order of their originating Finesses. Do not invent a Priority signal
        // when replay does not have enough evidence to distinguish them.
        return false;
    }
    if candidate_leads_other != played_leads_other {
        return candidate_leads_other;
    }
    if candidate_leads_other {
        // The Level 25 flowchart explicitly gives equal Priority when both
        // cards lead into Finessed or known clued cards in other hands.
        return false;
    }
    if candidate_leads_self != played_leads_self {
        return candidate_leads_self;
    }
    match (
        candidate_identity.rank == Rank::Five,
        played_identity.rank == Rank::Five,
    ) {
        (true, false) => return true,
        (false, true) => return false,
        _ => {}
    }
    match candidate_identity
        .rank
        .number()
        .cmp(&played_identity.rank.number())
    {
        std::cmp::Ordering::Less => true,
        std::cmp::Ordering::Greater => false,
        std::cmp::Ordering::Equal => candidate_position > played_position,
    }
}
