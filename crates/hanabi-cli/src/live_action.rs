use std::io::{self, BufRead, Read, Write};

use hanabi_core::PlayerView;
use hanabi_protocol::{HanabiLiveActionCommand, HanabiLiveSessionState, HanabiLiveSnapshot};
use hanabi_search::{LogicalDeductions, PositionAnalysis, analyze_position};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    CliError, LiveActionArguments,
    json::{convention_inferences_json, identity_set_json, planner_details_json},
};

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
    let planning = &arguments.planning;
    let analysis = analyze_position(view, planning.convention, planning.planner_config())
        .map_err(CliError::AnalyzePosition)?;
    Ok(LiveDecisionResponse {
        action: HanabiLiveActionCommand::from_engine_action(table_id, analysis.planner.best_action),
        details: arguments.include_planning_details.then(|| PlanningDetails {
            logical_deductions: logical_deductions_json(analysis.information.deductions()),
            convention_inferences: convention_inferences_json(
                &analysis.convention_analysis.inferences,
            ),
            planning: planning_json(table_id, &analysis, planning.objective),
        }),
    })
}

#[derive(Serialize)]
struct LiveDecisionResponse {
    action: HanabiLiveActionCommand,
    #[serde(flatten)]
    details: Option<PlanningDetails>,
}

/// Diagnostic evidence emitted with `--include-planning-details`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PlanningDetails {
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

#[derive(Serialize)]
struct LiveSessionErrorResponse {
    error: String,
}
