//! JSON serializers shared by the live-action envelope and `analyze --explain`.

use hanabi_core::{Action, Card, CardId, PlayerId};
use hanabi_protocol::HanabiLiveActionCommand;
use hanabi_search::{
    ConventionInferences, ExactActionValue, HGroupInferences, IdentitySet, PlannerActionEvaluation,
    PlannerResult, ProjectedPositionValue, ProjectionEvidence, SymbolicLineOutcome,
};
use serde_json::{Value, json};

use crate::live_position;

pub(crate) fn convention_inferences_json(inferences: &ConventionInferences) -> Value {
    match inferences {
        ConventionInferences::None => json!({"framework": "none"}),
        ConventionInferences::HGroup(inferences) => h_group_inferences_json(inferences),
        _ => json!({"framework": "unknown"}),
    }
}

fn h_group_inferences_json(inferences: &HGroupInferences) -> Value {
    let saved = inferences.saved_cards().collect::<Vec<_>>();
    let connection = inferences.connection.map(|connection| {
        json!({
            "card": connection.card.index(),
            "identity": identity_json(connection.identity),
            "kind": format!("{:?}", connection.kind),
            "focus": connection.focus.index(),
        })
    });
    let cards = inferences
        .cards
        .iter()
        .map(|card| {
            json!({
                "card": card.card.index(),
                "possibleIdentities": identity_set_json(card.identities),
                "focused": card.focused,
                "saved": card.saved,
                "finessed": card.play_obligation.is_some(),
            })
        })
        .collect::<Vec<_>>();
    let promises = inferences
        .connection_promises
        .iter()
        .map(|promise| {
            json!({
                "cards": promise.cards.iter().map(|card| card.index()).collect::<Vec<_>>(),
                "identity": identity_json(promise.identity),
            })
        })
        .collect::<Vec<_>>();
    let signals = inferences
        .signals
        .iter()
        .map(|signal| {
            json!({
                "turn": signal.turn,
                "actor": signal.actor.index(),
                "target": signal.target.map(PlayerId::index),
                "kind": format!("{:?}", signal.kind),
                "cards": signal.cards.iter().map(|card| card.index()).collect::<Vec<_>>(),
                "identity": signal.identity.map(identity_json),
            })
        })
        .collect::<Vec<_>>();
    let clues = inferences
        .clues
        .iter()
        .map(|clue| {
            json!({
                "turn": clue.turn,
                "giver": clue.giver.index(),
                "target": clue.target.index(),
                "clue": format!("{:?}", clue.clue),
                "focus": clue.focus.index(),
                "focusWasChop": clue.focus_was_chop,
                "kind": format!("{:?}", clue.kind),
                "focusIdentities": identity_set_json(clue.focus_identities),
                "playIdentities": identity_set_json(clue.play_identities),
                "saveIdentities": identity_set_json(clue.save_identities),
            })
        })
        .collect::<Vec<_>>();
    json!({
        "framework": "h-group",
        "phase": format!("{:?}", inferences.phase),
        "earlyGame": inferences.early_game,
        "chops": inferences
            .chops
            .iter()
            .map(|card| card.map(CardId::index))
            .collect::<Vec<_>>(),
        "playableNow": card_ids_json(&inferences.playable_now),
        "saved": card_ids_json(&saved),
        "discardNow": card_ids_json(&inferences.discard_now),
        "invisiblyClued": card_ids_json(&inferences.invisibly_clued),
        "chopMoved": card_ids_json(&inferences.chop_moved),
        "mustClue": inferences
            .must_clue
            .iter()
            .map(|player| player.index())
            .collect::<Vec<_>>(),
        "connection": connection,
        "cards": cards,
        "connectionPromises": promises,
        "signals": signals,
        "clues": clues,
    })
}

