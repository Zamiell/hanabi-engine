//! Level-gated H-Group rule recognizers.
//!
//! Recognizers inspect one public-history event and emit semantic effects into
//! the shared reducer state. Replay orchestration and shared card semantics
//! remain in the parent module.

use hanabi_core::{
    Card, CardId, Clue, MAX_CLUE_TOKENS, ObservedEvent, ObservedHistoryEntry, PlayerId, PlayerView,
    Rank,
};

use super::{
    HGroupPhase,
    bluff::{
        BluffTargetKind, bluff_connector_is_promised, bluff_is_queued, bluff_play_connects,
        bluff_target_kind_at, bluff_target_order_is_legal, bluff_through_clued_cards,
        connector_identity_before, literal_identity_through,
    },
    connection::{ConnectionManager, ConnectionObligation, ConnectionTransitionReason, PromiseId},
    h_group_phase_at,
    hand::{chop, finesse_position_id, five_chop_moved_card, five_pulled_card, focus},
    identity::{
        card_is_trash, is_card_identity_accounted_trash, is_critical_save_identity, is_playable_at,
        is_playable_now, is_trash_at,
    },
    journal::{ConventionJournal, push_signal},
    model::{
        CardSet, HGroupClueInterpretation, HGroupClueKind, HGroupConnectionKind, HGroupSaveKind,
        RequiredFix, protected_cards,
    },
    move_kind::HGroupMoveKind,
    primary::{
        prior_play_is_ready, prior_superposition, protected_identity_from_clues, strictly_narrows,
    },
    rule_effects::HGroupRuleEffects,
    rules::{HGroupRuleId, rule_enabled},
    turn_context::{HGroupTurnContext, HGroupTurnSnapshot},
    was_clued_before,
};
use crate::{HGroupProfile, IdentitySet};

mod basic;
mod bluffs;
mod charms;
mod chop_moves;
mod context;
mod distribution;
mod double_bluffs;
mod duplication;
mod ejections;
mod elimination;
mod emergency_discards;
mod end_game;
mod extras;
mod five_tech;
mod ignition;
mod intermediate_bluffs;
mod order_chop;
mod out_of_order;
mod phantom;
mod priority;
mod special_discards;
mod stalling;
mod tempo;
mod trash;
mod unnecessary_moves;

pub(super) use basic::{apply_level_three_effects, apply_level_two_effects};
pub(super) use bluffs::{apply_bluff_effects, apply_resolved_bluff_effects};
pub(super) use charms::apply_charm_effects;
pub(super) use chop_moves::apply_chop_move_rule;
pub(super) use context::apply_context_effects;
pub(super) use double_bluffs::apply_double_bluff_effects;
pub(super) use duplication::apply_duplication_effects;
pub(super) use ejections::apply_ejection_discharge_effects;
pub(super) use elimination::{apply_elimination_effects, apply_elimination_resolution_effects};
pub(super) use emergency_discards::apply_emergency_discard_effects;
pub(super) use end_game::apply_positional_effects;
pub(super) use extras::{apply_extra_effects, apply_max_special_effects};
pub(super) use five_tech::apply_five_tech_effects;
pub(super) use ignition::apply_ignition_effects;
pub(super) use intermediate_bluffs::apply_intermediate_bluff_effects;
pub(super) use out_of_order::apply_out_of_order_effects;
pub(super) use phantom::apply_phantom_effects;
pub(super) use priority::apply_priority_effects;
pub(super) use special_discards::{apply_special_finesse_discard_effects, apply_transfer_effects};
pub(super) use stalling::apply_stall_effects;
pub(super) use tempo::apply_tempo_effects;
pub(super) use trash::{apply_trash_connection_refinements, apply_trash_effects};
pub(super) use unnecessary_moves::apply_unnecessary_move_effects;

impl<'a> HGroupRuleEffects<'a> {
    /// Cards that are gotten: explicitly or invisibly clued, or Chop Moved.
    fn gotten(&self) -> CardSet {
        protected_cards(self.explicitly_clued, self.invisibly_clued, self.chop_moved)
    }

    /// Releases the invisible-clue fact on each card that no pending
    /// connection still promises. An explicitly clued card keeps it unless
    /// `include_explicitly_clued`.
    fn release_unbacked(
        &mut self,
        cards: impl IntoIterator<Item = CardId>,
        include_explicitly_clued: bool,
    ) {
        for card in cards {
            if (include_explicitly_clued || !self.explicitly_clued.contains(&card))
                && !self
                    .pending
                    .iter()
                    .any(|connection| connection.cards.contains(&card))
            {
                self.invisibly_clued.remove(&card);
            }
        }
    }

    /// Cards in the hands before this event that were gotten then: clued
    /// before this turn, or invisibly clued or Chop Moved.
    fn prior_gotten(&self, context: &HGroupTurnContext<'_>, view: &PlayerView) -> CardSet {
        context
            .before
            .hands
            .iter()
            .flatten()
            .copied()
            .filter(|card| {
                was_clued_before(view, context.entry.turn, *card)
                    || self.invisibly_clued.contains(card)
                    || self.chop_moved.contains(card)
            })
            .collect()
    }

    /// The interpretation recorded for the clue given on `turn`, if any.
    fn clue_at(&self, turn: u32) -> Option<&'a HGroupClueInterpretation> {
        self.clues.iter().rev().find(|clue| clue.turn == turn)
    }
}

/// Whether every card in `hand` is gotten, so its holder is locked. An
/// empty hand counts as locked only when `empty_is_locked`.
fn hand_locked(hand: &[CardId], gotten: &CardSet, empty_is_locked: bool) -> bool {
    (empty_is_locked || !hand.is_empty()) && hand.iter().all(|card| gotten.contains(card))
}

