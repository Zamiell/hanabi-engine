//! Finesses with a Lie Component.
//! <https://hanabi.github.io/extras/special-finesses/#finesses-with-a-lie-component>

use super::{
    Card, CardId, CardSet, Clue, ConnectionObligation, HGroupClueKind, HGroupConnectionKind,
    HGroupMoveKind, HGroupRuleEffects, HGroupTurnContext, IdentitySet, PlayerId, PlayerView,
    PromiseId, RequiredFix, chop, focus, is_playable_at, push_signal,
};
use crate::h_group::EffectSource;

#[derive(Clone, Debug)]
pub(super) struct ExtendedFinessePlan {
    pub(super) focus: CardId,
    pub(super) focus_identity: Card,
    pub(super) connections: Vec<ConnectionObligation>,
    pub(super) required_fix: Option<RequiredFix>,
    pub(super) needs_fix: bool,
}

/// One player's candidate layer for the next connector of an extended
/// Finesse.
struct FinesseChoice {
    /// Whether the layer needs a Fix to remove intervening cards.
    needs_fix: bool,
    /// How many intervening cards the Fix resolves.
    fixed_layers: usize,
    /// Seat offset from the player after the previous actor.
    distance: usize,
    actor: PlayerId,
    cards: Vec<CardId>,
    /// Stack heights once this layer's blind plays resolve.
    stack_heights: [u8; 5],
    fix: Option<RequiredFix>,
}

fn fix_clue_for_blockers(
    context: &HGroupTurnContext<'_>,
    hand: &[CardId],
    blockers: &[CardId],
    expected: Card,
) -> Option<Clue> {
    let first = context.historical.identity(*blockers.first()?)?;
    [Clue::Suit(first.suit), Clue::Rank(first.rank)]
        .into_iter()
        .find(|clue| {
            !clue.matches(expected)
                && blockers.iter().all(|card| {
                    context
                        .historical
                        .identity(*card)
                        .is_some_and(|identity| clue.matches(identity))
                })
                && hand.iter().copied().all(|card| {
                    context
                        .historical
                        .identity(card)
                        .is_none_or(|identity| !clue.matches(identity) || blockers.contains(&card))
                })
        })
}