/// The planner's search summary and pairwise comparisons, without its root
/// actions.
pub(crate) fn planner_summary_json(table_id: u64, result: &PlannerResult) -> Value {
    json!({
        "phase": match result.phase {
            hanabi_search::PlannerPhase::Symbolic => "symbolic",
            hanabi_search::PlannerPhase::Exact => "exact",
        },
        "consideredWorlds": result.world_count.worlds(),
        "worldCountExact": result.world_count.is_exact(),
        "exactNodes": result.exact_nodes,
        "budgetExhausted": result.budget_exhausted,
        "exactStatus": format!("{:?}", result.exact_status),
        "comparisons": result.comparisons.iter().map(|comparison| json!({
            "left": HanabiLiveActionCommand::from_engine_action(table_id, comparison.left),
            "right": HanabiLiveActionCommand::from_engine_action(table_id, comparison.right),
            "preferred": HanabiLiveActionCommand::from_engine_action(table_id, comparison.preferred),
            "endpoint": format!("{:?}", comparison.endpoint),
            "reason": format!("{:?}", comparison.reason),
            "inCycle": comparison.in_cycle,
        })).collect::<Vec<_>>(),
    })
}

/// [`planner_summary_json`] plus every root action's evaluation.
pub(crate) fn planner_details_json(
    table_id: u64,
    best_action: Action,
    result: &PlannerResult,
) -> Value {
    let mut details = planner_summary_json(table_id, result);
    details["rootActions"] = result
        .root_actions
        .iter()
        .map(|evaluation| root_action_json(table_id, best_action, evaluation))
        .collect();
    details
}

fn root_action_json(
    table_id: u64,
    best_action: Action,
    evaluation: &PlannerActionEvaluation,
) -> Value {
    json!({
        "action": HanabiLiveActionCommand::from_engine_action(table_id, evaluation.action),
        "selected": evaluation.action == best_action,
        "conventionPriority": evaluation.preference.within_category(),
        "policyTier": format!("{:?}", evaluation.preference.policy_tier()),
        "advancesTerminalPlan": evaluation.preference.advances_terminal_plan(),
        "preference": {
            "terminalProgress": evaluation.preference.advances_terminal_plan(),
            "withinCategory": evaluation.preference.within_category(),
        },
        "projectionEvaluated": evaluation.projection_evaluated,
        "projection": projection_evidence_json(table_id, &evaluation.projection),
        "certainlyPlayable": evaluation.certainly_playable,
        "certainlyUseless": evaluation.certainly_useless,
        "newlyTouched": evaluation.newly_touched,
        "immediatelyPlayableTouched": evaluation.immediately_playable_touched,
        "criticalTouched": evaluation.critical_touched,
        "oldestCardTouched": evaluation.oldest_card_touched,
        "symbolicLine": symbolic_line_json(&evaluation.symbolic_line),
        "exact": evaluation.exact.map(exact_json),
    })
}

/// A root action's symbolic line, as in the planning envelope.
pub(crate) fn symbolic_line_json(line: &SymbolicLineOutcome) -> Value {
    json!({
        "stopReason": format!("{:?}", line.stop_reason),
        "actions": line.actions,
        "scoreGain": line.score_gain,
        "discards": line.discards,
        "cluesSpent": line.clues_spent,
        "cluesGained": line.clues_gained,
        "strikes": line.strikes,
        "positionValue": line.position_value.map(position_value_json),
        "firstRotation": line.first_rotation.map(|checkpoint| json!({
            "actions": checkpoint.actions,
            "discards": checkpoint.discards,
            "positionValue": position_value_json(checkpoint.value),
        })),
        "identityBranch": matches!(
            line.stop_reason,
            hanabi_search::SymbolicStopReason::UnknownIdentity
        ),
        "interpretationBranch": matches!(
            line.stop_reason,
            hanabi_search::SymbolicStopReason::UnknownInterpretation
        ),
        "reachedLimit": matches!(
            line.stop_reason,
            hanabi_search::SymbolicStopReason::Limit
        ),
    })
}

/// A root action's complete exact-search outcome.
pub(crate) fn exact_json(exact: ExactActionValue) -> Value {
    json!({
        "worlds": exact.worlds,
        "perfectWorlds": exact.perfect_worlds,
        "perfectRate": exact.perfect_rate(),
        "scoreSum": exact.score_sum,
        "expectedScore": exact.expected_score(),
        "strikeoutWorlds": exact.strikeout_worlds,
        "strikeoutRate": exact.strikeout_rate(),
        "scoreCeilingSum": exact.score_ceiling_sum,
        "expectedScoreCeiling": exact.expected_score_ceiling(),
    })
}

