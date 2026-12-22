//! Executable H-Group rule registry.
//!
//! Real history and prospective transitions both enter convention inference
//! through `replay_h_group_inner`, so keeping post-event dispatch here gives
//! both paths the same ordered rule execution rather than parallel `if`
//! ladders.

use hanabi_core::PlayerView;

use super::{
    model::FixObligation,
    recognition::{
        apply_bluff_effects, apply_charm_effects, apply_chop_move_rule, apply_context_effects,
        apply_double_bluff_effects, apply_duplication_effects, apply_ejection_discharge_effects,
        apply_elimination_effects, apply_elimination_resolution_effects,
        apply_emergency_discard_effects, apply_extra_effects, apply_five_tech_effects,
        apply_ignition_effects, apply_intermediate_bluff_effects, apply_level_three_effects,
        apply_level_two_effects, apply_max_special_effects, apply_out_of_order_effects,
        apply_phantom_effects, apply_positional_effects, apply_priority_effects,
        apply_resolved_bluff_effects, apply_special_finesse_discard_effects, apply_stall_effects,
        apply_tempo_effects, apply_transfer_effects, apply_trash_connection_refinements,
        apply_trash_effects, apply_unnecessary_move_effects,
    },
    rule_effects::HGroupRuleEffects,
    rules::{HGroupRuleId, POST_EVENT_RULES, rule_enabled},
    transition::{
        ConventionTransitionDelta, ConventionTransitionResult, MutationDomain, MutationSet,
        RuleProposal,
    },
    turn_context::HGroupTurnContext,
};
use crate::HGroupProfile;

/// Capability bundle for one rule-engine pass. Callers cannot accidentally
/// pair a historical turn context with a different observer view or profile.
pub(super) struct RuleExecutionContext<'a> {
    turn: &'a HGroupTurnContext<'a>,
    view: &'a PlayerView,
    profile: HGroupProfile,
}

impl<'a> RuleExecutionContext<'a> {
    pub(super) const fn new(
        turn: &'a HGroupTurnContext<'a>,
        view: &'a PlayerView,
        profile: HGroupProfile,
    ) -> Self {
        Self {
            turn,
            view,
            profile,
        }
    }
}