/// Searches the lowest-precedence Max connection space, allowing one future
/// Fix to remove a false layer. A complete chain requiring no Fix remains an
/// ordinary Play Clue, rather than being discarded or mislabeled as a Lie.
///
/// Source: <https://hanabi.github.io/extras/special-finesses/#finesses-with-a-lie-component>
#[allow(clippy::too_many_lines)]
pub(super) fn extended_finesse_plan(
    context: &HGroupTurnContext<'_>,
    view: &PlayerView,
    effects: &HGroupRuleEffects<'_>,
    giver: PlayerId,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> Option<ExtendedFinessePlan> {
    let has_higher_precedence_meaning = effects.signals.iter().any(|signal| {
        signal.turn == context.entry.turn
            && !matches!(signal.kind, HGroupMoveKind::Context | HGroupMoveKind::Extra)
    });
    if touched.len() < 2 || has_higher_precedence_meaning {
        return None;
    }
    let hands = context.after.hands;
    let mut gotten = effects.gotten();
    for card in touched {
        gotten.remove(card);
    }
    gotten.extend(effects.already_playing.iter().copied());
    let layout = &hands[target.index()];
    let focus = focus(layout, touched, chop(layout, &gotten), &gotten)?;
    // The newly touched cards determine focus, but cannot also be blind
    // connectors below that focus (e.g. a newly rank-clued 4 cannot be r2).
    gotten.extend(touched.iter().copied());
    let focus_identities = context.historical.identity(focus).map_or_else(
        || IdentitySet::from_facts(context.after.facts[focus.index()]),
        IdentitySet::singleton,
    );
    let player_count = hands.len();

    for focus_identity in focus_identities
        .iter()
        .filter(|identity| clue.matches(*identity))
    {
        let height = context.after.stack_heights[focus_identity.suit.index()];
        if focus_identity.rank.number() <= height + 2 {
            continue;
        }
        let mut simulated = context.after.stack_heights;
        let mut scheduled = CardSet::default();
        let mut connections = Vec::new();
        let mut previous_actor = giver;
        let mut used_fix = false;
        let mut required_fix = None;
        let mut failed = false;

        for (step, expected) in focus_identity.connectors(height).enumerate() {
            if effects
                .pending
                .iter()
                .any(|connection| connection.expected == expected)
                || effects
                    .already_playing
                    .iter()
                    .any(|card| context.historical.identity(*card) == Some(expected))
            {
                simulated[expected.suit.index()] = expected.rank.number();
                continue;
            }

            let first_actor = previous_actor.next_player(player_count);
            let mut choices = Vec::new();
            for distance in 0..player_count {
                let actor = first_actor.seat_after(distance, player_count);
                if actor == giver || (actor == target && connections.is_empty()) {
                    continue;
                }
                let candidates = hands[actor.index()]
                    .iter()
                    .rev()
                    .copied()
                    .filter(|card| {
                        *card != focus
                            && !scheduled.contains(card)
                            && (!gotten.contains(card)
                                || (effects
                                    .signals
                                    .of_kind(HGroupMoveKind::TrashChopMove)
                                    .any(|signal| signal.cards.contains(card))
                                    && !effects.explicitly_clued.contains(card)
                                    && !effects.invisibly_clued.contains(card)))
                    })
                    .collect::<Vec<_>>();
                if candidates.is_empty() {
                    continue;
                }
                let expected_position = if actor == view.observer {
                    let compatible = candidates
                        .iter()
                        .enumerate()
                        .filter_map(|(position, card)| {
                            context.after.facts[card.index()]
                                .allows(expected)
                                .then_some(position)
                        })
                        .collect::<Vec<_>>();
                    if expected.rank.number() + 1 == focus_identity.rank.number() && !used_fix {
                        compatible.last().copied()
                    } else {
                        compatible.first().copied()
                    }
                } else {
                    candidates
                        .iter()
                        .position(|card| context.historical.identity(*card) == Some(expected))
                };
                let Some(expected_position) = expected_position else {
                    continue;
                };
                let cards = candidates[..=expected_position].to_vec();
                let mut local = simulated;
                let mut blockers = Vec::new();
                for card in &cards[..expected_position] {
                    let Some(identity) = context.historical.identity(*card) else {
                        blockers.push(*card);
                        continue;
                    };
                    if is_playable_at(local, identity) {
                        local[identity.suit.index()] = identity.rank.number();
                    } else {
                        blockers.push(*card);
                    }
                }
                let fix_is_available = if blockers.is_empty() {
                    true
                } else {
                    !used_fix
                        && previous_actor.seat_distance(giver, player_count) > 0
                        && previous_actor.seat_distance(giver, player_count)
                            < previous_actor.seat_distance(actor, player_count)
                        && ((actor == view.observer
                            && cards.iter().any(|card| {
                                effects
                                    .signals
                                    .of_kind(HGroupMoveKind::TrashChopMove)
                                    .any(|signal| signal.cards.contains(card))
                            }))
                            || fix_clue_for_blockers(
                                context,
                                &hands[actor.index()],
                                &blockers,
                                expected,
                            )
                            .is_some())
                };
                if fix_is_available {
                    let fix = blockers.first().and_then(|card| {
                        context
                            .historical
                            .identity(*card)
                            .map(|identity| RequiredFix {
                                actor: giver,
                                target: actor,
                                focus: *card,
                                identity,
                            })
                    });
                    choices.push(FinesseChoice {
                        needs_fix: !blockers.is_empty(),
                        fixed_layers: blockers.len(),
                        distance,
                        actor,
                        cards,
                        stack_heights: local,
                        fix,
                    });
                }
            }
            // Prefer a clean line. If every line needs a Fix, prefer the Fix
            // that resolves the most intervening cards before using turn
            // order as the tie-breaker. One red Fix covering two layers is
            // stronger than a one-card Fix on an earlier player.
            let Some(FinesseChoice {
                needs_fix,
                actor,
                cards,
                stack_heights: local,
                fix,
                ..
            }) = choices.into_iter().min_by_key(|choice| {
                (
                    choice.needs_fix,
                    std::cmp::Reverse(choice.fixed_layers),
                    choice.distance,
                )
            })
            else {
                failed = true;
                break;
            };
            used_fix |= needs_fix;
            if needs_fix {
                required_fix = fix;
            }
            scheduled.extend(cards.iter().copied());
            connections.push(ConnectionObligation {
                promise: PromiseId::UNASSIGNED,
                actor,
                cards,
                expected,
                focus_identity,
                kind: HGroupConnectionKind::Finesse,
                focus,
                step: u8::try_from(step).expect("a standard connection has at most four steps"),
            });
            simulated = local;
            simulated[expected.suit.index()] = expected.rank.number();
            previous_actor = actor;
        }
        if !failed && !connections.is_empty() {
            return Some(ExtendedFinessePlan {
                focus,
                focus_identity,
                connections,
                required_fix,
                needs_fix: used_fix,
            });
        }
    }
    None
}

#[allow(clippy::too_many_lines)]
pub(in crate::h_group::recognition) fn lie_component_fix_connection(
    context: &HGroupTurnContext<'_>,
    effects: &HGroupRuleEffects<'_>,
    giver: PlayerId,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> Option<ConnectionObligation> {
    if effects.clues.last().is_some_and(|current| {
        current.turn == context.entry.turn && current.kind != HGroupClueKind::Unrecognized
    }) {
        // Lie-component interpretations have the lowest possible precedence.
        // A clue with an ordinary Play/Save meaning cannot be repurposed as a
        // Fix merely because an older multi-touch clue resembles a lie line.
        // Source: <https://hanabi.github.io/extras/special-finesses/#finesses-with-a-lie-component>
        return None;
    }
    let connection = effects.pending.iter().find(|connection| {
        connection.actor == target
            && connection.kind == HGroupConnectionKind::Finesse
            && touched.iter().all(|card| connection.cards.contains(card))
            && connection.cards.iter().any(|card| !touched.contains(card))
            && !clue.matches(connection.expected)
            && effects.signals.iter().any(|signal| {
                signal.turn < context.entry.turn
                    && signal.kind == HGroupMoveKind::LieComponentFinesse
                    && signal.cards.contains(&connection.focus)
            })
    });
    connection.cloned().or_else(|| {
        effects.clues.iter().rev().find_map(|prior| {
            let next_giver_turn = prior.turn
                + u32::try_from(context.after.hands.len())
                    .expect("standard Hanabi has at most five players");
            if context.entry.turn != next_giver_turn
                || prior.giver != giver
                || prior.touched.len() < 2
            {
                return None;
            }
            let focus_identity = context.historical.identity(prior.focus)?;
            if prior.clue != Clue::Rank(focus_identity.rank) {
                return None;
            }
            let height = context.after.stack_heights[focus_identity.suit.index()];
            // The first missing connector, if the focus is delayed.
            let expected = focus_identity.connectors(height).next()?;
            if clue.matches(expected) {
                return None;
            }
            let card = context.after.hands[target.index()]
                .iter()
                .copied()
                .find(|card| {
                    !touched.contains(card) && context.historical.identity(*card) == Some(expected)
                })?;
            Some(ConnectionObligation {
                promise: PromiseId::UNASSIGNED,
                actor: target,
                cards: vec![card],
                expected,
                focus_identity,
                kind: HGroupConnectionKind::Finesse,
                focus: prior.focus,
                step: height,
            })
        })
    })
}

pub(super) fn apply_lie_component_fix(
    context: &HGroupTurnContext<'_>,
    effects: &mut HGroupRuleEffects<'_>,
    giver: PlayerId,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> bool {
    let Some(connection) =
        lie_component_fix_connection(context, effects, giver, target, clue, touched)
    else {
        return false;
    };
    if connection.promise == PromiseId::UNASSIGNED {
        let cards = connection.cards.clone();
        let promise = effects
            .pending
            .start(context.entry.turn, connection.clone());
        effects
            .invisibly_clued
            .extend_from(EffectSource::Promise(promise), cards);
    }
    effects.pending.repair_actor(
        context.entry.turn,
        target,
        |card| touched.contains(&card),
        |_| None,
    );
    // Touched cards are released even when they are explicitly clued.
    effects.release_unbacked(touched.iter().copied(), true);
    effects.required_fixes.retain(|obligation| {
        let required = obligation.required;
        !(required.target == target && touched.contains(&required.focus))
    });
    push_signal(
        effects.signals,
        context.entry,
        giver,
        Some(target),
        HGroupMoveKind::FixClue,
        touched.to_vec(),
        None,
    );
    push_signal(
        effects.signals,
        context.entry,
        giver,
        context
            .after
            .hands
            .iter()
            .position(|hand| hand.contains(&connection.focus))
            .and_then(|index| u8::try_from(index).ok())
            .map(PlayerId::new),
        HGroupMoveKind::LieComponentFinesse,
        vec![connection.focus],
        Some(connection.focus_identity),
    );
    true
}
