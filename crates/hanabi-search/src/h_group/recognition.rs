//! Level-gated H-Group rule recognizers.
//!
//! Recognizers inspect one public-history event and emit semantic effects into
//! the shared reducer state. Replay orchestration and shared card semantics
//! remain in the parent module.

use super::bluff::{
    bluff_connector_is_promised, bluff_is_queued, bluff_through_clued_cards,
    connector_identity_before, literal_identity_through,
};
use super::primary::{
    prior_play_is_ready, prior_superposition, protected_identity_from_clues, strictly_narrows,
};
use super::{
    BluffTargetKind, Card, CardId, CardSet, Clue, ConnectionManager, ConnectionObligation,
    ConnectionTransitionReason, ConventionJournal, HGroupClueInterpretation, HGroupClueKind,
    HGroupConnectionKind, HGroupMoveKind, HGroupPhase, HGroupProfile, HGroupRuleEffects,
    HGroupRuleId, HGroupSaveKind, HGroupTurnContext, HGroupTurnSnapshot, IdentitySet,
    MAX_CLUE_TOKENS, ObservedEvent, ObservedHistoryEntry, PlayerId, PlayerView, PromiseId, Rank,
    RequiredFix, bluff_play_connects, bluff_target_kind_at, bluff_target_order_is_legal,
    card_is_trash, chop, finesse_position_id, five_chop_moved_card, five_pulled_card, focus,
    h_group_phase_at, has_higher_basic_priority, is_card_identity_accounted_trash,
    is_critical_save_identity, is_playable_at, is_playable_now, is_trash_at, protected_cards,
    push_signal, rule_enabled, was_clued_before,
};

mod basic;
mod bluffs;
mod charms;
mod chop_moves;
mod context;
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
pub(super) use priority::{apply_priority_effects, retract_loaded_priority};
pub(super) use special_discards::{apply_special_finesse_discard_effects, apply_transfer_effects};
pub(super) use stalling::apply_stall_effects;
pub(super) use tempo::apply_tempo_effects;
pub(super) use trash::{apply_trash_connection_refinements, apply_trash_effects};
pub(super) use unnecessary_moves::apply_unnecessary_move_effects;

fn same_turn_signal(signals: &ConventionJournal, turn: u32, kind: HGroupMoveKind) -> bool {
    signals.has_at_turn(turn, kind)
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
