//! Priority recognition.
//! <https://hanabi.github.io/level-25/>

use super::{
    CardId, CardSet, ConventionJournal, HGroupMoveKind, HGroupPhase, HGroupRuleEffects,
    HGroupTurnContext, IdentitySet, ObservedEvent, ObservedHistoryEntry, PlayerView,
    h_group_phase_at, has_higher_basic_priority, is_playable_at, is_trash_at, push_signal,
};
use crate::h_group::unique_in_order;

/// Load Clues rewind provisional Priority notes before ordinary clue meaning
/// and Good Touch are computed, rather than after they have used stale claims.
/// <https://hanabi.github.io/level-25/#the-load-clue>
pub(in crate::h_group) fn retract_loaded_priority(
    entry: &ObservedHistoryEntry,
    hands: &[Vec<CardId>],
    forced_playable: &mut CardSet,
    signals: &mut ConventionJournal,
) -> IdentitySet {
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
        let canceled = unique_in_order(claims.iter().flat_map(|claim| claim.cards.iter().copied()));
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

#[allow(clippy::too_many_lines)]
pub(in crate::h_group) fn apply_priority_effects(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &mut HGroupRuleEffects<'_>,
) {
    // Sources: https://hanabi.github.io/level-25/#the-priority-prompt--the-priority-finesse
    // https://hanabi.github.io/level-25/#the-priority-bluff
    // https://hanabi.github.io/level-25/#the-layered-priority-finesse
    // https://hanabi.github.io/level-25/#the-load-clue
    // https://hanabi.github.io/level-25/#the-paused-priority-finesse
    // https://hanabi.github.io/level-25/#the-trust-finesse-a-priority-finesse-from-playing-an-unknown-card
    // Priority recognition does not apply during the End-Game phase.
    if h_group_phase_at(
        view.hands.len(),
        context.before.early_game,
        context.before.deck_size,
        context.before.stack_heights,
    ) == HGroupPhase::EndGame
    {
        return;
    }
    let entry = context.entry;
    let hands = &context.before.hands;
    let facts = &context.before.facts;
    let stack_heights = context.before.stack_heights;
    let explicitly_clued: &CardSet = effects.explicitly_clued;
    let pending = &*effects.pending;
    let forced_playable: &mut CardSet = effects.forced_playable;
    let signals = &mut *effects.signals;
    let ObservedEvent::Played {
        player,
        card,
        identity,
        successful: true,
        ..
    } = &entry.event
    else {
        return;
    };

    // Ordinary Priority is a deliberate choice between globally-known playable
    // cards. Trust Finesses from unknown cards need substantially stronger
    // evidence and must not be inferred merely from hidden simulator truth.
    let played_possibilities = IdentitySet::from_facts(facts[card.index()]);
    let convention_facts = signals.facts();
    let fixed_cards = convention_facts.fixed_cards();
    // A clued card's public Good Touch exclusions also establish identity;
    // literal rank+suit is not the only way a play can be globally known.
    let useful_possibilities = played_possibilities
        .iter()
        .filter(|possible| !is_trash_at(stack_heights, *possible))
        .collect::<Vec<_>>();
    let played_is_known = played_possibilities == IdentitySet::singleton(*identity)
        || (explicitly_clued.contains(card) && useful_possibilities == [*identity])
        || convention_facts.known_identity(*card) == Some(*identity);
    let advances_existing_connection = signals.iter().any(|signal| {
        signal.turn < entry.turn
            && signal.cards.first() == Some(card)
            && signal.target == Some(*player)
            && pending.iter().any(|connection| {
                connection.actor == *player && signal.identity == Some(connection.expected)
            })
            && matches!(
                signal.kind,
                HGroupMoveKind::Prompt
                    | HGroupMoveKind::Finesse
                    | HGroupMoveKind::ReverseFinesse
                    | HGroupMoveKind::LayeredFinesse
                    | HGroupMoveKind::ClandestineFinesse
                    | HGroupMoveKind::QueuedFinesse
                    | HGroupMoveKind::AmbiguousFinesse
            )
    });
    if !played_is_known
        || fixed_cards.contains(card)
        || context.actor_before.played_obligation
        || advances_existing_connection
    {
        // Priority communicates a deliberate choice between otherwise-free
        // plays. Playing the first card of an existing connection is already
        // explained by that connection and cannot create an unrelated
        // Priority Finesse in the next player's hidden hand.
        // Source: https://hanabi.github.io/level-25/#the-priority-prompt--the-priority-finesse
        return;
    }

    let actor_hand = &hands[player.index()];
    let declined_priority = actor_hand.iter().copied().find(|candidate| {
        if *candidate == *card || fixed_cards.contains(candidate) {
            return false;
        }
        let clue_possibilities = IdentitySet::from_facts(facts[candidate.index()]);
        let possibilities = convention_facts
            .demonstrated_layer(*candidate)
            .map_or(clue_possibilities, IdentitySet::singleton);
        possibilities.all_nonempty(|candidate_identity| {
            is_playable_at(stack_heights, candidate_identity)
                && has_higher_basic_priority(
                    view,
                    hands,
                    facts,
                    forced_playable,
                    explicitly_clued,
                    convention_facts,
                    stack_heights,
                    *player,
                    actor_hand,
                    *candidate,
                    candidate_identity,
                    *card,
                    *identity,
                )
        })
    });

    if declined_priority.is_some() {
        let mut priority_connection = None;
        if let Some(connector) = identity.successor() {
            let players = player.players_after(hands.len()).collect::<Vec<_>>();

            // A Priority Prompt can land in any later hand, and a Priority
            // Finesse can deliberately skip the next player. First locate a
            // visible connector. If it is unclued, it is only a finesse when
            // it occupies that player's current Finesse Position; otherwise
            // the move commits the team to a Load Clue instead.
            let prompt = players.iter().find_map(|target| {
                hands[target.index()]
                    .iter()
                    .rev()
                    .copied()
                    .find(|candidate| {
                        explicitly_clued.contains(candidate)
                            && context.historical.identity(*candidate) == Some(connector)
                    })
                    .map(|candidate| (*target, candidate))
            });
            let visible_connector = players.iter().find_map(|target| {
                hands[target.index()]
                    .iter()
                    .copied()
                    .find(|candidate| context.historical.identity(*candidate) == Some(connector))
                    .map(|candidate| (*target, candidate))
            });
            let visible_finesse = visible_connector.and_then(|(target, connector_card)| {
                hands[target.index()]
                    .iter()
                    .rev()
                    .copied()
                    .find(|candidate| !explicitly_clued.contains(candidate))
                    .filter(|finesse_position| *finesse_position == connector_card)
                    .map(|candidate| (target, candidate))
            });
            // A receiver cannot see their own Prompt card. Prefer the
            // leftmost compatible clued card over a blind Finesse Position.
            let subjective_prompt = (visible_connector.is_none() && view.observer != *player)
                .then(|| {
                    hands[view.observer.index()]
                        .iter()
                        .rev()
                        .copied()
                        .find(|candidate| {
                            explicitly_clued.contains(candidate)
                                && !fixed_cards.contains(candidate)
                                && facts[candidate.index()].allows(connector)
                        })
                        .map(|candidate| (view.observer, candidate))
                })
                .flatten();
            let subjective_finesse = (visible_connector.is_none() && view.observer != *player)
                .then(|| {
                    hands[view.observer.index()]
                        .iter()
                        .rev()
                        .copied()
                        .find(|candidate| !explicitly_clued.contains(candidate))
                        .map(|candidate| (view.observer, candidate))
                })
                .flatten();
            priority_connection = prompt
                .or(visible_finesse)
                .or(subjective_prompt)
                .or(subjective_finesse);
            if let Some((_, connection)) = priority_connection {
                forced_playable.insert(connection);
            }
        }
        if let Some((target, connection)) = priority_connection {
            let connector = identity
                .successor()
                .expect("a priority connection follows a lower rank");
            push_signal(
                signals,
                entry,
                *player,
                Some(target),
                HGroupMoveKind::Priority,
                vec![connection],
                Some(connector),
            );
        } else {
            push_signal(
                signals,
                entry,
                *player,
                None,
                HGroupMoveKind::Priority,
                vec![*card],
                context.historical.identity(*card),
            );
        }
    }
}
