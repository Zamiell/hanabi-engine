use std::io::{self, BufRead, Read, Write};

use hanabi_core::{Card, PlayerView};
use hanabi_protocol::{HanabiLiveActionCommand, HanabiLiveSessionState, HanabiLiveSnapshot};
use hanabi_search::{
    ConventionInferences, HGroupInferences, IdentitySet, LogicalDeductions, PlannerConfig,
    PositionAnalysis, analyze_position,
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{CliError, LiveActionArguments};

pub(super) fn run(arguments: &LiveActionArguments) -> Result<(), CliError> {
    let mut json = String::new();
    io::stdin()
        .read_to_string(&mut json)
        .map_err(CliError::ReadLiveSnapshot)?;
    let snapshot = HanabiLiveSnapshot::from_json(&json).map_err(CliError::LiveSnapshot)?;
    let view = snapshot.player_view().map_err(CliError::LiveSnapshot)?;
    let decision = decide(snapshot.table_id(), &view, arguments)?;
    let output = if arguments.include_planning_details {
        serde_json::to_string(&decision)
    } else {
        serde_json::to_string(&decision.action)
    }
    .map_err(CliError::SerializeReport)?;
    println!("{output}");
    Ok(())
}

pub(super) fn run_session(arguments: &LiveActionArguments) -> Result<(), CliError> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut output = stdout.lock();
    let mut session = HanabiLiveSessionState::new();

    for line in stdin.lock().lines() {
        let line = line.map_err(CliError::ReadLiveSnapshot)?;
        if line.trim().is_empty() {
            continue;
        }
        let response = match session.apply_json(&line).map_err(CliError::LiveSnapshot) {
            Ok((table_id, view)) => decide(table_id, &view, arguments),
            Err(error) => Err(error),
        };
        match response {
            Ok(decision) => {
                if arguments.include_planning_details {
                    serde_json::to_writer(&mut output, &decision)
                        .map_err(CliError::SerializeReport)?;
                } else {
                    serde_json::to_writer(&mut output, &decision.action)
                        .map_err(CliError::SerializeReport)?;
                }
            }
            Err(error) => {
                serde_json::to_writer(
                    &mut output,
                    &LiveSessionErrorResponse {
                        error: error.to_string(),
                    },
                )
                .map_err(CliError::SerializeReport)?;
            }
        }
        writeln!(output).map_err(CliError::WriteLiveSession)?;
        output.flush().map_err(CliError::WriteLiveSession)?;
    }
    Ok(())
}

