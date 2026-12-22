//! Typed reports built from retained evidence, never a second inference run.
use std::fmt::Write as _;
use std::{collections::BTreeMap, process::Command, time::Instant};

use hanabi_core::{Action, PlayerView};
use hanabi_protocol::{HanabiLiveActionCommand, HanabiLiveReplay};
use hanabi_search::{
    CandidateComparison, CapturedEvidence, ClueExplanation, ClueMeaningRecord, CluePrincipleCheck,
    CluePrincipleChecks, ConventionAnalysis, ConventionRejectionReason, IdentitySet,
    PlannerActionEvaluation, PositionAnalysis, RejectedConventionAction, SecuredCardsRecord,
    analyze_position, capture_evidence,
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    AnalyzeArguments, CliError, action_label,
    json::{
        convention_inferences_json, exact_json, identity_json, planner_summary_json,
        position_value_json, projection_evidence_json, symbolic_line_json,
    },
    live_move, live_position,
    narrative::Table,
};

#[derive(Clone, Copy)]
pub(crate) enum OutputFormat {
    Text,
    Json,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    schema_version: u8,
    seed: Option<String>,
    completed_actions: u32,
    hanab_live_turn: u32,
    actor: usize,
    players: Vec<String>,
    replay_link: Option<String>,
    convention: String,
    objective: String,
    elapsed_seconds: f64,
    configuration: Value,
    engine: Value,
    board: Value,
    knowledge: Value,
    best_action: Value,
    best_label: String,
    fixture_action: Option<Value>,
    fixture_label: Option<String>,
    line_order: &'static str,
    uncertainty: &'static str,
    candidates: Vec<CandidateReport>,
    planning: Value,
    comparisons: Vec<ComparisonReport>,
    lines: Vec<LineReport>,
    projected_decisions: Vec<DecisionReport>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CandidateReport {
    selector: String,
    action: Value,
    label: String,
    status: &'static str,
    selected: bool,
    fixture_action: bool,
    requested: bool,
    interpretation: Option<String>,
    priority: Option<i32>,
    score_components: Option<BTreeMap<&'static str, i32>>,
    clue_score: Option<u16>,
    scheduling_adjustment: Option<i32>,
    rejection_reason: Option<String>,
    rejection_evidence: Value,
    semantic_evidence: Value,
    exact: Value,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ComparisonReport {
    left_label: String,
    right_label: String,
    preferred_label: String,
    reason: String,
    endpoint: String,
    in_cycle: bool,
    evidence: Value,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
#[expect(clippy::struct_excessive_bools)] // Independent reporting flags.
struct LineReport {
    label: String,
    action: Value,
    selected: bool,
    fixture_action: bool,
    forced_root: bool,
    projection_evaluated: bool,
    projection: Value,
    symbolic_line: Value,
    exact: Value,
    /// English rendering of the projection, with the secured cards behind
    /// each compared checkpoint.
    narrative: Vec<String>,
    #[serde(skip)]
    evaluation: PlannerActionEvaluation,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DecisionReport {
    id: usize,
    root: Option<Value>,
    root_label: Option<String>,
    turn: u32,
    actor: usize,
    board: Value,
    knowledge: Value,
    selected: Option<String>,
    forced: bool,
    candidates: Vec<CandidateReport>,
    comparisons: Vec<ComparisonReport>,
    alternatives: Vec<Value>,
    selection: &'static str,
}

const SELECTION: &str = "Endpoint evidence first; incomparable/equivalent endpoints use policy fallback. The planner resolves preference cycles with its evidence graph and stable fallback, not pairwise-win count.";
const UNCERTAINTY: &str = "Projected choices are not forced. Pending unknown discards are possible risks, not inevitable losses. Leaf-policy steps do not run another strategic search. Missing exact principal variations are not reconstructed.";

pub(crate) fn run(
    args: &AnalyzeArguments,
    replay: &HanabiLiveReplay,
    view: &PlayerView,
) -> Result<(), CliError> {
    let legal = view.legal_actions();
    let requested = args.candidates.iter().map(|requested| {
        legal.iter().copied().find(|action| selector(*action, &replay.players).eq_ignore_ascii_case(requested))
            .ok_or_else(|| CliError::Usage(format!("{requested:?} is not a legal candidate here; use e.g. purple:Donald, 3:Alice, play:17, discard:12")))
    }).collect::<Result<Vec<_>, _>>()?;
    let started = Instant::now();
    let (analysis, evidence) = capture_evidence(|| {
        analyze_position(
            view,
            args.planning.convention,
            args.planning.planner_config(),
        )
    });
    let analysis = analysis.map_err(CliError::AnalyzePosition)?;
    let report = report(
        args,
        replay,
        view,
        &analysis,
        &evidence,
        &requested,
        started.elapsed().as_secs_f64(),
    );
    match args.format {
        OutputFormat::Json => println!(
            "{}",
            serde_json::to_string_pretty(&report).expect("serializable report")
        ),
        OutputFormat::Text => print_text(&report),
    }
    Ok(())
}

fn wire(action: Action) -> Value {
    json!(HanabiLiveActionCommand::from_engine_action(0, action))
}

fn selector(action: Action, players: &[String]) -> String {
    match action {
        Action::Play(card) => format!("play:{}", card.index()),
        Action::Discard(card) => format!("discard:{}", card.index()),
        Action::Clue { target, clue } => format!("{clue}:{}", players[target.index()]),
    }
}

fn fixture_action(replay: &HanabiLiveReplay, view: &PlayerView) -> Option<Action> {
    let recorded = replay.actions.get(usize::try_from(view.turn).ok()?)?;
    view.legal_actions().into_iter().find(|action| {
        let command = HanabiLiveActionCommand::from_engine_action(0, *action);
        command.action_type == recorded.action_type
            && command.target == recorded.target
            && command.value.is_none_or(|value| value == recorded.value)
    })
}

fn identities(domain: IdentitySet) -> String {
    domain
        .iter()
        .map(hanabi_core::Card::short_label)
        .collect::<Vec<_>>()
        .join("/")
}

fn board(view: &PlayerView) -> Value {
    json!({"observer": view.observer.index(), "turn": live_position(view.turn), "clueTokens": view.clue_tokens,
        "strikes": view.strikes, "deckSize": view.deck_size, "finalTurnsRemaining": view.final_turns_remaining,
        "stacks": view.play_stacks.iter().map(Vec::len).collect::<Vec<_>>(),
        "discards": view.discard_pile.iter().map(|(id, card)| json!({"card":id.index(), "identity": identities(IdentitySet::singleton(*card))})).collect::<Vec<_>>(),
        "hands": view.hands.iter().enumerate().map(|(player, hand)| json!({"player":player,
            "cards":hand.iter().enumerate().map(|(index, card)| json!({"card":card.id.index(), "slot":hand.len()-index,
                "visibleIdentity": card.identity.map(|c| identities(IdentitySet::singleton(c))),
                "clueFacts": format!("{:?}", card.clues)})).collect::<Vec<_>>()})).collect::<Vec<_>>()})
}

fn knowledge(analysis: &ConventionAnalysis) -> Value {
    convention_inferences_json(&analysis.inferences)
}

fn exact(value: &PlannerActionEvaluation) -> Value {
    value.exact.map_or(Value::Null, |e| {
        json!({"worlds":e.worlds, "perfectRate":e.perfect_rate(),
        "expectedScore":e.expected_score(), "strikeoutRate":e.strikeout_rate()})
    })
}

fn candidates(
    view: &PlayerView,
    players: &[String],
    convention: &ConventionAnalysis,
    evaluations: &[PlannerActionEvaluation],
    selected: Option<Action>,
    fixture: Option<Action>,
    requested: &[Action],
) -> Vec<CandidateReport> {
    view.legal_actions()
        .into_iter()
        .map(|action| {
            let evaluated = evaluations.iter().find(|c| c.action == action);
            let admitted = convention.actions.iter().find(|c| c.action == action);
            let rejected = convention
                .rejected_actions
                .iter()
                .find(|c| c.action == action);
            let clue = convention
                .clue_explanations
                .iter()
                .find(|c| c.action == action);
            let status = if evaluated.is_some() {
                "evaluated"
            } else if rejected.is_some() {
                "rejected"
            } else if convention
                .forced_action
                .is_some_and(|forced| forced != action)
                && admitted.is_some()
            {
                "excludedByForcedAction"
            } else if admitted.is_some() {
                "admitted"
            } else {
                "notAdmitted"
            };
            CandidateReport {
                selector: selector(action, players),
                action: wire(action),
                label: action_label(view, players, action),
                status,
                selected: Some(action) == selected,
                fixture_action: Some(action) == fixture,
                requested: requested.contains(&action),
                interpretation: clue
                    .and_then(|c| c.kind)
                    .map(|kind| format!("{kind:?}"))
                    .or_else(|| admitted.map(|c| format!("{:?}", c.reason))),
                priority: evaluated
                    .map(|c| c.preference.within_category())
                    .or_else(|| admitted.map(|c| c.preference.within_category())),
                score_components: clue.map(|c| c.score_components.iter().copied().collect()),
                clue_score: clue.map(|c| c.score),
                scheduling_adjustment: clue
                    .zip(admitted)
                    .map(|(c, a)| a.preference.within_category() - i32::from(c.score)),
                rejection_reason: rejected.map(|r| format!("{:?}", r.reason)),
                rejection_evidence: rejected
                    .map_or(Value::Null, |rejection| rejection_evidence(view, rejection)),
                semantic_evidence: clue.map_or(Value::Null, semantic_evidence),
                exact: evaluated.map_or(Value::Null, exact),
            }
        })
        .collect()
}

fn principle_check_json(check: &CluePrincipleCheck) -> Value {
    json!({"principle": check.principle.as_str(), "verdict": format!("{:?}", check.verdict),
        "evidence": check.evidence, "exception": check.exception, "newCards": check.new_cards})
}

const fn rejection_explanation(reason: ConventionRejectionReason) -> &'static str {
    match reason {
        ConventionRejectionReason::MinimumClueValue => {
            "The resolved clue has zero minimum clue value and no demonstrated exception."
        }
        ConventionRejectionReason::BadTouch => "The clue failed the common Good Touch check.",
        ConventionRejectionReason::UnprovenResponse => {
            "The clue failed the common response safety check."
        }
        ConventionRejectionReason::NoNewInformation => {
            "No touched card gains a new positive clue fact."
        }
        ConventionRejectionReason::NoFocus => {
            "The convention focus rules did not select a focus among these touched cards."
        }
        ConventionRejectionReason::RepeatsKnownIdentity => {
            "The selected focus is already gotten and its exact identity is established."
        }
        ConventionRejectionReason::RedundantOutcome => {
            "The clue repeats an already-scheduled outcome or stomps an unresolved visible \
             connection."
        }
        ConventionRejectionReason::StallPrecedence => {
            "An admitted normal Play or Save Clue rules out the 5 Stall last-resort exception."
        }
        ConventionRejectionReason::UnsafeConnection => {
            "The proposed connection failed convention safety validation."
        }
        ConventionRejectionReason::NoConventionMeaning => {
            "No semantic generator admitted this clue; the engine did not retain a more \
             specific proof of exclusion."
        }
    }
}

/// Why a clue was rejected, with the cards it touches. Other actions carry no
/// rejection evidence.
fn rejection_evidence(view: &PlayerView, rejection: &RejectedConventionAction) -> Value {
    let Action::Clue { target, clue } = rejection.action else {
        return Value::Null;
    };
    let touched = view.hands[target.index()]
        .iter()
        .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
        .map(|card| {
            json!({"card": card.id.index(), "alreadyHasThisClue": card.clues.has_positive_clue(clue)})
        })
        .collect::<Vec<_>>();
    json!({
        "source": if rejection.validation.is_some() {
            "principle validation"
        } else {
            "post-admission exclusion classification"
        },
        "validation": rejection
            .validation
            .map(|checks| checks.iter().map(principle_check_json).collect::<Vec<_>>()),
        "touched": touched,
        "explanation": rejection_explanation(rejection.reason),
    })
}

/// The clue's recorded meaning: recognition, validation, the recipient's
/// reading, and any safety continuation.
fn semantic_evidence(clue: &ClueExplanation) -> Value {
    let interpretation = clue.interpretation.as_ref().map(|i| {
        json!({"focus": i.focus.index(), "focusWasChop": i.focus_was_chop,
            "kind": format!("{:?}", i.kind), "identities": identities(i.focus_identities),
            "playIdentities": identities(i.play_identities),
            "saveIdentities": identities(i.save_identities),
            "touched": i.touched.iter().map(|id| id.index()).collect::<Vec<_>>()})
    });
    let continuation = clue.safety_continuation.as_ref().map(|w| {
        json!({
            "firstTurn": live_position(w.first_turn),
            "actions": w.actions.iter().enumerate().map(|(i, s)| json!({
                "turn": live_position(w.first_turn) as usize + i, "actor": s.actor.index(),
                "action": HanabiLiveActionCommand::from_engine_action(0, s.action)})).collect::<Vec<_>>(),
            "collateral": w.collateral.iter().map(|c| c.index()).collect::<Vec<_>>(),
            "successor": w.successor.index(), "expected": identity_json(w.expected)
        })
    });
    json!({"recognition": clue.recognition.as_str(),
        "validation": clue
            .validation
            .iter()
            .flat_map(CluePrincipleChecks::iter)
            .map(principle_check_json)
            .collect::<Vec<_>>(),
        "recipientInterpretation": interpretation,
        "safetyContinuation": continuation,
        "connectionSteps": clue.connection_steps, "actionCoverage": clue.action_coverage,
        "documentation": clue.kind.and_then(hanabi_search::HGroupMoveKind::documentation_url),
        "note": "Recipient knowledge and connection promises are retained with projected \
                 decisions; unresolved meanings are not reconstructed."})
}

fn comparisons(
    view: &PlayerView,
    players: &[String],
    comparisons: &[CandidateComparison],
    evaluations: &[PlannerActionEvaluation],
) -> Vec<ComparisonReport> {
    comparisons.iter().map(|comparison| {
        let left = evaluations.iter().find(|c| c.action == comparison.left);
        let right = evaluations.iter().find(|c| c.action == comparison.right);
        let endpoint = |e: Option<&PlannerActionEvaluation>| e.map(|e| json!({"actions":e.symbolic_line.actions,
            "discards":e.symbolic_line.discards, "stop":format!("{:?}",e.symbolic_line.stop_reason),
            "value":e.symbolic_line.position_value.map(position_value_json)}));
        let shared = left.zip(right).and_then(|(a,b)| a.projection.checkpoints.iter().rev().find_map(|a| {
            b.projection.checkpoints.iter().find(|b| b.actions == a.actions).map(|b| json!({"actions":a.actions,
                "left":position_value_json(a.value), "right":position_value_json(b.value),
                "leftDiscards":a.discards, "rightDiscards":b.discards}))
        }));
        ComparisonReport { left_label:action_label(view,players,comparison.left), right_label:action_label(view,players,comparison.right),
            preferred_label:action_label(view,players,comparison.preferred), reason:format!("{:?}",comparison.reason),
            endpoint:format!("{:?}",comparison.endpoint), in_cycle:comparison.in_cycle,
            evidence:json!({"leftEndpoint":endpoint(left),"rightEndpoint":endpoint(right),"latestSharedCheckpoint":shared,
                "authority":format!("{:?}",comparison.authority), "actualBasis": comparison.basis.as_ref().map(|basis|json!({"stage":basis.stage.as_str(),"horizon":basis.horizon,
                    "clueCostBounds": basis.clue_cost_bounds,
                    "scheduledRefunds": basis.scheduled_refunds,
                    "coverageProbability": basis.coverage_probability.map(|(card, covered, total)| json!({"identity": format!("{card:?}"), "coveredWeight": covered, "totalWeight": total})),
                    "left":basis.left.iter().map(|c|position_value_json(c.value)).collect::<Vec<_>>(),
                    "right":basis.right.iter().map(|c|position_value_json(c.value)).collect::<Vec<_>>() })),
                "note":"Shared checkpoint is context, not necessarily the comparator's decisive checkpoint; reason identifies the rule actually used."}) }
    }).collect()
}

fn revision() -> Value {
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    };
    json!({"version":env!("CARGO_PKG_VERSION"), "sourceCheckoutRevision":git(&["rev-parse","HEAD"]),
        "buildRevision":env!("HANABI_BUILD_REVISION"),"buildDirty":env!("HANABI_BUILD_DIRTY"),
        "sourceCheckoutDirty":git(&["status","--porcelain"]).map(|s|!s.is_empty()),
        "revisionNote":"Checkout provenance at report time, not a claim that an older binary was built from it.",
        "rulesetRevision":hanabi_search::H_GROUP_RULESET_REVISION})
}

#[expect(clippy::too_many_lines)]
fn report(
    args: &AnalyzeArguments,
    replay: &HanabiLiveReplay,
    view: &PlayerView,
    analysis: &PositionAnalysis,
    evidence: &CapturedEvidence,
    requested: &[Action],
    elapsed: f64,
) -> Report {
    let result = &analysis.planner;
    let convention = &analysis.convention_analysis;
    let fixture = fixture_action(replay, view);
    let mut planning = planner_summary_json(0, result);
    let mut order = (0..result.root_actions.len()).collect::<Vec<_>>();
    order.sort_by_key(|index| {
        let c = &result.root_actions[*index];
        (
            std::cmp::Reverse(c.action == result.best_action),
            std::cmp::Reverse(
                result
                    .comparisons
                    .iter()
                    .filter(|p| p.preferred == c.action)
                    .count(),
            ),
            std::cmp::Reverse(c.preference.within_category()),
            *index,
        )
    });
    let mut shown = order.into_iter().take(args.lines).collect::<Vec<_>>();
    for (index, c) in result.root_actions.iter().enumerate() {
        if (Some(c.action) == fixture || requested.contains(&c.action)) && !shown.contains(&index) {
            shown.push(index);
        }
    }
    let root_comparisons = comparisons(
        view,
        &replay.players,
        &result.comparisons,
        &result.root_actions,
    );
    let lines = shown
        .iter()
        .map(|index| {
            let c = &result.root_actions[*index];
            let label = action_label(view, &replay.players, c.action);
            let mut horizons = result
                .comparisons
                .iter()
                .filter(|comparison| comparison.left == c.action || comparison.right == c.action)
                .filter_map(|comparison| comparison.basis.as_ref())
                .map(|basis| basis.horizon)
                .collect::<Vec<_>>();
            horizons.push(c.projection.steps.len());
            let narrative = if c.projection_evaluated {
                let mut text = Vec::new();
                projection_text(
                    &mut text,
                    &c.projection,
                    view,
                    &replay.players,
                    "  ",
                    Some(LineEvidence {
                        secured: &evidence.secured,
                        meanings: &evidence.clue_meanings,
                        horizons: &horizons,
                    }),
                );
                text
            } else {
                vec!["  Projection not evaluated; no complete forecast is available.".to_owned()]
            };
            LineReport {
                narrative,
                label,
                action: wire(c.action),
                selected: c.action == result.best_action,
                fixture_action: Some(c.action) == fixture,
                forced_root: convention.forced_action == Some(c.action),
                projection_evaluated: c.projection_evaluated,
                projection: projection_evidence_json(0, &c.projection),
                symbolic_line: symbolic_line_json(&c.symbolic_line),
                exact: c.exact.map_or(Value::Null, exact_json),
                evaluation: c.clone(),
            }
        })
        .collect();
    let projected_decisions = evidence
        .decisions
        .iter()
        .enumerate()
        .filter(|(_, d)| {
            d.root
                .is_some_and(|a| shown.iter().any(|i| result.root_actions[*i].action == a))
        })
        .map(|(id, d)| DecisionReport {
            id,
            root: d.root.map(wire),
            root_label: d.root.map(|a| action_label(view, &replay.players, a)),
            turn: live_position(d.view.turn),
            actor: d.view.observer.index(),
            board: board(&d.view),
            knowledge: knowledge(&d.convention),
            selected: d
                .selected
                .map(|a| action_label(&d.view, &replay.players, a)),
            forced: d.convention.forced_action == d.selected && d.selected.is_some(),
            candidates: candidates(
                &d.view,
                &replay.players,
                &d.convention,
                &d.candidates,
                d.selected,
                None,
                &[],
            ),
            comparisons: comparisons(&d.view, &replay.players, &d.comparisons, &d.candidates),
            alternatives: d.candidates.iter().map(|candidate|json!({"action":wire(candidate.action),
                "label":action_label(&d.view,&replay.players,candidate.action),"selected":Some(candidate.action)==d.selected,
                "projectionEvaluated":candidate.projection_evaluated,
                "projection":projection_evidence_json(0,&candidate.projection),
                "endpoint":candidate.symbolic_line.position_value.map(position_value_json),
                "stopReason":format!("{:?}",candidate.symbolic_line.stop_reason)})).collect(),
            selection: if d.comparisons.iter().any(|c| c.reason == hanabi_search::ComparisonReason::MajorityCoverage) {
                "Observer-weighted majority forecast overrides the conservative clue choice; card identities and loss evidence remain uncertain."
            } else { SELECTION },
        })
        .collect();
    planning["selection"] = json!(SELECTION);
    Report {
        schema_version: 2,
        seed: replay.seed.clone(),
        completed_actions: view.turn,
        hanab_live_turn: live_position(view.turn),
        actor: view.observer.index(),
        players: replay.players.clone(),
        replay_link: hanabi_protocol::replay_link(
            replay,
            usize::try_from(live_position(view.turn)).unwrap(),
        )
        .ok(),
        convention: args.planning.convention.to_string(),
        objective: args.planning.objective.to_string(),
        elapsed_seconds: elapsed,
        configuration: json!({"moveTimeMs": args.planning.move_time_ms,
            "exactWorldLimit": args.planning.exact_world_limit,
            "exactNodeLimit": args.planning.exact_node_limit}),
        engine: revision(),
        board: board(view),
        knowledge: knowledge(convention),
        best_action: wire(result.best_action),
        best_label: action_label(view, &replay.players, result.best_action),
        fixture_action: fixture.map(wire),
        fixture_label: fixture.map(|a| action_label(view, &replay.players, a)),
        line_order: "selected first, then pairwise wins, then priority; not a strict ranking; fixture and requested candidates appended",
        uncertainty: UNCERTAINTY,
        candidates: candidates(
            view,
            &replay.players,
            convention,
            &result.root_actions,
            Some(result.best_action),
            fixture,
            requested,
        ),
        comparisons: root_comparisons,
        planning,
        lines,
        projected_decisions,
    }
}

fn print_candidate(c: &CandidateReport) {
    println!(
        "{}{} | {} | {} | priority {} | {}",
        if c.selected { "* " } else { "  " },
        c.selector,
        c.status,
        c.interpretation.as_deref().unwrap_or("—"),
        c.priority.map_or_else(|| "—".to_owned(), |n| n.to_string()),
        c.rejection_reason.as_deref().unwrap_or("")
    );
    if let Some(terms) = &c.score_components {
        println!(
            "    {} ; scheduling adjustment {}",
            terms
                .iter()
                .filter(|(_, v)| **v != 0)
                .map(|(k, v)| format!("{k}={v:+}"))
                .collect::<Vec<_>>()
                .join(", "),
            c.scheduling_adjustment.unwrap_or(0)
        );
    }
    if !c.semantic_evidence.is_null() {
        println!("    Meaning evidence: {}", c.semantic_evidence);
    }
    if !c.rejection_evidence.is_null() {
        println!(
            "    {} Touched: {}",
            c.rejection_evidence["explanation"].as_str().unwrap_or(""),
            c.rejection_evidence["touched"]
        );
    }
    if !c.exact.is_null() {
        println!("    Exact outcome: {}", c.exact);
    }
}

fn print_comparison(c: &ComparisonReport) {
    println!(
        "{} vs {} => {}: {}; endpoint {}; cycle={}",
        c.left_label, c.right_label, c.preferred_label, c.reason, c.endpoint, c.in_cycle
    );
    let basis = &c.evidence["actualBasis"];
    if !basis.is_null() {
        println!(
            "    Actual comparison: {} after {} actions",
            basis["stage"], basis["horizon"]
        );
        if let Some(chance) = basis.get("coverageProbability").filter(|p| !p.is_null()) {
            println!(
                "    Conditional coverage of {}: {} / {} physical assignment weight (strictly above 50%); not a known identity.",
                chance["identity"], chance["coveredWeight"], chance["totalWeight"]
            );
        }
        for left in basis["left"].as_array().unwrap() {
            for right in basis["right"].as_array().unwrap() {
                let changes = left
                    .as_object()
                    .unwrap()
                    .iter()
                    .filter(|(key, value)| **value != right[*key])
                    .map(|(key, value)| format!("{key}: {value} vs {}", right[key]))
                    .collect::<Vec<_>>();
                println!(
                    "    Compared values: {}",
                    if changes.is_empty() {
                        "equal".to_owned()
                    } else {
                        changes.join("; ")
                    }
                );
            }
        }
    }
    for (name, value) in [
        ("left", &c.evidence["leftEndpoint"]),
        ("right", &c.evidence["rightEndpoint"]),
    ] {
        println!(
            "    {name}: after {} actions, score {}, tokens {}, discards {}; stop {}",
            value["actions"],
            value["value"]["score"],
            value["value"]["clues"],
            value["discards"],
            value["stop"]
        );
    }
    if let Some(actions) = c.evidence["latestSharedCheckpoint"]["actions"].as_u64() {
        println!(
            "    Shared checkpoint available after {actions} actions (context, not necessarily decisive)."
        );
    }
}

fn print_text(report: &Report) {
    println!(
        "Hanab Live turn {} (after {} completed actions); actor {}",
        report.hanab_live_turn, report.completed_actions, report.players[report.actor]
    );
    println!(
        "{}\nBest: {}\nFixture: {}",
        report
            .replay_link
            .as_deref()
            .unwrap_or("Replay link unavailable"),
        report.best_label,
        report.fixture_label.as_deref().unwrap_or("none")
    );
    println!(
        "Framework: {}; objective: {}; phase: {}; exact status: {}; {:.3}s",
        report.convention,
        report.objective,
        report.planning["phase"],
        report.planning["exactStatus"],
        report.elapsed_seconds
    );
    if report.planning["budgetExhausted"] == true {
        println!("Move time budget exhausted: best-so-far move; optimality not established.");
    }
    print_board(&report.board, &report.players);
    println!("Observer knowledge is included in the JSON report; unknown cards remain unknown.");
    println!("\nCandidate actions (scores are not the final comparison):");
    for c in &report.candidates {
        print_candidate(c);
    }
    println!("\nRecorded pairwise decisions:\n{SELECTION}");
    for c in &report.comparisons {
        print_comparison(c);
    }
    println!(
        "\nLine order: {}\n{}",
        report.line_order, report.uncertainty
    );
    for line in &report.lines {
        println!(
            "\n{} (selected={}, fixture={}, forced root={})",
            line.label, line.selected, line.fixture_action, line.forced_root
        );
        if !line.exact.is_null() {
            println!("Exact outcome: {}", line.exact);
        }
        for text in &line.narrative {
            println!("{text}");
        }
        if let Some(value) = line.evaluation.symbolic_line.position_value {
            println!(
                "  Endpoint: score {}, tokens {}, committed plays {}, identified future cards {}, secured future plays {}, Save pressure {}",
                value.score,
                value.clues,
                value.committed_future_plays,
                value.identified_future_plays,
                value.secured_future_plays,
                value.save_pressure
            );
        }
        for d in report
            .projected_decisions
            .iter()
            .filter(|d| d.root.as_ref() == Some(&line.action))
        {
            println!(
                "  Decision #{}: at #{}, {} chose {} (forced={})",
                d.id,
                d.turn,
                report.players[d.actor],
                d.selected.as_deref().unwrap_or("none"),
                d.forced
            );
            for c in d
                .candidates
                .iter()
                .filter(|c| matches!(c.status, "admitted" | "evaluated"))
            {
                println!(
                    "    {} | {} | priority {}{}",
                    c.selector,
                    c.interpretation.as_deref().unwrap_or("—"),
                    c.priority.unwrap_or(0),
                    if c.selected { " [selected]" } else { "" }
                );
            }
            for c in d
                .comparisons
                .iter()
                .filter(|c| Some(&c.preferred_label) == d.selected.as_ref())
            {
                print_comparison(c);
            }
        }
    }
}

fn print_board(board: &Value, players: &[String]) {
    println!(
        "Tokens {}; strikes {}; deck {}; stacks [r,y,g,b,p] {}",
        board["clueTokens"], board["strikes"], board["deckSize"], board["stacks"]
    );
    for (player, hand) in board["hands"].as_array().unwrap().iter().enumerate() {
        let cards = hand["cards"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .map(|c| {
                format!(
                    "slot {} #{} {}",
                    c["slot"],
                    c["card"],
                    c["visibleIdentity"].as_str().unwrap_or("?")
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        println!("  {}: {cards}", players[player]);
    }
}

/// "After N actions, K secured identities: …", for one checkpoint.
fn secured_line(
    table: &Table,
    record: &SecuredCardsRecord,
    actions: usize,
    players: &[String],
) -> String {
    let mut seen = IdentitySet::default();
    for card in &record.cards {
        seen = seen.union(IdentitySet::singleton(card.identity));
    }
    format!(
        "After {actions} actions, {} secured identities: {}",
        seen.len(),
        table.secured(&record.cards, players).join("; ")
    )
}

/// Captured evidence keyed by a root line's actions.
#[derive(Clone, Copy)]
struct LineEvidence<'a> {
    secured: &'a [SecuredCardsRecord],
    meanings: &'a [ClueMeaningRecord],
    /// Action counts after which to list the secured cards.
    horizons: &'a [usize],
}

/// The player whose next clue the forecast could not apply, because a principle
/// check on it is still conditional. The clue itself is not named: it is chosen
/// without cards the forecaster cannot see, so the real player may not give it.
fn pending_conditional_clue_actor(
    projection: &hanabi_search::ProjectionEvidence,
    players: &[String],
) -> Option<String> {
    let after = projection.steps.last().map_or(0, |step| step.turn);
    projection.dependencies.iter().rev().find_map(|dependency| {
        let requirement = &dependency.requirement;
        let hanabi_core::Action::Clue { .. } = requirement.action else {
            return None;
        };
        (requirement.evidence_turn > after
            && matches!(
                dependency.status,
                hanabi_search::DependencyStatus::Conditional { .. }
            )
            && matches!(
                requirement.kind,
                hanabi_search::ProjectionRequirementKind::ClueAdmission { .. }
            ))
        .then(|| players[requirement.actor.index()].clone())
    })
}

/// The end of a forecast as a sentence to paste, then the raw frontier for
/// diagnosis.
fn stop_text(
    out: &mut Vec<String>,
    projection: &hanabi_search::ProjectionEvidence,
    view: &PlayerView,
    table: &Table,
    players: &[String],
    indent: &str,
) {
    let score = view.play_stacks.iter().map(Vec::len).sum::<usize>()
        + projection
            .steps
            .iter()
            .map(|step| usize::from(step.consequences.score_gain))
            .sum::<usize>();
    let before = projection
        .steps
        .last()
        .map_or_default(|step| format!(" before #{}", live_move(step.turn + 1)));
    let mut stop = format!(
        "{indent}The forecast stops{before}, at score {score} with {} clue tokens.",
        projection.resources.tokens
    );
    if let Some((pending, discard)) = projection.unresolved_discard.and_then(|pending| {
        table
            .pending_discard(pending.card, players)
            .map(|discard| (pending, discard))
    }) {
        let _ = write!(
            stop,
            " The next move would be {discard}{}; it is not necessarily forced.",
            if pending.bottom_deck_risk {
                ", a possible bottom-deck risk"
            } else {
                ""
            }
        );
    } else if let Some(actor) = pending_conditional_clue_actor(projection, players) {
        let _ = write!(
            stop,
            " {actor}'s next move cannot be forecast: it depends on a card this forecast does \
             not know."
        );
    } else if projection.frontier == hanabi_search::PlanFrontier::IdentityBranch
        && !projection.discard_branches.is_empty()
    {
        stop.push_str(" The line then branches on the card that discard reveals.");
    } else if projection.frontier == hanabi_search::PlanFrontier::Limit {
        stop.push_str(" It reached the projection depth limit.");
    }
    out.push(stop);
    out.push(format!(
        "{indent}  (frontier: {:?}; pending discard: {:?})",
        projection.frontier, projection.unresolved_discard
    ));
}

fn projection_text(
    out: &mut Vec<String>,
    projection: &hanabi_search::ProjectionEvidence,
    view: &PlayerView,
    players: &[String],
    indent: &str,
    evidence: Option<LineEvidence<'_>>,
) {
    let mut table = Table::new(view);
    let mut taken = Vec::new();
    for (index, step) in projection.steps.iter().enumerate() {
        taken.push((step.projected.actor, step.projected.action));
        let meaning = evidence.and_then(|evidence| {
            evidence
                .meanings
                .iter()
                .find(|record| record.source_turn == view.turn && record.actions == taken)
        });
        out.push(format!("{indent}{}", table.step(step, players, meaning)));
        let Some(LineEvidence {
            secured: records,
            horizons,
            ..
        }) = evidence
        else {
            continue;
        };
        if !horizons.contains(&(index + 1)) {
            continue;
        }
        if let Some(record) = records
            .iter()
            .find(|record| record.source_turn == view.turn && record.actions == taken)
        {
            out.push(format!(
                "{indent}  {}",
                secured_line(&table, record, index + 1, players)
            ));
        }
    }
    stop_text(out, projection, view, &table, players, indent);
    for branch in &projection.clue_branches {
        out.push(format!(
            "{indent}If the clue at #{} touches {:?}:",
            live_move(branch.turn),
            branch.touched
        ));
        projection_text(
            out,
            &branch.continuation,
            view,
            players,
            &format!("{indent}  "),
            None,
        );
    }
    for branch in &projection.discard_branches {
        out.push(format!(
            "{indent}If the discard at #{} reveals {}:",
            live_move(branch.turn),
            branch.identity
        ));
        projection_text(
            out,
            &branch.continuation,
            view,
            players,
            &format!("{indent}  "),
            None,
        );
    }
    for branch in &projection.private_branches {
        out.push(format!(
            "{indent}If {} privately holds {:?} at #{}:",
            players[branch.actor.index()],
            branch.assignments,
            live_move(branch.turn)
        ));
        projection_text(
            out,
            &branch.continuation,
            view,
            players,
            &format!("{indent}  "),
            None,
        );
    }
    if !projection.assumptions.is_empty() {
        out.push(format!("{indent}Assumptions: {:?}", projection.assumptions));
    }
    if !projection.alternatives.is_empty() {
        out.push(format!(
            "{indent}Alternatives: {:?}",
            projection.alternatives
        ));
    }
    if !projection.dependencies.is_empty() {
        out.push(format!(
            "{indent}Dependencies: {:?}",
            projection.dependencies
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hanabi_core::{CardId, PlayerId};
    use hanabi_search::{
        ActionPreference, ComparisonReason, EndpointComparison, ExactActionValue,
        ProjectionEvidence, SymbolicLineOutcome,
    };

    fn preference() -> ActionPreference {
        let replay = HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(0).unwrap();
        let view = state.view_for(PlayerId::new(0)).unwrap();
        let deductions = hanabi_search::LogicalDeductions::new(view).unwrap();
        hanabi_search::SupportedConvention::None
            .analyze(&deductions)
            .actions[0]
            .preference
    }

    fn evaluation(action: Action) -> PlannerActionEvaluation {
        PlannerActionEvaluation {
            action,
            preference: preference(),
            certainly_playable: false,
            certainly_useless: false,
            draws_card: false,
            newly_touched: 0,
            immediately_playable_touched: 0,
            critical_touched: 0,
            oldest_card_touched: false,
            symbolic_line: SymbolicLineOutcome::default(),
            projection: ProjectionEvidence::default(),
            projection_evaluated: false,
            exact: None,
            outranks_same_move: Vec::new(),
            chop_moves_bottom_deck_risk: false,
        }
    }

    #[test]
    fn every_move_kind_but_retraction_links_its_documentation() {
        use hanabi_search::HGroupMoveKind;
        for kind in HGroupMoveKind::ALL {
            let url = kind.documentation_url();
            if kind == HGroupMoveKind::Retraction {
                assert_eq!(url, None);
            } else {
                assert!(
                    url.is_some_and(|url| url.starts_with("https://hanabi.github.io/")),
                    "{kind:?} has no documentation link"
                );
            }
        }
        // The removed source-text parser read only the line above each
        // variant and missed these multi-line doc comments.
        assert_eq!(
            HGroupMoveKind::UnrevealedBluff.documentation_url(),
            Some("https://hanabi.github.io/level-11/#lie-principle")
        );
        assert_eq!(
            HGroupMoveKind::PermissionToDiscard.documentation_url(),
            Some("https://hanabi.github.io/level-9/#permission-to-discard-ptd")
        );
    }

    #[test]
    fn exact_outcomes_are_separate_from_symbolic_evidence() {
        let mut candidate = evaluation(Action::Play(CardId::new(0)));
        candidate.exact = Some(ExactActionValue {
            worlds: 4,
            perfect_worlds: 3,
            score_sum: 99,
            strikeout_worlds: 0,
            score_ceiling_sum: 100,
        });
        let value = exact(&candidate);
        assert_eq!(value["perfectRate"], 0.75);
        assert_eq!(value["expectedScore"], 24.75);
        assert_eq!(candidate.projection.steps, []);
    }

    #[test]
    fn reports_preserve_cycles_branches_and_forced_exclusions() {
        // Serialization invariants, not invented convention expectations.
        let replay = HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(0).unwrap();
        let view = state.view_for(PlayerId::new(0)).unwrap();
        let actions = view.legal_actions();
        let analysis = ConventionAnalysis {
            forced_action: Some(actions[0]),
            actions: actions
                .iter()
                .take(2)
                .map(|action| hanabi_search::ConventionAction {
                    action: *action,
                    preference: preference(),
                    reason: hanabi_search::ConventionActionReason::ConventionFree,
                })
                .collect(),
            ..ConventionAnalysis::default()
        };
        let mut a = evaluation(actions[0]);
        a.projection
            .clue_branches
            .push(hanabi_search::ClueTouchBranch {
                turn: 1,
                touched: vec![CardId::new(4)],
                outcome: SymbolicLineOutcome::default(),
                continuation: ProjectionEvidence::default(),
            });
        a.projection
            .private_branches
            .push(hanabi_search::PrivateHandBranch {
                turn: 2,
                actor: PlayerId::new(2),
                assignments: vec![(
                    CardId::new(5),
                    hanabi_core::Card::new(hanabi_core::Suit::Red, hanabi_core::Rank::Three),
                )],
                continuation: ProjectionEvidence::default(),
            });
        let b = evaluation(actions[1]);
        let rows = candidates(
            &view,
            &replay.players,
            &analysis,
            &[a.clone()],
            Some(actions[0]),
            None,
            &[],
        );
        assert_eq!(
            rows.iter()
                .find(|c| c.action == wire(actions[1]))
                .unwrap()
                .status,
            "excludedByForcedAction"
        );
        let comparison = CandidateComparison {
            authority: hanabi_search::ComparisonAuthority::Forecast,
            left: a.action,
            right: b.action,
            preferred: a.action,
            endpoint: EndpointComparison::Incomparable,
            reason: ComparisonReason::StableOrder,
            in_cycle: true,
            basis: None,
        };
        let rows = comparisons(&view, &replay.players, &[comparison], &[a.clone(), b]);
        assert!(rows[0].in_cycle);
        let evidence = projection_evidence_json(0, &a.projection);
        assert_eq!(evidence["clueBranches"][0]["turn"], 2);
        assert_eq!(evidence["clueBranches"][0]["touched"][0], 4);
        assert_eq!(evidence["privateBranches"][0]["turn"], 3);
        assert_eq!(evidence["privateBranches"][0]["actor"], 2);
        assert_eq!(evidence["privateBranches"][0]["assignments"][0]["card"], 5);
        assert_eq!(
            evidence["privateBranches"][0]["assignments"][0]["identity"]["rank"],
            3
        );
        assert_eq!(evidence["steps"], serde_json::json!([]));
    }

    #[test]
    fn a_stop_names_the_player_whose_clue_is_still_conditional() {
        use hanabi_core::{Action, Clue, Suit};
        use hanabi_search::{
            CluePrinciple, CluePrincipleCheck, DependencyAssessment, DependencyStatus,
            PrincipleVerdict, ProjectionRequirement, ProjectionRequirementKind,
        };
        let players = ["Alice", "Bob", "Cathy", "Donald"].map(String::from);
        let check = CluePrincipleCheck {
            principle: CluePrinciple::ResponseSafety,
            verdict: PrincipleVerdict::Unresolved,
            evidence: "",
            exception: None,
            new_cards: 0,
        };
        let dependency = |status| DependencyAssessment {
            requirement: ProjectionRequirement {
                actor: PlayerId::new(0),
                action: Action::Clue {
                    target: PlayerId::new(3),
                    clue: Clue::Suit(Suit::Yellow),
                },
                evidence_turn: 25,
                kind: ProjectionRequirementKind::ClueAdmission {
                    checks: hanabi_search::CluePrincipleChecks {
                        minimum_clue_value: check,
                        good_touch: check,
                        response_safety: check,
                    },
                },
            },
            status,
        };
        let conditional = ProjectionEvidence {
            dependencies: vec![dependency(DependencyStatus::Conditional { witness: None })],
            ..ProjectionEvidence::default()
        };
        assert_eq!(
            pending_conditional_clue_actor(&conditional, &players).as_deref(),
            Some("Alice")
        );
        // A supported clue was applied; it is not why the forecast stopped.
        let supported = ProjectionEvidence {
            dependencies: vec![dependency(DependencyStatus::Supported)],
            ..ProjectionEvidence::default()
        };
        assert_eq!(pending_conditional_clue_actor(&supported, &players), None);
    }
}