fn card_ids_json(cards: &[CardId]) -> Vec<usize> {
    cards.iter().map(|card| card.index()).collect()
}

pub(crate) fn position_value_json(value: ProjectedPositionValue) -> Value {
    let quality = |cards: hanabi_search::SecuredCardQuality| {
        cards
            .cards()
            .map(|(rank, missing, successor)| {
                json!({
                    "rank": rank.number(), "missingPredecessors": missing,
                    "visibleSuccessor": successor,
                })
            })
            .collect::<Vec<_>>()
    };
    json!({
        "score": value.score,
        "clues": value.clues,
        "exposedCriticalChops": value.exposed_critical_chops,
        "exposedBottomDeckChops": value.exposed_bottom_deck_chops,
        "blockedCluedCards": value.blocked_clued_cards,
        "securedFuturePlays": value.secured_future_plays,
        "securedCardQuality": quality(value.secured_card_quality),
        "exposedChopQuality": quality(value.exposed_chop_quality),
        "committedFuturePlays": value.committed_future_plays,
        "identifiedFuturePlays": value.identified_future_plays,
        "protectedBottomDeckRisks": value.protected_bottom_deck_risks,
        "visibleSuccessors": value.visible_successors,
        "finesseOpportunities": value.finesse_opportunities,
        "conditionalSuccessors": value.conditional_successors,
        "clueDemand": value.clue_demand,
        "savePressure": value.save_pressure,
        "foregoneTouchOpportunities": value.foregone_touch_opportunities,
        "playableFinesseOpportunities": value.playable_finesse_opportunities,
    })
}

fn projected_step_json(table_id: u64, step: &hanabi_search::PlanStep) -> Value {
    json!({
        "interpretedIdentities": step.interpreted_identities.map(|identities| identities.iter().map(identity_json).collect::<Vec<_>>()),
        "turn": live_position(step.turn), "actor": step.projected.actor.index(),
        "action": HanabiLiveActionCommand::from_engine_action(table_id, step.projected.action),
        "dependsOn": step.depends_on,
        "scoreGain": step.consequences.score_gain, "strikes": step.consequences.strikes,
        "cluesSpent": step.consequences.clues_spent, "cluesGained": step.consequences.clues_gained,
        "discards": step.consequences.discards,
        "savePrincipleViolation": step.consequences.save_principle_violation.map(|reason| format!("{reason:?}")),
        "bottomDeckRisk": step.consequences.bottom_deck_risk.map(|card| json!({
            "suitIndex": card.suit.index(), "rank": card.rank.number(),
        })),
        "assumed": step.consequences.assumed,
        "possibleBottomDeckRisk": step.consequences.possible_bottom_deck_risk.map(|card| json!({
            "suitIndex": card.suit.index(), "rank": card.rank.number(),
        })),
    })
}

fn condition_json(condition: hanabi_search::HiddenCardCondition) -> Value {
    json!({"observer": condition.observer.index(), "owner": condition.owner.index(),
        "card": condition.card.index(), "identity": identity_json(condition.identity)})
}