/// The latest player action (not a draw) before `turn`.
fn previous_action(view: &PlayerView, turn: u32) -> Option<&ObservedHistoryEntry> {
    view.history
        .iter()
        .rev()
        .find(|prior| prior.turn < turn && prior.event.acting_player().is_some())
}

/// Whether a Bluff on `focus` can be one-away from playable through clued
/// connectors in `hands`: cards for which `clued` holds, whose identity
/// as `connector` reads it fills the gap above `height`.
fn bluff_through_clued_connectors(
    hands: &[Vec<CardId>],
    height: u8,
    focus: Card,
    clued: impl Fn(CardId) -> bool,
    connector: impl Fn(CardId) -> Option<Card>,
) -> bool {
    bluff_through_clued_cards(usize::from(height), focus, |needed| {
        hands
            .iter()
            .flatten()
            .any(|card| clued(*card) && connector(*card) == Some(needed))
    })
}

/// A 4 Charm needs at least this many unassigned ranks in its Finesse.
/// <https://hanabi.github.io/level-23/#the-4-charm>
const FOUR_CHARM_UNASSIGNED_RANKS: usize = 3;

/// Whether `identity` can be a 4 Charm focus: a 4 whose suit has no cards
/// played.
fn is_four_charm_identity(identity: Card, stack_heights: [u8; 5]) -> bool {
    identity.rank == Rank::Four && stack_heights[identity.suit.index()] == 0
}

/// Whether some reading of the clue Prompts a card clued before `turn`,
/// which excludes a 4 Charm.
fn prompts_previously_clued_card(
    meaning: &HGroupClueInterpretation,
    view: &PlayerView,
    turn: u32,
) -> bool {
    meaning.hypotheses.iter().any(|hypothesis| {
        hypothesis.connection_steps.iter().any(|step| {
            step.kind == HGroupConnectionKind::Prompt
                && step
                    .cards
                    .iter()
                    .any(|card| was_clued_before(view, turn, *card))
        })
    })
}

/// Whether a same-turn Critical Color Bluff or Double Bluff reading
/// excludes a 4 Charm.
fn bluff_excludes_four_charm(signals: &ConventionJournal, turn: u32) -> bool {
    signals.has_any_at_turn(
        turn,
        &[
            HGroupMoveKind::CriticalColorBluff,
            HGroupMoveKind::DoubleBluff,
        ],
    )
}

/// The ungotten card at Finesse Position `position` (0 is the first) in
/// `hand`, when the history shows it with an identity playable at
/// `stack_heights`. With `unknown_ok`, a card whose identity the history
/// does not show also qualifies.
fn playable_at_finesse_position(
    context: &HGroupTurnContext<'_>,
    hand: &[CardId],
    gotten: &CardSet,
    position: usize,
    stack_heights: [u8; 5],
    unknown_ok: bool,
) -> Option<CardId> {
    finesse_position_id(hand, gotten, position).filter(|card| {
        context
            .historical
            .identity(*card)
            .map_or(unknown_ok, |identity| {
                is_playable_at(stack_heights, identity)
            })
    })
}

/// Counts unassigned ranks in a prospective Finesse. Previously
/// clued exact connectors are Prompts and therefore do not count toward the
/// thresholds for a 4 Charm or 5 Color Ejection. Visible connections in other
/// hands also do not require blind plays in the reacting player's hand.
/// Source: <https://hanabi.github.io/level-23/#the-4-charm>
/// Source: <https://hanabi.github.io/level-16/#the-5-color-ejection-5ce>
pub(super) fn unassigned_finesse_ranks(
    view: &PlayerView,
    giver: PlayerId,
    actor: PlayerId,
    focus_identity: Card,
    stack_heights: [u8; 5],
    explicitly_clued: &CardSet,
    turn: u32,
) -> usize {
    // Interpret the clue using the hands and literal facts that existed then.
    // Later connector plays/draws must not turn an ordinary delayed clue into
    // a 5 Color Ejection and retract an established connector identity.
    let historical;
    let view = if turn < view.turn {
        historical = super::chop_safety::before_historical_turn(view, turn);
        &historical
    } else {
        view
    };
    let height = stack_heights[focus_identity.suit.index()];
    focus_identity
        .connectors(height)
        .filter(|&needed| {
            !view.hands[actor.index()].iter().any(|card| {
                explicitly_clued.contains(&card.id)
                    && was_clued_before(view, turn, card.id)
                    && (card.identity == Some(needed) || card.clues.pins(needed))
            }) && !view.hands.iter().enumerate().any(|(player, hand)| {
                // The giver cannot build the clue's connection through
                // identities hidden in their own hand. Another observer's
                // ability to see those cards does not change this.
                if player == actor.index() {
                    return false;
                }
                if player == giver.index() {
                    // The exception is a clued card the giver has settled
                    // for themselves; only the giver's own reading knows it.
                    return view.observer == giver
                        && hand.iter().any(|card| {
                            was_clued_before(view, turn, card.id)
                                && super::identity::settled_own_identity_before(view, card.id, turn)
                                    == Some(needed)
                        });
                }
                // A visible face alone is not a connector: it must be a
                // Prompt, or reachable through successful finesse layers.
                hand.iter().any(|card| {
                    explicitly_clued.contains(&card.id)
                        && was_clued_before(view, turn, card.id)
                        && (card.identity == Some(needed) || card.clues.pins(needed))
                }) || super::interpretation::visible_finesse_connects_at(
                    hand,
                    needed,
                    None,
                    explicitly_clued,
                    &CardSet::default(),
                    true,
                    stack_heights,
                )
            })
        })
        .count()
}