/// Semantic execution order. It is intentionally not numerical level order:
/// refinements such as Elimination and Phantom Playable must run before the
/// lower-level rule whose provisional meaning they replace.
pub(super) fn apply_post_event_rules(
    execution: &RuleExecutionContext<'_>,
    effects: &mut HGroupRuleEffects<'_>,
) -> ConventionTransitionResult {
    let context = execution.turn;
    let profile = execution.profile;
    let mut proposals = Vec::new();
    // The reducer has already classified a fully clued terminal position.
    // No later recognizer may reinterpret its Burn as a new play/save signal.
    if effects
        .signals
        .has_at_turn(context.entry.turn, super::move_kind::HGroupMoveKind::Burn)
    {
        return ConventionTransitionResult {
            turn: context.entry.turn,
            proposals,
            delta: ConventionTransitionDelta::default(),
        };
    }
    for spec in POST_EVENT_RULES {
        if rule_enabled(profile, spec.id) {
            let before = RuleStateFingerprint::capture(effects);
            let signal_start = effects.signals.len();
            let promise_start = effects.pending.transitions().len();
            apply_rule(spec.id, execution, effects);
            effects.reconcile_connection_lifecycles(promise_start);
            effects.reconcile_card_sources(
                &before.cards,
                super::ledger::EffectSource::Rule {
                    turn: context.entry.turn,
                    rule: spec.id,
                },
            );
            let after = RuleStateFingerprint::capture(effects);
            let signal_end = effects.signals.len();
            let promise_end = effects.pending.transitions().len();
            let mut mutations = before.changed_domains(&after);
            if signal_start != signal_end {
                mutations.insert(MutationDomain::CurrentFacts);
            }
            let proposal = RuleProposal {
                rule: spec.id,
                phase: spec.phase,
                signal_range: signal_start..signal_end,
                promise_transition_range: promise_start..promise_end,
                mutations,
                card_changes: before.cards.changes_to(&after.cards),
            };
            if !proposal.is_empty() {
                proposals.push(proposal);
            }
        }
    }
    ConventionTransitionResult {
        turn: context.entry.turn,
        proposals,
        delta: ConventionTransitionDelta::default(),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct RuleStateFingerprint {
    cards: super::ledger::ConventionCardSetSnapshot,
    connections: (usize, usize),
    must_clue: usize,
    required_discards: usize,
    implicit_saves: usize,
    required_fixes: Vec<FixObligation>,
}

impl RuleStateFingerprint {
    fn capture(effects: &HGroupRuleEffects<'_>) -> Self {
        Self {
            cards: effects.card_snapshot(),
            connections: (effects.pending.len(), effects.pending.transitions().len()),
            must_clue: effects.must_clue.len(),
            required_discards: effects.discard_now.len(),
            implicit_saves: effects.implicit_saves.len(),
            required_fixes: effects.required_fixes.iter().collect(),
        }
    }

    fn changed_domains(&self, after: &Self) -> MutationSet {
        let checks = [
            (
                self.cards.invisibly_clued != after.cards.invisibly_clued,
                MutationDomain::InvisibleClues,
            ),
            (
                self.cards.already_playing != after.cards.already_playing,
                MutationDomain::PlayingPromises,
            ),
            (
                self.connections != after.connections,
                MutationDomain::Connections,
            ),
            (
                self.cards.chop_moved != after.cards.chop_moved,
                MutationDomain::ChopMovement,
            ),
            (self.must_clue != after.must_clue, MutationDomain::MustClue),
            (
                self.cards.forced_playable != after.cards.forced_playable,
                MutationDomain::ForcedPlays,
            ),
            (
                self.required_discards != after.required_discards,
                MutationDomain::RequiredDiscards,
            ),
            (
                self.implicit_saves != after.implicit_saves,
                MutationDomain::ImplicitSaves,
            ),
            (
                self.required_fixes != after.required_fixes,
                MutationDomain::RequiredFix,
            ),
        ];
        let mut mutations = MutationSet::default();
        for (changed, domain) in checks {
            if changed {
                mutations.insert(domain);
            }
        }
        mutations
    }
}

fn apply_rule(
    rule: HGroupRuleId,
    execution: &RuleExecutionContext<'_>,
    effects: &mut HGroupRuleEffects<'_>,
) {
    let context = execution.turn;
    let view = execution.view;
    let profile = execution.profile;
    match rule {
        HGroupRuleId::Priority => apply_priority_effects(context, view, effects),
        HGroupRuleId::BasicMoves => apply_level_two_effects(context, view, effects),
        HGroupRuleId::BasicStrategy => apply_level_three_effects(context, view, effects),
        HGroupRuleId::Elimination => {
            apply_elimination_effects(context, view, effects);
            apply_elimination_resolution_effects(context, view, effects);
        }
        HGroupRuleId::ChopMoves => apply_chop_move_rule(context, view, effects, profile),
        HGroupRuleId::TempoCluesAndClarity => apply_tempo_effects(context, view, effects, profile),
        HGroupRuleId::EmergencyDiscards => {
            apply_emergency_discard_effects(context, view, effects, profile);
        }
        HGroupRuleId::PhantomPlayable => apply_phantom_effects(context, view, effects),
        HGroupRuleId::EndGame => apply_positional_effects(context, view, effects),
        HGroupRuleId::Stalling => apply_stall_effects(context, view, effects),
        HGroupRuleId::SpecialDiscards => {
            apply_special_finesse_discard_effects(context, view, effects);
            apply_transfer_effects(context, view, effects);
        }
        HGroupRuleId::Bluffs => {
            // A play immediately following a Bluff clue disambiguates the
            // clue's competing direct/Finesse interpretations. Keep that
            // lifecycle transition in the same rule pipeline used for real
            // history and projected continuations.
            apply_resolved_bluff_effects(context.entry, view, &context.before, effects);
            apply_bluff_effects(context, view, effects);
        }
        HGroupRuleId::Context => apply_context_effects(context, view, effects),
        HGroupRuleId::IntermediateBluffs => {
            apply_intermediate_bluff_effects(context, view, effects);
        }
        HGroupRuleId::TrashMoves => {
            apply_trash_effects(context, view, effects);
            apply_trash_connection_refinements(context, effects);
        }
        HGroupRuleId::DoubleBluffs => apply_double_bluff_effects(context, view, effects),
        HGroupRuleId::EjectionsAndDischarges => {
            apply_ejection_discharge_effects(context, view, effects, profile);
        }
        HGroupRuleId::Duplication => apply_duplication_effects(context, view, effects),
        HGroupRuleId::FiveTech => apply_five_tech_effects(context, view, effects),
        HGroupRuleId::OutOfOrderPlay => apply_out_of_order_effects(context, view, effects),
        HGroupRuleId::Ignition => apply_ignition_effects(context, view, effects),
        HGroupRuleId::Charms => apply_charm_effects(context, view, effects),
        HGroupRuleId::UnnecessaryMoves => apply_unnecessary_move_effects(context, view, effects),
        HGroupRuleId::Extras => {
            apply_extra_effects(context, view, effects);
            apply_max_special_effects(context, view, effects);
        }
        HGroupRuleId::Basic | HGroupRuleId::SpecialFinesses => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_post_event_rule_is_dispatched_once() {
        let mut unique = POST_EVENT_RULES
            .iter()
            .map(|spec| spec.id)
            .collect::<Vec<_>>();
        unique.sort_unstable_by_key(|rule| *rule as u8);
        unique.dedup();
        assert_eq!(unique.len(), POST_EVENT_RULES.len());
        assert!(!unique.contains(&HGroupRuleId::Basic));
        assert!(!unique.contains(&HGroupRuleId::SpecialFinesses));
    }
}