pub(crate) fn projection_evidence_json(table_id: u64, evidence: &ProjectionEvidence) -> Value {
    json!({
        "checkpoints": evidence.checkpoints.iter().map(|checkpoint| json!({
            "actions": checkpoint.actions, "discards": checkpoint.discards,
            "positionValue": position_value_json(checkpoint.value),
        })).collect::<Vec<_>>(),
        "unresolvedDiscardRisk": evidence.unresolved_discard.filter(|discard| discard.bottom_deck_risk).map(|discard| discard.card.index()),
        "unresolvedDiscard": evidence.unresolved_discard.map(|discard| serde_json::json!({
            "card": discard.card.index(),
            "bottomDeckRisk": discard.bottom_deck_risk,
            "requiredProtection": discard.required_protection,
            "strategicallySelected": discard.strategically_selected,
        })),
        "clueBranches": evidence.clue_branches.iter().map(|branch| json!({
            "turn": live_position(branch.turn), "touched": branch.touched.iter().map(|card| card.index()).collect::<Vec<_>>(),
            "projection": projection_evidence_json(table_id, &branch.continuation),
        })).collect::<Vec<_>>(),
        "discardBranches": evidence.discard_branches.iter().map(|branch| json!({
            "turn": live_position(branch.turn), "card": branch.card.index(),
            "identity": identity_json(branch.identity),
            "projection": projection_evidence_json(table_id, &branch.continuation),
        })).collect::<Vec<_>>(),
        "privateBranches": evidence.private_branches.iter().map(|branch| json!({
            "turn": live_position(branch.turn), "actor": branch.actor.index(),
            "assignments": branch.assignments.iter().map(|(card, identity)| json!({
                "card": card.index(), "identity": identity_json(*identity),
            })).collect::<Vec<_>>(),
            "projection": projection_evidence_json(table_id, &branch.continuation),
        })).collect::<Vec<_>>(),
        "assumptions": evidence.assumptions.iter().map(|assumption| json!({
            "turn": live_position(assumption.turn),
            "sourceObserver": assumption.source_observer.index(),
            "modeledObserver": assumption.modeled_observer.index(),
            "card": assumption.card.index(), "identity": identity_json(assumption.identity),
            "dependencies": assumption.dependencies.iter().map(|d| json!({
                "originTurn":live_position(d.origin_turn),"focus":d.focus.index(),
                "responseActor":d.response_actor.index(),"decisionTurn":live_position(d.decision_turn),
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "steps": evidence.steps.iter().map(|step| projected_step_json(table_id, step)).collect::<Vec<_>>(),
        "alternatives": evidence.alternatives.iter().map(|alternative| json!({
            "afterStep": alternative.after_step, "if": condition_json(alternative.condition),
            "followUp": projected_step_json(table_id, &alternative.follow_up),
            "latestTurn": live_position(alternative.latest_turn),
            "resources": {"initialTokens": alternative.resources.initial_tokens,
                "tokens": alternative.resources.tokens,
                "unfundedTurn": alternative.resources.unfunded_turn.map(live_position)},
        })).collect::<Vec<_>>(),
        "frontier": format!("{:?}", evidence.frontier),
        "dependencies": evidence.dependencies.iter().map(|assessment| {
            let (status, witness) = match &assessment.status {
                hanabi_search::DependencyStatus::Supported => ("supported", None),
                hanabi_search::DependencyStatus::Conditional { witness } => ("conditional", *witness),
                hanabi_search::DependencyStatus::Contradicted => ("contradicted", None),
            };
            json!({"actor": assessment.requirement.actor.index(),
                "action": HanabiLiveActionCommand::from_engine_action(table_id, assessment.requirement.action),
                "evidenceTurn": live_position(assessment.requirement.evidence_turn),
                "requirement": format!("{:?}", assessment.requirement.kind),
                "status": status, "witness": witness.map(condition_json)})
        }).collect::<Vec<_>>(),
        "windows": evidence.windows.iter().map(|window| json!({
            "turn": live_position(window.turn), "actor": window.actor.index(), "earlyGame": window.early_game,
            "commitment": window.commitment.map(|commitment| format!("{commitment:?}")),
        })).collect::<Vec<_>>(),
        "resources": {
            "initialTokens": evidence.resources.initial_tokens, "tokens": evidence.resources.tokens,
            "unfundedTurn": evidence.resources.unfunded_turn.map(live_position),
            "transitions": evidence.resources.transitions.iter().map(|entry| json!({
                "turn": live_position(entry.turn), "before": entry.before, "spent": entry.spent,
                "gained": entry.gained, "after": entry.after,
            })).collect::<Vec<_>>(),
        },
    })
}

pub(crate) fn identity_set_json(identities: IdentitySet) -> Vec<Value> {
    identities.iter().map(identity_json).collect()
}

pub(crate) fn identity_json(card: Card) -> Value {
    json!({"suit": card.suit.to_string(), "rank": card.rank.number()})
}