fn decide(
    table_id: u64,
    view: &PlayerView,
    arguments: &LiveActionArguments,
) -> Result<LiveDecisionResponse, CliError> {
    let analysis = analyze_position(
        view,
        arguments.convention,
        PlannerConfig {
            objective: arguments.objective,
            exact_world_limit: arguments.exact_world_limit,
            exact_node_limit: arguments.exact_node_limit,
            move_time_limit: std::time::Duration::from_millis(arguments.move_time_ms),
        },
    )
    .map_err(CliError::AnalyzePosition)?;
    Ok(LiveDecisionResponse {
        action: HanabiLiveActionCommand::from_engine_action(table_id, analysis.planner.best_action),
        logical_deductions: if arguments.include_planning_details {
            logical_deductions_json(analysis.information.deductions())
        } else {
            Value::Null
        },
        convention_inferences: if arguments.include_planning_details {
            convention_inferences_json(analysis.convention_analysis.inferences.clone())
        } else {
            Value::Null
        },
        planning: if arguments.include_planning_details {
            planning_json(table_id, &analysis, arguments.objective)
        } else {
            Value::Null
        },
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LiveDecisionResponse {
    action: HanabiLiveActionCommand,
    logical_deductions: Value,
    convention_inferences: Value,
    planning: Value,
}

fn logical_deductions_json(deductions: &LogicalDeductions) -> Value {
    let own_cards = deductions
        .unknown_hand_cards()
        .iter()
        .map(|card| {
            json!({
                "card": card.index(),
                "possibleIdentities": deductions
                    .possible_identities(*card)
                    .map_or_else(Vec::new, identity_set_json),
            })
        })
        .collect::<Vec<_>>();
    json!({"ownCards": own_cards})
}

pub(crate) fn convention_inferences_json(inferences: ConventionInferences) -> Value {
    match inferences {
        ConventionInferences::None => json!({"framework": "none"}),
        ConventionInferences::HGroup(inferences) => h_group_inferences_json(&inferences),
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
                "target": signal.target.map(hanabi_core::PlayerId::index),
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
            .map(|card| card.map(hanabi_core::CardId::index))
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

fn planning_json(
    table_id: u64,
    analysis: &PositionAnalysis,
    objective: hanabi_search::PlanningObjective,
) -> Value {
    let mut planning = json!({
        "convention": analysis.convention.id(),
        "profile": analysis.convention.profile().map(|profile| profile.to_string()),
        "rulesetRevision": analysis.convention.ruleset_revision(),
        "objective": objective.to_string(),
    });
    planning
        .as_object_mut()
        .expect("planning metadata is an object")
        .extend(
            planner_details_json(table_id, analysis.planner.best_action, &analysis.planner)
                .as_object()
                .expect("planning details are an object")
                .clone(),
        );
    planning
}

pub(crate) fn planner_details_json(
    table_id: u64,
    best_action: hanabi_core::Action,
    result: &hanabi_search::PlannerResult,
) -> Value {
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
        "rootActions": result.root_actions.iter().map(|evaluation| json!({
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
            "symbolicLine": {
                "stopReason": format!("{:?}", evaluation.symbolic_line.stop_reason),
                "actions": evaluation.symbolic_line.actions,
                "scoreGain": evaluation.symbolic_line.score_gain,
                "discards": evaluation.symbolic_line.discards,
                "cluesSpent": evaluation.symbolic_line.clues_spent,
                "cluesGained": evaluation.symbolic_line.clues_gained,
                "strikes": evaluation.symbolic_line.strikes,
                "positionValue": evaluation.symbolic_line.position_value.map(position_value_json),
                "firstRotation": evaluation.symbolic_line.first_rotation.map(|checkpoint| json!({
                    "actions": checkpoint.actions,
                    "discards": checkpoint.discards,
                    "positionValue": position_value_json(checkpoint.value),
                })),
                "identityBranch": matches!(
                    evaluation.symbolic_line.stop_reason,
                    hanabi_search::SymbolicStopReason::UnknownIdentity
                ),
                "interpretationBranch": matches!(
                    evaluation.symbolic_line.stop_reason,
                    hanabi_search::SymbolicStopReason::UnknownInterpretation
                ),
                "reachedLimit": matches!(
                    evaluation.symbolic_line.stop_reason,
                    hanabi_search::SymbolicStopReason::Limit
                ),
            },
            "exact": evaluation.exact.map(|exact| json!({
                "worlds": exact.worlds,
                "perfectWorlds": exact.perfect_worlds,
                "perfectRate": exact.perfect_rate(),
                "scoreSum": exact.score_sum,
                "expectedScore": exact.expected_score(),
                "strikeoutWorlds": exact.strikeout_worlds,
                "strikeoutRate": exact.strikeout_rate(),
                "scoreCeilingSum": exact.score_ceiling_sum,
                "expectedScoreCeiling": exact.expected_score_ceiling(),
            })),
        })).collect::<Vec<_>>(),
    })
}

fn card_ids_json(cards: &[hanabi_core::CardId]) -> Vec<usize> {
    cards.iter().map(|card| card.index()).collect()
}

pub(crate) fn position_value_json(value: hanabi_search::ProjectedPositionValue) -> Value {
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
        "turn": step.turn + 1, "actor": step.projected.actor.index(),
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

pub(crate) fn projection_evidence_json(
    table_id: u64,
    evidence: &hanabi_search::ProjectionEvidence,
) -> Value {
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
            "turn": branch.turn + 1, "touched": branch.touched.iter().map(|card| card.index()).collect::<Vec<_>>(),
            "projection": projection_evidence_json(table_id, &branch.continuation),
        })).collect::<Vec<_>>(),
        "discardBranches": evidence.discard_branches.iter().map(|branch| json!({
            "turn": branch.turn + 1, "card": branch.card.index(),
            "identity": identity_json(branch.identity),
            "projection": projection_evidence_json(table_id, &branch.continuation),
        })).collect::<Vec<_>>(),
        "privateBranches": evidence.private_branches.iter().map(|branch| json!({
            "turn": branch.turn + 1, "actor": branch.actor.index(),
            "assignments": branch.assignments.iter().map(|(card, identity)| json!({
                "card": card.index(), "identity": identity_json(*identity),
            })).collect::<Vec<_>>(),
            "projection": projection_evidence_json(table_id, &branch.continuation),
        })).collect::<Vec<_>>(),
        "assumptions": evidence.assumptions.iter().map(|assumption| json!({
            "turn": assumption.turn + 1,
            "sourceObserver": assumption.source_observer.index(),
            "modeledObserver": assumption.modeled_observer.index(),
            "card": assumption.card.index(), "identity": identity_json(assumption.identity),
            "dependencies": assumption.dependencies.iter().map(|d| json!({
                "originTurn":d.origin_turn+1,"focus":d.focus.index(),
                "responseActor":d.response_actor.index(),"decisionTurn":d.decision_turn+1,
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "steps": evidence.steps.iter().map(|step| projected_step_json(table_id, step)).collect::<Vec<_>>(),
        "alternatives": evidence.alternatives.iter().map(|alternative| json!({
            "afterStep": alternative.after_step, "if": condition_json(alternative.condition),
            "followUp": projected_step_json(table_id, &alternative.follow_up),
            "latestTurn": alternative.latest_turn + 1,
            "resources": {"initialTokens": alternative.resources.initial_tokens,
                "tokens": alternative.resources.tokens,
                "unfundedTurn": alternative.resources.unfunded_turn.map(|turn| turn + 1)},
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
                "evidenceTurn": assessment.requirement.evidence_turn + 1,
                "requirement": format!("{:?}", assessment.requirement.kind),
                "status": status, "witness": witness.map(condition_json)})
        }).collect::<Vec<_>>(),
        "windows": evidence.windows.iter().map(|window| json!({
            "turn": window.turn + 1, "actor": window.actor.index(), "earlyGame": window.early_game,
            "commitment": window.commitment.map(|commitment| format!("{commitment:?}")),
        })).collect::<Vec<_>>(),
        "resources": {
            "initialTokens": evidence.resources.initial_tokens, "tokens": evidence.resources.tokens,
            "unfundedTurn": evidence.resources.unfunded_turn.map(|turn| turn + 1),
            "transitions": evidence.resources.transitions.iter().map(|entry| json!({
                "turn": entry.turn + 1, "before": entry.before, "spent": entry.spent,
                "gained": entry.gained, "after": entry.after,
            })).collect::<Vec<_>>(),
        },
    })
}

fn identity_set_json(identities: IdentitySet) -> Vec<Value> {
    identities.iter().map(identity_json).collect()
}

pub(crate) fn identity_json(card: Card) -> Value {
    json!({"suit": card.suit.to_string(), "rank": card.rank.number()})
}

#[derive(Serialize)]
struct LiveSessionErrorResponse {
    error: String,
}
