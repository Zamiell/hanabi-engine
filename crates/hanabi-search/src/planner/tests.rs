use super::compare::{
    compare_endpoint_evidence, compare_endpoints_with_basis, compare_exposed_bottom_deck_chops,
    compare_priority_refund_timing, compare_save_pressure, compare_symbolic_candidates_with,
    compare_teammate_handoff, handoff_loses_committed_progress, has_productive_teammate_handoff,
    perfect_finish_actions, symbolic_fallback_comparison,
};
use super::exact::{ConventionAnalysisCache, exact_value_upper_bound};
use super::risk::{compare_bottom_deck_risks, compare_save_histories};
use super::*;
use crate::{ProjectionEvidence, SupportedConvention};
use core::cmp::Ordering;
use hanabi_core::PlayerView;
use hanabi_core::{PlayerId, Rank, Suit, standard_deck};

fn plan_move_with_control(
    information_set: &InformationSet,
    convention: SupportedConvention,
    analysis: &ConventionAnalysis,
    config: PlannerConfig,
    control: &crate::AnalysisControl,
) -> Result<PlannerResult, PlannerError> {
    let _budget = crate::budget::Scope::enter(config.move_time_limit, control);
    let _memo = crate::h_group::begin_analysis_replay_memo();
    plan_move_in_scope(information_set, convention, analysis, config, control)
}

fn plan_move_with_analysis(
    information_set: &InformationSet,
    convention: SupportedConvention,
    analysis: &ConventionAnalysis,
    config: PlannerConfig,
) -> Result<PlannerResult, PlannerError> {
    plan_move_with_control(
        information_set,
        convention,
        analysis,
        config,
        &crate::AnalysisControl::default(),
    )
}

/// Compares candidates by their forecasts alone, without an observer's
/// coverage or discard-assignment evidence.
fn compare_symbolic_candidates(
    evaluations: &[PlannerActionEvaluation],
    preferred: Option<Action>,
) -> (Option<usize>, Vec<CandidateComparison>) {
    compare_symbolic_candidates_with(evaluations, preferred, |_, _, endpoint, _| endpoint)
}

fn best_symbolic_index(
    evaluations: &[PlannerActionEvaluation],
    preferred: Option<Action>,
) -> Option<usize> {
    compare_symbolic_candidates(evaluations, preferred).0
}

fn compare_endpoints(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
) -> EndpointComparison {
    compare_endpoints_with_basis(left, right).0
}

/// The values at the 7-action checkpoint of the p4v0s1 #24 Chop Move
/// Ignition branch. The 5 line is a point ahead with a token for its
/// pending yellow 5 Save; the red line owes a clue with no token. The
/// other line's shortfall must not block the comparison.

#[test]
fn a_funded_line_preserves_progress_over_an_unfunded_one() {
    let red = ProjectedPositionValue {
        score: 13,
        clues: 0,
        clue_demand: 1,
        committed_future_plays: 4,
        secured_future_plays: 8,
        protected_bottom_deck_risks: 9,
        ..ProjectedPositionValue::default()
    };
    let five = ProjectedPositionValue {
        score: 14,
        clues: 1,
        clue_demand: 1,
        exposed_critical_chops: 1,
        committed_future_plays: 4,
        secured_future_plays: 7,
        protected_bottom_deck_risks: 9,
        ..ProjectedPositionValue::default()
    };
    assert!(five.preserves_funded_progress(red));
    assert!(five.productive_preference(red));
    // Negative control: the preferred line must fund its own pending
    // clues.
    let unfunded_five = ProjectedPositionValue { clues: 0, ..five };
    assert!(!unfunded_five.preserves_funded_progress(red));
    assert!(!red.preserves_funded_progress(five));
}

/// p4v0s9 #20 at the shared horizon of nine actions: the blue 2 line has
/// already given Cathy's blue 5 Save; the fixture's yellow line gives it
/// one action later with five clue tokens in hand. A funded pending
/// Save is not a card the other line developed.
#[test]
fn a_funded_pending_save_is_not_missing_development() {
    let play = ProjectedPositionValue {
        score: 13,
        clues: 1,
        secured_future_plays: 3,
        ..ProjectedPositionValue::default()
    };
    let clue = ProjectedPositionValue {
        score: 13,
        clues: 5,
        clue_demand: 1,
        exposed_critical_chops: 1,
        secured_future_plays: 2,
        ..ProjectedPositionValue::default()
    };
    assert!(!play.developed_points_preference(clue));
    // Negative control: with no pending Save to account for it, the
    // extra secured card is real development.
    let no_pending = ProjectedPositionValue {
        clue_demand: 0,
        exposed_critical_chops: 0,
        ..clue
    };
    assert!(play.developed_points_preference(no_pending));
}

#[test]
fn reviewed_secured_finish_prefers_fill_in_burn() {
    // User-reviewed p4v0s415 T44: Donald fills in Bob's g5 while
    // Alice's p5 and Bob's g5 finish; a discard gains no useful resource.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(43).unwrap();
    let analysis = crate::analyze_position(
        &state.view_for(state.current_player()).unwrap(),
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig {
            objective: PlanningObjective::PerfectScore,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    let fill = Action::Clue {
        target: hanabi_core::PlayerId::new(1),
        clue: Clue::Rank(Rank::Five),
    };
    let repeat = Action::Clue {
        target: hanabi_core::PlayerId::new(1),
        clue: Clue::Suit(hanabi_core::Suit::Green),
    };
    let candidate = |action| {
        analysis
            .planner
            .root_actions
            .iter()
            .find(|candidate| candidate.action == action)
            .unwrap()
    };
    assert_eq!(analysis.planner.best_action, fill);
    for action in [fill, repeat] {
        let line = candidate(action);
        assert!(has_unconditional_perfect_finish(line));
        assert_eq!(
            compare_endpoints(candidate(fill), line),
            EndpointComparison::Equivalent
        );
    }
    let discard = candidate(Action::Discard(hanabi_core::CardId::new(26)));
    assert_eq!(discard.projection.discard_branches.len(), 8);
    for branch in &discard.projection.discard_branches {
        assert_eq!(branch.continuation.frontier, crate::PlanFrontier::Terminal);
        assert_eq!(
            branch.continuation.checkpoints.last().unwrap().value.score,
            25
        );
        assert_eq!(branch.continuation.maximum_strikes(), 0);
    }
    // Even when endpoints are treated equally, the funded Burn has the
    // terminal-plan preference; surplus discard tokens are unnecessary.
    assert_eq!(
        symbolic_fallback_comparison(candidate(fill), discard, None).0,
        Ordering::Greater
    );
    let line = candidate(fill);
    assert_eq!(line.projection.steps.len(), 3);
    assert_eq!(
        line.projection.steps[1].projected.action,
        Action::Play(hanabi_core::CardId::new(24))
    );
    assert_eq!(
        line.projection.steps[2].projected.action,
        Action::Play(hanabi_core::CardId::new(44))
    );
}

#[test]
fn reviewed_equivalent_winning_play_clues_prefer_color() {
    // p4v0s415 T43: either clue obtains Bob's g5; with Alice's p5
    // already accounted for, negative information has no remaining value.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(42).unwrap();
    let analysis = crate::analyze_position(
        &state.view_for(state.current_player()).unwrap(),
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig {
            objective: PlanningObjective::PerfectScore,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    let clue = |clue| Action::Clue {
        target: hanabi_core::PlayerId::new(1),
        clue,
    };
    let green = clue(Clue::Suit(hanabi_core::Suit::Green));
    let five = clue(Clue::Rank(Rank::Five));
    let candidate = |action| {
        analysis
            .planner
            .root_actions
            .iter()
            .find(|c| c.action == action)
            .unwrap()
    };
    let (a, b) = (candidate(green), candidate(five));
    for line in [a, b] {
        assert!(has_unconditional_perfect_finish(line));
        let actions: Vec<_> = line
            .projection
            .steps
            .iter()
            .map(|step| (step.projected.actor.index(), step.projected.action))
            .collect();
        assert_eq!(
            actions,
            vec![
                (2, line.action),
                (
                    3,
                    if line.action == green {
                        five
                    } else {
                        Action::Clue {
                            target: hanabi_core::PlayerId::new(0),
                            clue: Clue::Suit(hanabi_core::Suit::Purple),
                        }
                    }
                ),
                (0, Action::Play(hanabi_core::CardId::new(24))),
                (1, Action::Play(hanabi_core::CardId::new(44))),
            ]
        );
    }
    assert_eq!(compare_endpoints(a, b), EndpointComparison::Equivalent);
    assert_eq!(analysis.planner.best_action, green);
    let mut unfinished = b.clone();
    unfinished.projection.frontier = crate::PlanFrontier::Limit;
    assert!(!has_unconditional_perfect_finish(&unfinished));
    assert_eq!(
        compare_endpoints(a, &unfinished),
        EndpointComparison::PreferLeft(ComparisonReason::PerfectFinish)
    );
}

#[test]
fn reviewed_same_priority_play_prefers_scheduled_five_refund() {
    // User-reviewed p4v0s415 T37: both plays lead into teammates.
    // y4 obtains y5 before Alice returns; p3 does not obtain p5 because
    // Alice must first play y4 on her following turn.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(36).unwrap();
    let (analysis, _) = crate::diagnostics::capture_decisions(|| {
        crate::analyze_position(
            &state.view_for(state.current_player()).unwrap(),
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap()
    });
    let yellow = Action::Play(hanabi_core::CardId::new(31));
    let purple = Action::Play(hanabi_core::CardId::new(33));
    let candidate = |action| {
        analysis
            .planner
            .root_actions
            .iter()
            .find(|c| c.action == action)
            .unwrap()
    };
    let (a, b) = (candidate(yellow), candidate(purple));
    assert_eq!(analysis.planner.best_action, yellow);
    assert!(a.preference.teammate_play_priority() && b.preference.teammate_play_priority());
    assert_eq!(
        a.projection.steps[2].projected.action,
        Action::Play(hanabi_core::CardId::new(10))
    );
    assert_eq!(b.projection.steps[4].projected.action, yellow);
    let (comparison, _) = crate::diagnostics::capture_decisions(|| {
        let mut basis = None;
        let result = compare_endpoint_evidence(a, b, &mut basis);
        (result, basis.unwrap())
    });
    assert_eq!(
        comparison.0,
        EndpointComparison::PreferLeft(ComparisonReason::PriorityRefundTiming)
    );
    assert_eq!(comparison.1.horizon, 4);
    assert_eq!(comparison.1.scheduled_refunds, Some((1, 0)));
    // Earlier observers stop before Donald's unresolved discard. The
    // already-executed y5 refund remains valid at the shared prefix.
    let (mut short_a, mut short_b) = (a.clone(), b.clone());
    for short in [&mut short_a, &mut short_b] {
        short.projection.steps.truncate(3);
        short.projection.checkpoints.truncate(3);
        short.symbolic_line.first_rotation = None;
    }
    assert_eq!(
        compare_priority_refund_timing(&short_a, &short_b, &mut None),
        Some(EndpointComparison::PreferLeft(
            ComparisonReason::PriorityRefundTiming
        ))
    );
    for control in 0..4 {
        let mut altered = a.clone();
        match control {
            0 => {
                altered.preference = altered.preference.with_teammate_play_priority(false);
            }
            1 => altered.projection.steps[2].consequences.clues_gained = 0,
            2 => {
                altered.projection.checkpoints[0]
                    .value
                    .exposed_critical_chops = 1;
            }
            _ => {
                altered.projection.checkpoints[3]
                    .value
                    .committed_future_plays -= 1;
            }
        }
        assert_eq!(
            compare_priority_refund_timing(&altered, b, &mut None),
            None,
            "control {control}"
        );
    }
}

#[test]
fn reviewed_duplicate_touch_wins_with_recorded_safe_continuation() {
    // User-reviewed p4v0s415 T32: obtain p3 elsewhere before Bob's
    // indistinguishable collateral plays; normal order consumes real p4.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(31).unwrap();
    let (analysis, _) = crate::diagnostics::capture_decisions(|| {
        crate::analyze_position(
            &state.view_for(state.current_player()).unwrap(),
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap()
    });
    let purple = Action::Clue {
        target: hanabi_core::PlayerId::new(1),
        clue: Clue::Suit(hanabi_core::Suit::Purple),
    };
    assert_eq!(analysis.planner.best_action, purple);
    let witness = analysis
        .convention_analysis
        .clue_explanations
        .iter()
        .find(|explanation| explanation.action == purple)
        .unwrap()
        .safety_continuation
        .as_ref()
        .expect("retain the actual admission proof for explanations");
    assert_eq!(witness.actions.len(), 4);
    assert_eq!(witness.successor, hanabi_core::CardId::new(34));
    assert_eq!(
        witness.actions.last().unwrap().action,
        Action::Clue {
            target: hanabi_core::PlayerId::new(0),
            clue: Clue::Suit(hanabi_core::Suit::Purple),
        }
    );
}

#[test]
fn reviewed_delayed_five_play_prefers_useful_purple_clarification() {
    // User-reviewed p4v0s415 T28: b5 can wait for g4; 5s also identifies p5.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(27).unwrap();
    let analysis = crate::analyze_position(
        &state.view_for(state.current_player()).unwrap(),
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig {
            objective: PlanningObjective::PerfectScore,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    let five = Action::Clue {
        target: hanabi_core::PlayerId::new(0),
        clue: Clue::Rank(Rank::Five),
    };
    let blue = Action::Clue {
        target: hanabi_core::PlayerId::new(0),
        clue: Clue::Suit(hanabi_core::Suit::Blue),
    };
    let endpoint = |action| {
        analysis
            .planner
            .root_actions
            .iter()
            .find(|c| c.action == action)
            .unwrap()
            .projection
            .checkpoints_at(4)[0]
            .value
    };
    let a = endpoint(five);
    let b = endpoint(blue);
    assert_eq!(a.save_pressure, 0);
    assert_eq!(a.score, b.score);
    assert_eq!(a.committed_future_plays, b.committed_future_plays);
    assert!(a.identified_future_plays > b.identified_future_plays);
    assert!(a.productive_preference(b), "{a:?} vs {b:?}");
    assert!(
        !ProjectedPositionValue {
            identified_future_plays: b.identified_future_plays,
            ..a
        }
        .productive_preference(b)
    );
    assert!(!ProjectedPositionValue { clues: 0, ..a }.productive_preference(b));
    assert!(
        !ProjectedPositionValue {
            exposed_critical_chops: b.exposed_critical_chops + 1,
            ..a
        }
        .productive_preference(b)
    );
    assert!(
        !ProjectedPositionValue {
            committed_future_plays: b.committed_future_plays - 1,
            ..a
        }
        .productive_preference(b)
    );
    assert_eq!(analysis.planner.best_action, five);
}

#[test]
fn reviewed_turn50_move_budget_returns_an_admitted_incomplete_result() {
    // User's runtime requirement at p4v0s1 T50: cap the entire calculation,
    // including symbolic inference, rather than only exact-world enumeration.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../h_group/tests/fixtures/game-p4v0s1-before-turn8-revision.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(49).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let information = InformationSet::new(&view).unwrap();
    let convention = SupportedConvention::HGroup(crate::HGroupProfile::Max);
    let analysis = convention.analyze(information.deductions());
    let started = std::time::Instant::now();
    let result = plan_move_with_control(
        &information,
        convention,
        &analysis,
        PlannerConfig {
            objective: PlanningObjective::PerfectScore,
            move_time_limit: std::time::Duration::from_millis(100),
            ..PlannerConfig::default()
        },
        &crate::AnalysisControl::default(),
    )
    .unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    assert!(result.budget_exhausted);
    assert_eq!(result.phase, PlannerPhase::Symbolic);
    assert!(
        planning_candidates(&analysis)
            .iter()
            .any(|c| c.action == result.best_action)
    );
    assert!(result.root_actions.iter().all(|c| c.exact.is_none()));
    assert!(result.root_actions.iter().any(|c| !c.projection_evaluated));
    for comparison in result.comparisons {
        for action in [comparison.left, comparison.right] {
            assert!(
                result
                    .root_actions
                    .iter()
                    .any(|c| c.action == action && c.projection_evaluated)
            );
        }
    }
    // Fallback comparisons exclude unfinished roots, even when an
    // unevaluated root has the convention's preferred-action advantage.
    let mut evaluations = result.root_actions;
    assert!(evaluations.len() > 1);
    for evaluation in &mut evaluations {
        evaluation.projection_evaluated = false;
    }
    evaluations[0].projection_evaluated = true;
    let completed = evaluations[0].action;
    let unsearched = evaluations[1].action;
    let fallback = PlanningProgress {
        evaluations: evaluations.clone(),
        count: Some(result.world_count),
        exact_nodes: 7,
        exact_status: ExactSearchStatus::TimeLimit,
    }
    .fallback(Some(unsearched), &view)
    .unwrap();
    assert_eq!(fallback.best_action, completed);
    assert_eq!(fallback.exact_nodes, 7);
    assert_eq!(fallback.comparisons, []);
    assert_eq!(
        PlanningProgress {
            evaluations,
            count: None,
            exact_nodes: 0,
            exact_status: ExactSearchStatus::TimeLimit,
        }
        .fallback(Some(unsearched), &view),
        Err(PlannerError::Stopped(crate::AnalysisStopped::Deadline))
    );
    // Expired private scopes must not contaminate the next request.
    crate::budget::checkpoint();
}

#[test]
fn reviewed_endgame_followup_stops_at_a_certified_perfect_finish() {
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../h_group/tests/fixtures/game-p4v0s1-before-turn19-revision.json"
    ))
    .unwrap();
    for turn in [51, 52] {
        let state = replay.state_at_turn(turn).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let deductions = LogicalDeductions::new(view).unwrap();
        let profile = crate::HGroupProfile::Max;
        let control = crate::AnalysisControl::default();
        let action = crate::h_group::choose_follow_up(
            deductions.view(),
            &deductions,
            profile,
            &control,
            &[],
        )
        .unwrap()
        .unwrap();
        let (line, projection) =
            crate::h_group::project_leaf_projection(deductions.view(), profile, action, &control)
                .unwrap();
        assert_eq!(line.position_value.unwrap().score, 25);
        assert_eq!(line.strikes, 0);
        assert_eq!(projection.frontier, crate::PlanFrontier::Terminal);
        assert_eq!(projection.assumptions, []);
        assert!(projection.resources.unfunded_turn.is_none());
    }
}

// Reuse the expensive reviewed analysis for the endpoint and ablation checks.
#[test]
#[expect(clippy::too_many_lines)]
fn reviewed_turn_forty_four_prefers_a_demonstrated_perfect_finish() {
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../h_group/tests/fixtures/game-p4v0s1-before-turn19-revision.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(43).unwrap();
    let analysis = crate::analyze_position(
        &state.view_for(state.current_player()).unwrap(),
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig {
            objective: PlanningObjective::PerfectScore,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    let green = Action::Clue {
        target: hanabi_core::PlayerId::new(1),
        clue: Clue::Suit(hanabi_core::Suit::Green),
    };
    let candidate = analysis
        .planner
        .root_actions
        .iter()
        .find(|c| c.action == green)
        .unwrap();
    let discard = analysis
        .planner
        .root_actions
        .iter()
        .find(|c| c.action == Action::Discard(hanabi_core::CardId::new(31)))
        .unwrap();
    assert!(has_unconditional_perfect_finish(candidate));
    assert!(!has_unconditional_perfect_finish(discard));
    assert_eq!(
        compare_endpoints(candidate, discard),
        EndpointComparison::PreferLeft(ComparisonReason::PerfectFinish)
    );
    assert_eq!(
        compare_endpoints(discard, candidate),
        EndpointComparison::PreferRight(ComparisonReason::PerfectFinish)
    );
    assert!(has_unconditional_perfect_finish(
        analysis
            .planner
            .root_actions
            .iter()
            .find(|c| c.action == analysis.planner.best_action)
            .unwrap()
    ));
    let mut surplus = candidate.clone();
    surplus.projection.resources.tokens = 8;
    surplus
        .projection
        .checkpoints
        .last_mut()
        .unwrap()
        .value
        .clues = 8;
    surplus.symbolic_line.clues_spent = 0;
    assert_eq!(
        compare_endpoints(candidate, &surplus),
        EndpointComparison::Equivalent
    );
    assert_eq!(
        compare_endpoints(&surplus, candidate),
        EndpointComparison::Equivalent
    );
    for control in 0..4 {
        let mut incomplete = candidate.clone();
        match control {
            0 => incomplete.projection.frontier = crate::PlanFrontier::Limit,
            1 => {
                incomplete
                    .projection
                    .checkpoints
                    .last_mut()
                    .unwrap()
                    .value
                    .score = 24;
            }
            2 => incomplete.projection.resources.unfunded_turn = Some(44),
            _ => incomplete
                .projection
                .dependencies
                .push(crate::DependencyAssessment {
                    requirement: crate::ProjectionRequirement {
                        actor: hanabi_core::PlayerId::new(1),
                        action: green,
                        evidence_turn: 43,
                        kind: crate::ProjectionRequirementKind::NoUnobservedConnector {
                            identity: hanabi_core::Card::new(hanabi_core::Suit::Green, Rank::Three),
                            signal_turn: 43,
                        },
                    },
                    status: crate::DependencyStatus::Conditional { witness: None },
                }),
        }
        assert!(
            !has_unconditional_perfect_finish(&incomplete),
            "control {control}"
        );
    }
}

#[test]
fn reviewed_turn_twenty_nine_clarification_preserves_save_timing() {
    // User-reviewed p4v0s1 turn29: negative5 on Cathy's red4 is not
    // worth accelerating Bob's discards and the yellow5 Save deadline.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../h_group/tests/fixtures/game-p4v0s1-before-turn19-revision.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(28).unwrap();
    let analysis = crate::analyze_position(
        &state.view_for(state.current_player()).unwrap(),
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig {
            objective: PlanningObjective::PerfectScore,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    let play = Action::Play(hanabi_core::CardId::new(24));
    let save = Action::Clue {
        target: hanabi_core::PlayerId::new(2),
        clue: Clue::Rank(Rank::Five),
    };
    let candidate = |action| {
        analysis
            .planner
            .root_actions
            .iter()
            .find(|c| c.action == action)
            .unwrap()
    };
    let plays = candidate(play).projection.checkpoints_at(6);
    let saves = candidate(save).projection.checkpoints_at(6);
    assert!(!plays.is_empty() && !saves.is_empty());
    for a in plays {
        for b in &saves {
            assert_eq!(a.value.score, b.value.score);
            assert!(a.value.exposed_critical_chops < b.value.exposed_critical_chops);
            // The later Priority-Prompt fix now identifies Cathy's r4 in
            // both actual lines. Retain the original timing regression as
            // an arithmetic counterfactual with one extra commitment.
            assert_eq!(
                a.value.committed_future_plays,
                b.value.committed_future_plays
            );
            assert!(!b.value.productive_preference(a.value));
            let clarification = ProjectedPositionValue {
                committed_future_plays: a.value.committed_future_plays + 1,
                ..b.value
            };
            assert!(!clarification.productive_preference(a.value));
            // Negative control: identifying another play without advancing
            // a Save deadline remains useful funded progress.
            assert!(
                ProjectedPositionValue {
                    exposed_critical_chops: a.value.exposed_critical_chops,
                    ..clarification
                }
                .productive_preference(a.value)
            );
            // Realized points retain the historical funded-progress rule.
            assert!(
                ProjectedPositionValue {
                    score: b.value.score + 1,
                    ..b.value
                }
                .productive_preference(a.value)
            );
        }
    }
    assert_eq!(analysis.planner.best_action, play);
}

#[test]
fn reviewed_gentlemans_discard_keeps_bob_off_his_blue_four_chop() {
    // User ruling at p4v0s2 #13: if Alice plays her purple 4, Bob only has
    // green 2 and then yellow 1 before he discards his blue 4 chop (Bottom
    // Deck Risk). The Gentleman's Discard defers one point to Bob's known
    // purple 4, keeps him busy longer and gains a clue.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(12).unwrap();
    let analysis = crate::analyze_position(
        &state.view_for(state.current_player()).unwrap(),
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig {
            objective: PlanningObjective::PerfectScore,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    let value = |action| {
        analysis
            .planner
            .root_actions
            .iter()
            .find(|c| c.action == action)
            .unwrap()
            .symbolic_line
            .position_value
            .unwrap()
    };
    let discard = value(Action::Discard(hanabi_core::CardId::new(19)));
    let play = value(Action::Play(hanabi_core::CardId::new(19)));
    assert!(
        discard.bottom_deck_chop_runway > play.bottom_deck_chop_runway,
        "{discard:?} {play:?}"
    );
    assert_eq!(discard.score + 1, play.score);
    assert!(discard.occupies_bottom_deck_chop(play));
    assert!(!play.productive_preference(discard));
    assert_eq!(
        analysis.planner.best_action,
        Action::Discard(hanabi_core::CardId::new(19))
    );
    // Negative controls: no runway gain, two deferred points, fewer clues.
    for weaker in [
        ProjectedPositionValue {
            bottom_deck_chop_runway: play.bottom_deck_chop_runway,
            ..discard
        },
        ProjectedPositionValue {
            score: play.score - 2,
            committed_future_plays: discard.committed_future_plays + 1,
            ..discard
        },
        ProjectedPositionValue {
            clues: play.clues - 1,
            ..discard
        },
    ] {
        assert!(!weaker.occupies_bottom_deck_chop(play), "{weaker:?}");
    }
}

#[test]
fn reviewed_turn_nineteen_prefers_the_purple_reverse_finesse() {
    // p4v0s1 #19, Cathy: the user's revised fixture plays purple to Bob
    // (a Reverse Finesse on Alice's purple 2), superseding the earlier
    // 4-to-Alice ruling. The fixture supplies the move, not a reason.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../h_group/tests/fixtures/game-p4v0s1-before-turn8-revision.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(18).unwrap();
    let analysis = crate::analyze_position(
        &state.view_for(state.current_player()).unwrap(),
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig {
            objective: PlanningObjective::PerfectScore,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    let purple = Action::Clue {
        target: hanabi_core::PlayerId::new(1),
        clue: hanabi_core::Clue::Suit(hanabi_core::Suit::Purple),
    };
    assert_eq!(analysis.planner.best_action, purple);
}

#[test]
fn reviewed_turn_twenty_prefers_red_over_the_same_move_two_to_cathy() {
    // p4v0s1 #20, Donald: red to Cathy and 2 to Cathy both touch only her
    // red 2 as a Queued Finesse on Alice's red 1. The user ruled red
    // strictly better because it also gives negative red to Cathy's green
    // 4. The fixture plays red to Cathy.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../h_group/tests/fixtures/game-p4v0s1-before-turn8-revision.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(19).unwrap();
    let analysis = crate::analyze_position(
        &state.view_for(state.current_player()).unwrap(),
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig {
            objective: PlanningObjective::PerfectScore,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    let cathy = hanabi_core::PlayerId::new(2);
    let red = Action::Clue {
        target: cathy,
        clue: hanabi_core::Clue::Suit(hanabi_core::Suit::Red),
    };
    let two = Action::Clue {
        target: cathy,
        clue: hanabi_core::Clue::Rank(hanabi_core::Rank::Two),
    };
    assert_eq!(analysis.planner.best_action, red);
    let comparison = analysis
        .planner
        .comparisons
        .iter()
        .find(|c| [c.left, c.right] == [red, two] || [c.left, c.right] == [two, red])
        .expect("red and 2 to Cathy are compared");
    assert_eq!(
        (comparison.preferred, comparison.reason),
        (red, ComparisonReason::SameMoveInformation)
    );
}

#[test]
fn reviewed_turn_twenty_four_prefers_the_chop_move_ignition() {
    // User-supplied p4v0s1 branch, #24 (Donald): 5 to Cathy is a Chop Move
    // Ignition that gets Alice's purple 2 and Cathy's red 2 with one
    // clue; red to Cathy gets only red 2 and red 4.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../h_group/tests/fixtures/game-p4v0s1-chop-move-ignition-branch.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(23).unwrap();
    let analysis = crate::analyze_position(
        &state.view_for(state.current_player()).unwrap(),
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig {
            objective: PlanningObjective::PerfectScore,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    assert_eq!(
        analysis.planner.best_action,
        Action::Clue {
            target: hanabi_core::PlayerId::new(2),
            clue: hanabi_core::Clue::Rank(hanabi_core::Rank::Five),
        }
    );
}

#[test]
fn reviewed_turn_thirty_four_lets_the_player_without_useful_cards_discard() {
    // p4v0s1 #34 (Bob), user review 2026-12-13. Bob's chop cannot be a
    // card the team still needs: every remaining possibility is trash or
    // has a copy he can see. Saving Alice's yellow 4 himself or leaving
    // that Save to Donald reaches the same score and clue tokens, so the
    // player with the fewest useful cards discards. Bob holds none.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(33).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let held = |player| super::discard_assignment::known_useful_cards(&view, PlayerId::new(player));
    // Alice: red 5 and yellow 4. Cathy: red 4 and green 4. Donald: yellow 5.
    assert_eq!([held(0), held(1), held(2), held(3)], [2, 0, 2, 1]);
    let analysis = crate::analyze_position(
        &view,
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig {
            objective: PlanningObjective::PerfectScore,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    let chop = view.hands[1].iter().map(|card| card.id).min().unwrap();
    let discard = Action::Discard(chop);
    assert_eq!(analysis.planner.best_action, discard);
    let save = Action::Clue {
        target: PlayerId::new(0),
        clue: hanabi_core::Clue::Rank(hanabi_core::Rank::Four),
    };
    let evaluation = |action| {
        analysis
            .planner
            .root_actions
            .iter()
            .find(|evaluation| evaluation.action == action)
            .unwrap()
    };
    assert_eq!(
        discard_assignment::compare(&view, evaluation(save), evaluation(discard), &mut None),
        Some(EndpointComparison::PreferRight(
            ComparisonReason::DiscardAssignment
        ))
    );
    // Controls: the rule needs different discarders and equal forecasts.
    assert_eq!(
        discard_assignment::compare(&view, evaluation(discard), evaluation(discard), &mut None),
        None
    );
    let mut ahead = evaluation(save).clone();
    for checkpoint in &mut ahead.projection.checkpoints {
        checkpoint.value.score += 1;
    }
    for branch in &mut ahead.projection.discard_branches {
        for checkpoint in &mut branch.continuation.checkpoints {
            checkpoint.value.score += 1;
        }
    }
    assert_eq!(
        discard_assignment::compare(&view, &ahead, evaluation(discard), &mut None),
        None
    );
}

#[test]
fn reviewed_turn_forty_two_discards_to_draw_the_missing_green_three() {
    // p4v0s1 #42 (Bob), user review 2026-12-13: "it is optimal for bob to
    // discard because he wants to try to draw g3. it would be bad if cathy
    // drew g3, because then cathy would have to play g3 and g4 and it
    // would be quite slow." Bob discarding and Cathy cluing yellow to
    // Alice, or the reverse, reach the same position, and both hold one
    // useful card. Cathy holds the clued green 4, so green 3 is slow there.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(41).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let count = |f: fn(&PlayerView, PlayerId) -> usize| {
        [0, 1, 2, 3].map(|player| f(&view, PlayerId::new(player)))
    };
    // Donald's unclued green 4 duplicates Cathy's clued one, so it is
    // neither a useful card of his nor a reason green 3 is slow for him.
    assert_eq!(
        count(super::discard_assignment::known_useful_cards),
        [2, 1, 1, 1]
    );
    assert_eq!(count(super::discard_assignment::slow_draws), [0, 0, 1, 0]);
    let analysis = crate::analyze_position(
        &view,
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig {
            objective: PlanningObjective::PerfectScore,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    // Bob's chop is slot 3: his green 5 in slot 4 is clued.
    let mut unclued = view.hands[1]
        .iter()
        .filter(|card| card.clues.is_untouched())
        .map(|card| card.id);
    let discard = Action::Discard(unclued.next().unwrap());
    assert_eq!(analysis.planner.best_action, discard);
    assert!(analysis.planner.comparisons.iter().any(|comparison| {
        comparison.preferred == discard
            && comparison.reason == ComparisonReason::DiscardAssignment
            && matches!(
                comparison.left,
                Action::Clue {
                    clue: hanabi_core::Clue::Suit(hanabi_core::Suit::Yellow),
                    ..
                }
            )
    }));
}

#[test]
fn unprojected_discard_does_not_beat_a_known_play_on_save_pressure() {
    // p4v0s3 #7 (Cathy): in the forecast of 3 to Bob, Bob later holds a
    // known playable yellow 3. His unknown discard stops before
    // projecting anything, so its empty forecast showed no save pressure
    // and won a play/Save/discard cycle. Bob must not discard there.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-protocol/tests/fixtures/game-p4v0s3.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(6).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let analysis = crate::analyze_position(
        &view,
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig {
            objective: PlanningObjective::PerfectScore,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    let clue = analysis
        .planner
        .root_actions
        .iter()
        .find(|evaluation| {
            evaluation.action
                == Action::Clue {
                    target: PlayerId::new(1),
                    clue: hanabi_core::Clue::Rank(hanabi_core::Rank::Three),
                }
        })
        .unwrap();
    assert!(clue.projection.steps.len() >= 4);
    assert!(clue.projection.steps.iter().all(|step| {
        step.projected.actor != PlayerId::new(1)
            || !matches!(step.projected.action, Action::Discard(_))
    }));
}

#[test]
fn chop_move_of_a_bottom_deck_risk_wins_among_incomparable_lines() {
    // p4v0s3 #7 (Cathy), user ruling 2026-12-13: "saving green 4
    // permanently with the TCCM is better. but it is only better because
    // cathy knows that she has p4, so cathy knows that bob's p4 is trash.
    // the point is that cathy should be trying to find lines that
    // minimizes BDR, where lines are incomparable in other ways."
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-protocol/tests/fixtures/game-p4v0s3.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(6).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let analysis = crate::analyze_position(
        &view,
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig {
            objective: PlanningObjective::PerfectScore,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    let root = |target: u8, clue: hanabi_core::Clue| {
        analysis
            .planner
            .root_actions
            .iter()
            .find(|evaluation| {
                evaluation.action
                    == Action::Clue {
                        target: PlayerId::new(target),
                        clue,
                    }
            })
            .unwrap()
    };
    let three_to_bob = root(1, hanabi_core::Clue::Rank(hanabi_core::Rank::Three));
    let yellow_to_alice = root(0, hanabi_core::Clue::Suit(hanabi_core::Suit::Yellow));
    assert_eq!(analysis.planner.best_action, three_to_bob.action);
    // The Tempo Clue Chop Move saves Bob's green 4, the only copy Cathy
    // knows of; the yellow clue Chop Moves nothing.
    assert!(three_to_bob.chop_moves_bottom_deck_risk);
    assert!(!yellow_to_alice.chop_moves_bottom_deck_risk);
    assert_eq!(
        compare_exposed_bottom_deck_chops(three_to_bob, yellow_to_alice),
        Ordering::Greater
    );
    assert_eq!(
        compare_exposed_bottom_deck_chops(yellow_to_alice, three_to_bob),
        Ordering::Less
    );
    // Control: fewer exposed chops alone decide nothing. Without the
    // Chop Move the same forecast is not preferred.
    let mut no_chop_move = three_to_bob.clone();
    no_chop_move.chop_moves_bottom_deck_risk = false;
    assert_eq!(
        compare_exposed_bottom_deck_chops(&no_chop_move, yellow_to_alice),
        Ordering::Equal
    );
}

#[test]
fn unprojected_discard_does_not_beat_a_save_on_waiting_opportunity() {
    // p4v0s3 #7 (Cathy): in the forecast of yellow to Donald, Donald and
    // Alice discard a purple 2 and a purple 3 and Bob plays yellow 3.
    // Cathy then sees Donald's last purple 3 on his chop. The user's
    // review (2026-12-13): "the forecast shouldn't stop there, it would
    // be 3s to donald as a save clue on p3 + b3." Her unknown discard
    // projects nothing, so its empty forecast must not outrank the Save.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-protocol/tests/fixtures/game-p4v0s3.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(6).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let analysis = crate::analyze_position(
        &view,
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig {
            objective: PlanningObjective::PerfectScore,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    let clue = analysis
        .planner
        .root_actions
        .iter()
        .find(|evaluation| {
            evaluation.action
                == Action::Clue {
                    target: PlayerId::new(3),
                    clue: hanabi_core::Clue::Suit(hanabi_core::Suit::Yellow),
                }
        })
        .unwrap();
    let cathy = clue
        .projection
        .steps
        .iter()
        .find(|step| step.projected.actor == PlayerId::new(2) && step.turn > 6)
        .expect("the forecast reaches Cathy's next turn");
    // Purple and 3 both save the purple 3; which is better is not
    // asserted here.
    assert!(
        matches!(
            cathy.projected.action,
            Action::Clue { target, clue }
                if target == PlayerId::new(3)
                    && matches!(
                        clue,
                        hanabi_core::Clue::Rank(hanabi_core::Rank::Three)
                            | hanabi_core::Clue::Suit(hanabi_core::Suit::Purple)
                    )
        ),
        "{:?}",
        cathy.projected.action
    );
}

#[test]
fn turn_fifty_three_proven_own_card_is_not_an_assumption() {
    // p4v0s1 #53 (Alice): Bob's green 5 is the last card. Cluing it and
    // discarding both win in two actions. Alice has proven her slot 3 is
    // yellow 1 by card counting, so modelling Bob's view of it is not an
    // assumption, and the clue's win is as certain as the discard's.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(52).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let analysis = crate::analyze_position(
        &view,
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig {
            objective: PlanningObjective::PerfectScore,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    let clue = analysis
        .planner
        .root_actions
        .iter()
        .find(|evaluation| {
            evaluation.action
                == Action::Clue {
                    target: PlayerId::new(1),
                    clue: hanabi_core::Clue::Suit(hanabi_core::Suit::Green),
                }
        })
        .unwrap();
    assert_eq!(clue.projection.assumptions.len(), 0);
    assert_eq!(perfect_finish_actions(&clue.projection), Some(2));
}

#[test]
fn turn_eighteen_forecast_lets_bob_play_blue_five_after_the_purple_clue() {
    // p4v0s1 #18 (user review): in the forecast of the fixture's purple to
    // Alice, Bob discarded at #23 instead of playing his known blue 5. In
    // that forecast Alice misplayed her purple 5 as purple 4 without
    // waiting for Donald's purple 4 on his Finesse Position. A receiver who
    // cannot rule out the shorter reading waits for that blind play.
    // https://hanabi.github.io/level-2/#the-double-finesse--triple-finesse--quadruple-finesse
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(17).unwrap();
    let analysis = crate::analyze_position(
        &state.view_for(state.current_player()).unwrap(),
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig {
            objective: PlanningObjective::PerfectScore,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    let purple = Action::Clue {
        target: hanabi_core::PlayerId::new(0),
        clue: hanabi_core::Clue::Suit(hanabi_core::Suit::Purple),
    };
    let projection = &analysis
        .planner
        .root_actions
        .iter()
        .find(|candidate| candidate.action == purple)
        .expect("purple to Alice is evaluated")
        .projection;
    // Bob may clue first, but he plays his known blue 5 before he ever
    // discards (the user's ruling), and no one strikes.
    let bob_moves = projection
        .steps
        .iter()
        .skip(1)
        .filter(|step| step.projected.actor == hanabi_core::PlayerId::new(1))
        .map(|step| step.projected.action)
        .collect::<Vec<_>>();
    let blue_five = Action::Play(hanabi_core::CardId::new(17));
    let first_discard = bob_moves
        .iter()
        .position(|action| matches!(action, Action::Discard(_)));
    let blue_five_at = bob_moves
        .iter()
        .position(|action| *action == blue_five)
        .expect("Bob plays blue 5 in the forecast");
    assert!(first_discard.is_none_or(|discard| blue_five_at < discard));
    assert_eq!(projection.maximum_strikes(), 0);
}

fn without_handoff_evidence(
    candidate: &PlannerActionEvaluation,
    missing: &str,
) -> PlannerActionEvaluation {
    let mut incomplete = candidate.clone();
    match missing {
        "certainty" => {
            incomplete.certainly_playable = false;
            incomplete.projection.steps[0].interpreted_identities = None;
        }
        "clue" => {
            incomplete.projection.steps[1].projected.action =
                Action::Discard(hanabi_core::CardId::new(9));
        }
        "response" => incomplete.projection.steps.truncate(2),
        "funding" => incomplete.projection.resources.transitions.clear(),
        "scoring" => incomplete.projection.steps[2].consequences.score_gain = 0,
        "safety" => incomplete.projection.steps[2].consequences.strikes = 1,
        _ => unreachable!(),
    }
    incomplete
}

#[test]
fn reviewed_turn_eighteen_leaves_the_clue_to_a_teammate() {
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../h_group/tests/fixtures/game-p4v0s1-before-turn8-revision.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(17).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let analysis = crate::analyze_position(
        &view,
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig {
            objective: PlanningObjective::PerfectScore,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    let play = Action::Play(hanabi_core::CardId::new(17));
    let candidate = analysis
        .planner
        .root_actions
        .iter()
        .find(|candidate| candidate.action == play)
        .unwrap();
    // User-reviewed p4v0s1 turn 18: Bob plays b5; Cathy's funded
    // 4s-to-Alice bluff gets Donald's r1 played without using hidden draws.
    assert!(candidate.certainly_playable);
    assert_eq!(
        candidate.projection.steps[1].projected.actor,
        hanabi_core::PlayerId::new(2)
    );
    assert_eq!(
        candidate.projection.steps[1].projected.action,
        Action::Clue {
            target: hanabi_core::PlayerId::new(0),
            clue: Clue::Rank(Rank::Four),
        }
    );
    assert_eq!(
        candidate.projection.steps[2].projected.action,
        Action::Play(hanabi_core::CardId::new(23))
    );
    assert_eq!(candidate.projection.steps[2].consequences.score_gain, 1);
    let purple = analysis
        .planner
        .root_actions
        .iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: hanabi_core::PlayerId::new(3),
                    clue: Clue::Suit(Suit::Purple),
                }
        })
        .unwrap();
    assert_eq!(
        symbolic_fallback_comparison(candidate, purple, None),
        (Ordering::Greater, ComparisonReason::TeammateClueHandoff)
    );
    assert_eq!(
        symbolic_fallback_comparison(purple, candidate, None),
        (Ordering::Less, ComparisonReason::TeammateClueHandoff)
    );
    assert_eq!(
        best_symbolic_index(&[purple.clone(), candidate.clone()], None),
        Some(1)
    );

    // Evidence ablations of this reviewed position, not invented histories.
    // Unknown cards and unfunded/unfinished continuations cannot justify
    // handing off a clue. Nor does an ordinary discard earn this preference.
    for missing in [
        "certainty",
        "clue",
        "response",
        "funding",
        "scoring",
        "safety",
    ] {
        let incomplete = without_handoff_evidence(candidate, missing);
        assert!(!has_productive_teammate_handoff(&incomplete), "{missing}");
        assert_eq!(
            compare_teammate_handoff(&incomplete, purple),
            Ordering::Equal,
            "{missing}"
        );
    }
    let mut urgent = purple.clone();
    urgent.preference = urgent
        .preference
        .with_policy_tier(ConventionPolicyTier::Required);
    assert_eq!(
        symbolic_fallback_comparison(candidate, &urgent, None),
        (Ordering::Less, ComparisonReason::PolicyTier)
    );
    assert_eq!(analysis.planner.best_action, play);
}

#[test]
fn reviewed_finesse_continuation_outweighs_weaker_clue_handoff() {
    // p4v0s415 T16: user explains that the finesse plays both g2 and g3,
    // whereas green to Bob plays g2 and leaves g3 waiting in hand.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(15).unwrap();
    let analysis = crate::analyze_position(
        &state.view_for(state.current_player()).unwrap(),
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig {
            objective: PlanningObjective::PerfectScore,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    let action = Action::Clue {
        target: hanabi_core::PlayerId::new(0),
        clue: Clue::Rank(Rank::Four),
    };
    let clue = analysis
        .planner
        .root_actions
        .iter()
        .find(|c| c.action == action)
        .unwrap();
    let play = analysis
        .planner
        .root_actions
        .iter()
        .find(|c| c.action == Action::Play(hanabi_core::CardId::new(17)))
        .unwrap();
    assert!(has_productive_teammate_handoff(play));
    assert!(handoff_loses_committed_progress(play, clue));
    assert_eq!(compare_teammate_handoff(play, clue), Ordering::Equal);
    assert!(
        clue.projection
            .steps
            .iter()
            .any(|s| s.projected.action == Action::Play(hanabi_core::CardId::new(7)))
    );
    assert_eq!(analysis.planner.best_action, action);
    // A second clue buys additional work; it does not prove that the
    // immediate handoff wastes the first clue's continuation.
    let mut extra_clue = clue.clone();
    extra_clue.projection.steps[1].projected.action = action;
    extra_clue.projection.steps[1].consequences.clues_spent = 1;
    assert!(!handoff_loses_committed_progress(play, &extra_clue));
    // A play already realized is not a lost future commitment.
    let mut earlier = play.clone();
    for checkpoint in &mut earlier.projection.checkpoints {
        checkpoint.value.score = 25;
    }
    assert!(!handoff_loses_committed_progress(&earlier, clue));
    // More touched/protected cards alone are not executable progress.
    let mut weaker = clue.clone();
    for checkpoint in &mut weaker.projection.checkpoints {
        checkpoint.value.committed_future_plays = 0;
    }
    assert!(!handoff_loses_committed_progress(play, &weaker));
    assert_eq!(compare_teammate_handoff(play, &weaker), Ordering::Greater);
    // An absent forecast cannot establish that delegating loses work.
    weaker.projection.checkpoints.clear();
    assert!(!handoff_loses_committed_progress(play, &weaker));
}

#[test]
fn reviewed_convention_known_play_earns_teammate_handoff() {
    // The user's teamwork ruling covers literal and convention certainty.
    let cases = [
        (
            include_str!("../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"),
            11,
            18,
            1,
            Clue::Suit(Suit::Blue),
            4,
            false,
        ),
        (
            include_str!("../h_group/tests/fixtures/game-p4v0s1-before-turn8-revision.json"),
            17,
            17,
            0,
            Clue::Rank(Rank::Four),
            23,
            true,
        ),
    ];
    for (json, turn, card, target, clue, response, literal) in cases {
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(json).unwrap();
        let state = replay.state_at_turn(turn).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let analysis = crate::analyze_position(
            &view,
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        let action = Action::Play(hanabi_core::CardId::new(card));
        let play = analysis
            .planner
            .root_actions
            .iter()
            .find(|c| c.action == action)
            .unwrap();
        assert_eq!(play.certainly_playable, literal);
        assert_eq!(
            play.projection
                .steps
                .iter()
                .take(3)
                .map(|s| s.projected.action)
                .collect::<Vec<_>>(),
            vec![
                action,
                Action::Clue {
                    target: hanabi_core::PlayerId::new(target),
                    clue
                },
                Action::Play(hanabi_core::CardId::new(response))
            ]
        );
        assert!(has_productive_teammate_handoff(play));
        for missing in [
            "certainty",
            "clue",
            "response",
            "funding",
            "scoring",
            "safety",
        ] {
            assert!(
                !has_productive_teammate_handoff(&without_handoff_evidence(play, missing)),
                "{missing}"
            );
        }
        let mut ambiguous = without_handoff_evidence(play, "certainty");
        ambiguous.projection.steps[0].interpreted_identities = Some(crate::IdentitySet::all());
        assert!(!has_productive_teammate_handoff(&ambiguous));
        assert_eq!(analysis.planner.best_action, action);
    }
}

#[test]
fn pending_save_credit_requires_funding_and_never_creates_playable_points() {
    // Arithmetic invariant, not a synthetic convention position.
    let saved = ProjectedPositionValue {
        score: 17,
        secured_future_plays: 4,
        protected_bottom_deck_risks: 6,
        clues: 3,
        ..ProjectedPositionValue::default()
    };
    let deferred = ProjectedPositionValue {
        secured_future_plays: 3,
        protected_bottom_deck_risks: 5,
        exposed_critical_chops: 1,
        clue_demand: 1,
        ..saved
    };
    assert!(deferred.preserves_funded_progress(saved));
    assert!(!deferred.productive_preference(saved));
    for invalid in [
        ProjectedPositionValue {
            clues: 0,
            ..deferred
        },
        ProjectedPositionValue {
            clue_demand: 0,
            ..deferred
        },
        ProjectedPositionValue {
            exposed_critical_chops: 0,
            ..deferred
        },
        ProjectedPositionValue {
            secured_future_plays: 2,
            ..deferred
        },
        ProjectedPositionValue {
            save_pressure: 1,
            ..deferred
        },
    ] {
        assert!(!invalid.preserves_funded_progress(saved), "{invalid:?}");
    }
    assert!(!deferred.preserves_funded_progress(ProjectedPositionValue {
        committed_future_plays: 1,
        ..saved
    }));
}

#[test]
fn reviewed_clandestine_finesse_precedes_ejection_clarification() {
    // User-reviewed p4v0s9 T32: retain the efficient finesse instead of
    // paying to identify b5 and drawing before a fragile Ejection.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-protocol/tests/fixtures/game-p4v0s9.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(31).unwrap();
    let analysis = crate::analyze_position(
        &state.view_for(state.current_player()).unwrap(),
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig {
            objective: PlanningObjective::PerfectScore,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    let finesse = Action::Clue {
        target: hanabi_core::PlayerId::new(0),
        clue: Clue::Rank(Rank::Four),
    };
    assert_eq!(analysis.planner.best_action, finesse);
    let a = analysis
        .planner
        .root_actions
        .iter()
        .find(|c| c.action == finesse)
        .unwrap();
    let b = analysis
        .planner
        .root_actions
        .iter()
        .find(|c| c.action == Action::Discard(hanabi_core::CardId::new(14)))
        .unwrap();
    assert!(a.projection_evaluated && b.projection_evaluated);
    assert!(!a.draws_card && b.draws_card);
    assert!(!matches!(
        compare_endpoint_evidence(a, b, &mut None),
        EndpointComparison::PreferRight(_)
    ));
}

#[test]
fn reviewed_ejection_clarification_does_not_spend_extra_tokens() {
    // p4v0s9 T32, reviewed 2026-10-03: the two lines through T39
    // have equal score and commitments. Exactly identifying the saved b5
    // does not justify losing two clues or risking the intervening draw.
    let finesse = ProjectedPositionValue {
        score: 19,
        clues: 3,
        secured_future_plays: 2,
        committed_future_plays: 1,
        identified_future_plays: 1,
        ..ProjectedPositionValue::default()
    };
    let ejection = ProjectedPositionValue {
        clues: 1,
        identified_future_plays: 2,
        ..finesse
    };
    assert!(ejection.productive_preference(finesse));
    assert!(!ejection.preserves_clarification_funding(finesse));
    // Clarification remains useful at equal resources; actual extra work
    // retains precedence when it is funded.
    for control in [
        ProjectedPositionValue {
            clues: 3,
            ..ejection
        },
        ProjectedPositionValue {
            score: 20,
            ..ejection
        },
        ProjectedPositionValue {
            committed_future_plays: 2,
            ..ejection
        },
    ] {
        assert!(control.productive_preference(finesse));
        assert!(control.preserves_clarification_funding(finesse));
    }
}

/// User ruling, p4v0s2 #8: Alice's forecast had cluing blue to Cathy a
/// point ahead of playing her known blue 1 after eleven moves (11 with 2
/// tokens against 10 with 3 tokens and one committed play). That lead is
/// only timing. Her red Discharge at #14 lines up one more play than the
/// blue 1 does, so it is a real gain and stays comparable.
#[test]
fn a_clue_that_leads_a_play_only_in_timing_gains_nothing() {
    let clue_first = ProjectedPositionValue {
        score: 11,
        clues: 2,
        ..ProjectedPositionValue::default()
    };
    let play_first = ProjectedPositionValue {
        score: 10,
        clues: 3,
        committed_future_plays: 1,
        ..ProjectedPositionValue::default()
    };
    assert!(clue_first.productive_preference(play_first));
    assert!(clue_first.leads_only_in_timing(play_first));

    let discharge = ProjectedPositionValue {
        score: 7,
        clues: 1,
        committed_future_plays: 3,
        ..ProjectedPositionValue::default()
    };
    let play = ProjectedPositionValue {
        score: 7,
        clues: 3,
        committed_future_plays: 2,
        ..ProjectedPositionValue::default()
    };
    assert!(!discharge.leads_only_in_timing(play));
    // A clue that leaves fewer needed single-copy cards on chops is not
    // merely early.
    assert!(!clue_first.leads_only_in_timing(ProjectedPositionValue {
        exposed_bottom_deck_chops: 1,
        ..play_first
    }));
}

#[test]
fn funded_progress_precedes_surplus_tokens_but_not_required_funding() {
    let productive = ProjectedPositionValue {
        score: 19,
        clues: 2,
        clue_demand: 1,
        ..ProjectedPositionValue::default()
    };
    let discard = ProjectedPositionValue {
        score: 17,
        clues: 4,
        clue_demand: 1,
        ..ProjectedPositionValue::default()
    };
    assert!(productive.productive_preference(discard));
    assert!(
        ProjectedPositionValue {
            clues: 0,
            clue_demand: 0,
            ..productive
        }
        .productive_preference(discard)
    );
    assert!(!discard.productive_preference(productive));
    assert!(!productive.productive_preference(ProjectedPositionValue {
        protected_bottom_deck_risks: 1,
        ..discard
    }));
    assert!(
        !ProjectedPositionValue {
            clues: 0,
            ..productive
        }
        .productive_preference(discard)
    );
    assert!(
        ProjectedPositionValue {
            exposed_critical_chops: 1,
            ..productive
        }
        .productive_preference(discard)
    );
    assert!(
        !ProjectedPositionValue {
            exposed_critical_chops: 1,
            clues: 0,
            ..productive
        }
        .productive_preference(discard)
    );
    assert!(
        !ProjectedPositionValue {
            exposed_critical_chops: 2,
            ..productive
        }
        .productive_preference(discard)
    );
    assert!(
        !ProjectedPositionValue {
            secured_future_plays: 2,
            ..discard
        }
        .productive_preference(discard)
    );
    assert!(
        !ProjectedPositionValue {
            finesse_opportunities: 2,
            ..discard
        }
        .productive_preference(discard)
    );
}

#[test]
fn save_pressure_cannot_reward_leaving_a_critical_chop_exposed() {
    let saved = ProjectedPositionValue {
        save_pressure: 1,
        ..ProjectedPositionValue::default()
    };
    let exposed = ProjectedPositionValue {
        exposed_critical_chops: 1,
        ..ProjectedPositionValue::default()
    };
    assert_eq!(compare_save_pressure(saved, exposed), Ordering::Equal);
    assert_eq!(compare_save_pressure(exposed, saved), Ordering::Equal);
    let equally_protected = ProjectedPositionValue::default();
    assert_eq!(
        compare_save_pressure(equally_protected, saved),
        Ordering::Greater
    );
    assert_eq!(
        compare_save_pressure(saved, equally_protected),
        Ordering::Less
    );
}

#[test]
fn reviewed_turn_fourteen_preserves_known_card_over_speculative_discard() {
    // User-reviewed p4v0s1 turn 14: green protects p4. At future
    // efficiency 0.71 there is no need to sacrifice it for red's extra
    // efficiency. Analyze only Bob's view, not future deck identities.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../h_group/tests/fixtures/game-p4v0s1-before-turn18-revision.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(13).unwrap();
    let analysis = crate::analyze_position(
        &state.view_for(state.current_player()).unwrap(),
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig::default(),
    )
    .unwrap();
    let clue = |suit| Action::Clue {
        target: hanabi_core::PlayerId::new(3),
        clue: hanabi_core::Clue::Suit(suit),
    };
    let candidate = |suit| {
        analysis
            .planner
            .root_actions
            .iter()
            .find(|c| c.action == clue(suit))
            .unwrap()
    };
    let red = candidate(hanabi_core::Suit::Red);
    let green = candidate(hanabi_core::Suit::Green);
    assert!(red.projection.steps.iter().any(|step| {
        step.projected.action == Action::Discard(hanabi_core::CardId::new(12))
            && step.consequences.bottom_deck_risk.is_some()
    }));
    assert_eq!(green.projection.maximum_bottom_deck_risks(), 0);
    assert_eq!(compare_bottom_deck_risks(red, green), Ordering::Greater);
    assert_eq!(compare_bottom_deck_risks(green, red), Ordering::Less);
    assert_eq!(analysis.planner.best_action, clue(hanabi_core::Suit::Green));
}

#[test]
fn a_chosen_discard_is_no_loss_against_a_line_that_only_postpones_it() {
    // p4v0s2 #6: in the fixture Bob clues blue to Donald (a 5 Color
    // Ejection). Twelve actions on, Alice discards her yellow 4 with a
    // clue token in hand. The 5 Save line stops at the same point with
    // that yellow 4 still on her chop and no clue tokens, so it has not
    // avoided the risk. The control is p4v0s1 #14 above, where the
    // discard is forced by an empty clue bank.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(5).unwrap();
    let analysis = crate::analyze_position(
        &state.view_for(state.current_player()).unwrap(),
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig::default(),
    )
    .unwrap();
    let donald = hanabi_core::PlayerId::new(3);
    let candidate = |clue| {
        analysis
            .planner
            .root_actions
            .iter()
            .find(|c| {
                c.action
                    == Action::Clue {
                        target: donald,
                        clue,
                    }
            })
            .unwrap()
    };
    let blue = candidate(hanabi_core::Clue::Suit(hanabi_core::Suit::Blue));
    let five = candidate(hanabi_core::Clue::Rank(hanabi_core::Rank::Five));
    assert_eq!(compare_bottom_deck_risks(blue, five), Ordering::Equal);
    assert_eq!(compare_bottom_deck_risks(five, blue), Ordering::Equal);
    assert_eq!(analysis.planner.best_action, blue.action);
}

#[test]
fn which_chop_cards_are_exposed_is_not_a_difference_in_value() {
    // The frontier value names the exposed chop cards so a postponed
    // discard can be recognized. Two positions that expose different
    // cards but agree on every count are equally good: neither may
    // "dominate" the other (p4v0s2 #8 flipped from the fixture's purple
    // to blue to Alice when the names counted as a difference).
    let mut one = ProjectedPositionValue {
        exposed_bottom_deck_chops: 1,
        ..ProjectedPositionValue::default()
    };
    let mut other = one;
    one.exposed_bottom_deck_chop_cards
        .insert(hanabi_core::CardId::new(2));
    other
        .exposed_bottom_deck_chop_cards
        .insert(hanabi_core::CardId::new(7));
    assert_eq!(one, other);
    assert!(!one.dominates(other) && !other.dominates(one));
    assert!(
        one.exposed_bottom_deck_chop_cards
            .contains(hanabi_core::CardId::new(2))
    );
    assert!(
        !one.exposed_bottom_deck_chop_cards
            .contains(hanabi_core::CardId::new(7))
    );
}

#[test]
fn reviewed_turn_eleven_optional_future_discard_does_not_cancel_immediate_risk() {
    // User-reviewed p4v0s1 turn 11: Cathy risks an unknown card now;
    // Donald's later unknown discard remains optional with a clue left.
    // No hidden hand identity or deck order is supplied to planning.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../h_group/tests/fixtures/game-p4v0s1-before-turn18-revision.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(10).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let analysis = crate::analyze_position(
        &view,
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig::default(),
    )
    .unwrap();
    assert!(
        analysis
            .information
            .deductions()
            .possible_identities(hanabi_core::CardId::new(9))
            .unwrap()
            .contains(hanabi_core::Card::new(
                hanabi_core::Suit::Green,
                hanabi_core::Rank::Three
            ))
    );
    let discard = analysis
        .planner
        .root_actions
        .iter()
        .find(|c| c.action == Action::Discard(hanabi_core::CardId::new(9)))
        .unwrap();
    let stall_action = Action::Clue {
        target: hanabi_core::PlayerId::new(1),
        clue: hanabi_core::Clue::Rank(hanabi_core::Rank::Five),
    };
    let stall = analysis
        .planner
        .root_actions
        .iter()
        .find(|c| c.action == stall_action)
        .unwrap();
    assert_eq!(discard.projection.steps, []);
    assert!(
        discard
            .projection
            .unresolved_discard
            .unwrap()
            .bottom_deck_risk
    );
    assert_eq!(stall.projection.resources.tokens, 1);
    let future = stall.projection.unresolved_discard.unwrap();
    assert!(future.bottom_deck_risk);
    assert!(!future.required_protection);
    assert_eq!(compare_bottom_deck_risks(discard, stall), Ordering::Greater);
    assert_eq!(compare_bottom_deck_risks(stall, discard), Ordering::Less);
    assert_eq!(analysis.planner.best_action, stall_action);
    // This distinction must not erase a required future sacrifice or a
    // discard selected at a frontier where no clue token remains.
    let mut required = stall.clone();
    required
        .projection
        .unresolved_discard
        .as_mut()
        .unwrap()
        .required_protection = true;
    assert_eq!(
        compare_bottom_deck_risks(discard, &required),
        Ordering::Equal
    );
    let mut no_token = stall.clone();
    no_token.projection.resources.tokens = 0;
    assert_eq!(
        compare_bottom_deck_risks(discard, &no_token),
        Ordering::Equal
    );
}

#[test]
fn held_card_development_cannot_buy_away_realized_progress() {
    // Comparator invariant, not an invented convention history.
    let played = ProjectedPositionValue {
        score: 3,
        secured_future_plays: 2,
        clues: 5,
        clue_demand: 1,
        ..Default::default()
    };
    let queued = ProjectedPositionValue {
        score: 2,
        secured_future_plays: 4,
        clues: 4,
        ..played
    };
    assert!(!queued.developed_points_preference(played));
    assert!(!played.developed_points_preference(queued));
    // Once actual plays catch up, additional secured cards still matter.
    assert!(ProjectedPositionValue { score: 3, ..queued }.developed_points_preference(played));
}

#[test]
#[expect(clippy::too_many_lines)]
fn delayed_known_bdr_is_not_avoidance_at_the_shared_cutoff() {
    // Comparison invariant, not an invented convention/strategy history.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(1).unwrap();
    let d = LogicalDeductions::new(state.view_for(state.current_player()).unwrap()).unwrap();
    let mut early = symbolic_evaluation(
        &d,
        ConventionAction {
            action: Action::Discard(hanabi_core::CardId::new(4)),
            preference: crate::ActionPreference::new(0, false),
            reason: crate::ConventionActionReason::Fallback,
        },
    );
    let mut delayed = early.clone();
    let risk = crate::PlanStep {
        interpreted_identities: None,
        turn: 1,
        projected: crate::ProjectedAction {
            actor: state.current_player(),
            action: early.action,
        },
        depends_on: None,
        consequences: crate::ProjectedConsequences {
            bottom_deck_risk: Some(hanabi_core::Card::new(
                hanabi_core::Suit::Red,
                hanabi_core::Rank::Four,
            )),
            ..Default::default()
        },
    };
    early.projection.steps = vec![risk];
    early.projection.checkpoints = vec![RotationCheckpoint {
        actions: 1,
        discards: 1,
        value: ProjectedPositionValue::default(),
    }];
    delayed.projection.steps = vec![
        crate::PlanStep {
            consequences: crate::ProjectedConsequences::default(),
            ..risk
        },
        risk,
    ];
    delayed.projection.checkpoints = vec![RotationCheckpoint {
        actions: 2,
        discards: 1,
        value: ProjectedPositionValue::default(),
    }];
    assert_eq!(compare_bottom_deck_risks(&early, &delayed), Ordering::Equal);
    assert_eq!(compare_bottom_deck_risks(&delayed, &early), Ordering::Equal);
    // Both forecasts contain a loss, but the shorter one reaches it
    // first. Better resources before that loss cannot certify dominance.
    let mut resource_rich = early.clone();
    let mut safer_prefix = delayed.clone();
    resource_rich.symbolic_line.actions = 1;
    safer_prefix.symbolic_line.actions = 2;
    resource_rich.projection.checkpoints[0].value.score = 1;
    safer_prefix.projection.checkpoints.insert(
        0,
        RotationCheckpoint {
            actions: 1,
            discards: 0,
            value: ProjectedPositionValue::default(),
        },
    );
    assert_eq!(
        compare_endpoint_evidence(&resource_rich, &safer_prefix, &mut None),
        EndpointComparison::PreferLeft(ComparisonReason::FundedProgress)
    );
    assert_eq!(
        compare_endpoints(&resource_rich, &safer_prefix),
        EndpointComparison::Incomparable
    );
    assert_eq!(
        compare_endpoints(&safer_prefix, &resource_rich),
        EndpointComparison::Incomparable
    );
    // Reaching an unresolved discard sooner is not a recorded loss.
    // Both continuations assess the same possible BDR; its later arrival
    // must not erase already demonstrated progress (p4v0s1 turn 23).
    let mut uncertain_early = resource_rich.clone();
    let mut uncertain_later = safer_prefix.clone();
    let (_, unknown) = crate::h_group::project_leaf_projection(
        d.view(),
        crate::HGroupProfile::Max,
        early.action,
        &crate::AnalysisControl::default(),
    )
    .unwrap();
    for candidate in [&mut uncertain_early, &mut uncertain_later] {
        for step in &mut candidate.projection.steps {
            step.consequences.bottom_deck_risk = None;
        }
        candidate.projection.unresolved_discard = unknown.unresolved_discard;
        let discard = candidate.projection.unresolved_discard.as_mut().unwrap();
        discard.bottom_deck_risk = true;
        discard.required_protection = false;
        discard.strategically_selected = true;
    }
    assert_eq!(
        compare_endpoints(&uncertain_early, &uncertain_later),
        EndpointComparison::PreferLeft(ComparisonReason::FundedProgress)
    );
    delayed.projection.steps[1].consequences.bottom_deck_risk = None;
    delayed.projection.checkpoints[0].value.exposed_chop_quality =
        crate::SecuredCardQuality::from_cards([crate::future_card_quality::FutureCardQuality {
            rank: hanabi_core::Rank::Three,
            missing_predecessors: 2,
            visible_successor: false,
        }]);
    delayed.symbolic_line.position_value = Some(delayed.projection.checkpoints[0].value);
    assert_eq!(
        compare_bottom_deck_risks(&early, &delayed),
        Ordering::Equal,
        "stopping before a newly exposed chop is discarded does not remove its risk"
    );
    delayed.projection.checkpoints[0].value.exposed_chop_quality =
        crate::SecuredCardQuality::default();
    delayed.symbolic_line.position_value = Some(delayed.projection.checkpoints[0].value);
    delayed.projection.frontier = crate::PlanFrontier::Terminal;
    assert_eq!(
        compare_bottom_deck_risks(&early, &delayed),
        Ordering::Greater
    );
    early.projection.checkpoints[0].actions = 0;
    early.projection.steps[0].consequences.bottom_deck_risk = None;
    delayed.projection.steps[1].consequences.bottom_deck_risk = risk.consequences.bottom_deck_risk;
    assert_eq!(
        compare_bottom_deck_risks(&early, &delayed),
        Ordering::Equal,
        "a longer speculative tail alone must not penalize a candidate"
    );
    assert!(
        unknown
            .unresolved_discard
            .is_some_and(|discard| discard.bottom_deck_risk)
    );
    delayed.projection = unknown;
    early.projection.frontier = crate::PlanFrontier::Terminal;
    assert_eq!(
        compare_bottom_deck_risks(&early, &delayed),
        Ordering::Less,
        "preserve risk at an unresolved discard inside the shared prefix"
    );
}

/// User review of p4v0s2 #40 (pre-#39-revision fixture): Donald's
/// discard of an unseen card still wins in every revealed-identity branch
/// and finishes at #46, a turn before cluing green first (#47).
#[test]
fn a_sooner_certain_perfect_finish_beats_a_later_one() {
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../h_group/tests/fixtures/game-p4v0s2-before-turn39-revision.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(39).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let project = |root| {
        crate::h_group::project_h_group_projection(
            &view,
            crate::HGroupProfile::Max,
            root,
            8,
            &crate::AnalysisControl::default(),
        )
        .unwrap()
        .1
    };
    let discard = project(Action::Discard(hanabi_core::CardId::new(21)));
    let green = project(Action::Clue {
        target: hanabi_core::PlayerId::new(1),
        clue: Clue::Suit(hanabi_core::Suit::Green),
    });
    let [_, ..] = discard.discard_branches.as_slice() else {
        panic!("the unseen discard branches on its identity");
    };
    assert_eq!(perfect_finish_actions(&discard), Some(7));
    assert_eq!(perfect_finish_actions(&green), Some(8));
}

#[test]
fn unfinished_sibling_does_not_erase_a_witnessed_conditional_loss() {
    // Algorithm invariant, not a synthetic convention ruling.
    let step = crate::PlanStep {
        interpreted_identities: None,
        turn: 0,
        projected: crate::ProjectedAction {
            actor: hanabi_core::PlayerId::new(0),
            action: Action::Discard(hanabi_core::CardId::new(0)),
        },
        depends_on: None,
        consequences: crate::ProjectedConsequences::default(),
    };
    let mut safe = ProjectionEvidence {
        steps: vec![step, step],
        checkpoints: vec![RotationCheckpoint {
            actions: 2,
            discards: 0,
            value: ProjectedPositionValue::default(),
        }],
        ..ProjectionEvidence::default()
    };
    let mut short = safe.clone();
    short.steps.truncate(1);
    short.checkpoints[0].actions = 1;
    let mut loss = safe.clone();
    loss.steps[1].consequences.save_principle_violation =
        Some(crate::SavePrincipleViolation::UniqueTwo);
    let mut branched = short.clone();
    for continuation in [short.clone(), loss] {
        branched.private_branches.push(crate::PrivateHandBranch {
            turn: 0,
            actor: hanabi_core::PlayerId::new(0),
            assignments: Vec::new(),
            continuation,
        });
    }
    assert_eq!(branched.common_horizon(), 1);
    assert_eq!(compare_save_histories(&branched, &safe), Ordering::Greater);
    assert_eq!(compare_save_histories(&safe, &branched), Ordering::Less);
    assert_eq!(compare_save_histories(&branched, &short), Ordering::Equal);
    safe.steps[1].consequences.save_principle_violation =
        Some(crate::SavePrincipleViolation::UniqueTwo);
    assert_eq!(compare_save_histories(&branched, &safe), Ordering::Equal);
}

#[test]
fn save_violation_cannot_be_outvoted_by_priority_or_a_trimmed_summary() {
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../h_group/tests/fixtures/game-p4v0s3-before-turn1-purple-revision.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(13).unwrap();
    let d = LogicalDeductions::new(state.view_for(state.current_player()).unwrap()).unwrap();
    let safe = symbolic_evaluation(
        &d,
        ConventionAction {
            action: Action::Clue {
                target: hanabi_core::PlayerId::new(2),
                clue: Clue::Suit(hanabi_core::Suit::Green),
            },
            preference: crate::ActionPreference::new(1, false),
            reason: crate::ConventionActionReason::Fallback,
        },
    );
    let mut unsafe_line = safe.clone();
    unsafe_line.action = Action::Clue {
        target: hanabi_core::PlayerId::new(2),
        clue: Clue::Rank(hanabi_core::Rank::Two),
    };
    unsafe_line.preference = crate::ActionPreference::new(9999, false);
    // Algorithm invariant: this tail lies beyond the aggregate summary.
    unsafe_line.projection.steps.push(crate::PlanStep {
        interpreted_identities: None,
        turn: 14,
        projected: crate::ProjectedAction {
            actor: hanabi_core::PlayerId::new(2),
            action: Action::Discard(hanabi_core::CardId::new(10)),
        },
        depends_on: None,
        consequences: crate::ProjectedConsequences {
            save_principle_violation: Some(crate::SavePrincipleViolation::UniqueDelayedPlayable),
            ..Default::default()
        },
    });
    assert_eq!(best_symbolic_index(&[safe, unsafe_line], None), Some(0));
}

#[test]
fn completed_plan_token_reserve_requires_all_points_and_unblocked_plays() {
    let mut value = ProjectedPositionValue {
        score: 23,
        secured_future_plays: 2,
        clue_demand: 1,
        ..ProjectedPositionValue::default()
    };
    assert_eq!(value.funded_completion_reserve(4), Some(6));
    value.score -= 1;
    assert_eq!(value.funded_completion_reserve(4), None);
    value.score += 1;
    value.blocked_clued_cards = 1;
    assert_eq!(value.funded_completion_reserve(4), None);
}

#[test]
fn additional_protection_cannot_hide_preexisting_congestion_or_token_cost() {
    let exposed = ProjectedPositionValue {
        score: 19,
        clues: 4,
        exposed_critical_chops: 1,
        blocked_clued_cards: 3,
        secured_future_plays: 3,
        protected_bottom_deck_risks: 3,
        ..ProjectedPositionValue::default()
    };
    let mut protected = ProjectedPositionValue {
        exposed_critical_chops: 0,
        blocked_clued_cards: 4,
        secured_future_plays: 4,
        protected_bottom_deck_risks: 4,
        ..exposed
    };
    assert!(protected.protection_development_preference(exposed));
    protected.blocked_clued_cards += 1;
    assert!(!protected.protection_development_preference(exposed));
    protected.blocked_clued_cards -= 1;
    protected.clues -= 1;
    assert!(!protected.protection_development_preference(exposed));
}

#[test]
fn rotation_development_preserves_resources_and_separates_opportunity_from_proof() {
    let efficient = ProjectedPositionValue {
        score: 10,
        secured_future_plays: 4,
        clues: 1,
        clue_demand: 1,
        ..ProjectedPositionValue::default()
    };
    let mut extra_discard = efficient;
    extra_discard.clues = 2;
    assert!(efficient.development_preference(extra_discard, 1, 2));
    extra_discard.clue_demand = 2;
    assert!(!efficient.development_preference(extra_discard, 1, 2));
    let mut opportunity = efficient;
    opportunity.playable_finesse_opportunities = 1;
    assert!(
        !opportunity.dominates(efficient),
        "an option is not a secured point"
    );
    assert!(!efficient.dominates(opportunity));
    opportunity.score -= 1;
    assert!(!opportunity.development_preference(efficient, 1, 2));
}

#[test]
fn conditional_opportunities_cannot_spend_needed_tokens_or_known_progress() {
    let opportunity = ProjectedPositionValue {
        clues: 2,
        clue_demand: 1,
        conditional_successors: 1,
        ..ProjectedPositionValue::default()
    };
    let mut refund = ProjectedPositionValue {
        clues: 3,
        clue_demand: 1,
        ..ProjectedPositionValue::default()
    };
    assert_eq!(
        opportunity.conditional_continuation_preference(refund),
        Some(true)
    );
    assert_eq!(
        refund.conditional_continuation_preference(opportunity),
        Some(false)
    );
    refund.clue_demand = 3;
    assert_eq!(
        opportunity.conditional_continuation_preference(refund),
        None
    );
    assert!(refund.dominates(opportunity));
    refund.clue_demand = 1;
    refund.score = 1;
    assert_eq!(
        opportunity.conditional_continuation_preference(refund),
        None
    );
    assert!(refund.dominates(opportunity));
}

#[test]
fn partial_endpoint_pruning_preserves_the_reviewed_yellow_clue() {
    // Reviewed p4v0s415 turn 26: y4 gives Cathy a y5 continuation.
    // A partial b5 endpoint's extra token must not eliminate y4 and
    // thereby hand the decision to an unprojected discard.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(25).unwrap();
    let information =
        InformationSet::new(&state.view_for(state.current_player()).unwrap()).unwrap();
    let result = plan_move(
        &information,
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig::default(),
    )
    .unwrap();
    let yellow = Action::Clue {
        target: PlayerId::new(0),
        clue: Clue::Suit(Suit::Yellow),
    };
    let blue = Action::Clue {
        target: PlayerId::new(0),
        clue: Clue::Suit(Suit::Blue),
    };
    assert_eq!(result.best_action, yellow);
    // Since committed future plays are counted separately (reviewed
    // p4v0s9 turn 10), y4's established y5 continuation also wins the
    // pair directly, so the partial b5 endpoint's extra token cannot
    // eliminate it. (This pair originally preferred blue and reached
    // yellow only through cycle handling.)
    let pair = result
        .root_actions
        .iter()
        .filter(|candidate| candidate.action == yellow || candidate.action == blue)
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(
        pair[best_symbolic_index(&pair, None).unwrap()].action,
        yellow
    );
    // Algorithmic invariants: this cycle resolves to the reviewed winner,
    // independently of enumeration order or removal of its blue member.
    let mut candidates = result.root_actions.clone();
    candidates.retain(|candidate| candidate.action != blue);
    assert_eq!(
        candidates[best_symbolic_index(&candidates, None).unwrap()].action,
        yellow
    );
    candidates = result.root_actions;
    candidates.reverse();
    assert_eq!(
        candidates[best_symbolic_index(&candidates, None).unwrap()].action,
        yellow
    );
}

#[test]
fn reviewed_two_for_one_beats_a_speculative_finesse_tiebreaker() {
    // User-reviewed p4v0s1 turn 3: blue to Bob is a 2-for-1;
    // 1s to Alice is a 1-for-1 with a speculative future y2 finesse.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../h_group/tests/fixtures/game-p4v0s1-before-turn18-revision.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(2).unwrap();
    let information =
        InformationSet::new(&state.view_for(state.current_player()).unwrap()).unwrap();
    let result = plan_move(
        &information,
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig::default(),
    )
    .unwrap();
    let blue = Action::Clue {
        target: PlayerId::new(1),
        clue: Clue::Suit(Suit::Blue),
    };
    let ones = Action::Clue {
        target: PlayerId::new(0),
        clue: Clue::Rank(Rank::One),
    };
    assert_eq!(result.best_action, blue);
    let blue = result
        .root_actions
        .iter()
        .find(|c| c.action == blue)
        .unwrap();
    let ones = result
        .root_actions
        .iter()
        .find(|c| c.action == ones)
        .unwrap();
    assert_eq!(blue.newly_touched, 2);
    assert_eq!(ones.newly_touched, 1);
    let b = blue.symbolic_line.position_value.unwrap();
    let o = ones.symbolic_line.position_value.unwrap();
    assert_eq!(
        b.without_speculative_finesse(),
        o.without_speculative_finesse()
    );
    assert!(o.finesse_opportunities > b.finesse_opportunities);
    assert!(!o.dominates(b));
    assert!(!b.dominates(o));

    // Algorithmic ordering check, not a changed replay expectation:
    // on a true priority tie the opportunity may decide the result.
    let mut tied = [blue.clone(), ones.clone()];
    tied[1].preference = tied[0].preference;
    assert_eq!(best_symbolic_index(&tied, None), Some(1));
    tied[1].symbolic_line.position_value.as_mut().unwrap().clues -= 1;
    assert_eq!(best_symbolic_index(&tied, None), Some(0));
}

#[test]
fn every_reviewed_root_is_projected_despite_unequal_priorities() {
    fn check_branches(evidence: &crate::ProjectionEvidence) {
        for branch in evidence.branches() {
            assert!(branch.steps.starts_with(&evidence.steps));
            assert!(branch.resources.unfunded_turn.is_none());
            check_branches(branch);
        }
    }

    // p4v0s2 turn 8 reproduces the old unique-best projection bypass.
    // This asserts planner mechanics, not that the Save is optimal.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(7).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let information = InformationSet::new(&view).unwrap();
    let result = plan_move(
        &information,
        SupportedConvention::HGroup(crate::HGroupProfile::Max),
        PlannerConfig::default(),
    )
    .unwrap();
    assert!(result.root_actions.len() >= 3);
    // Algorithmic contracts on real candidates: ordering and legacy
    // diagnostic numbers cannot change the semantic decision.
    let (selected, comparisons) = compare_symbolic_candidates(&result.root_actions, None);
    let selected_action = result.root_actions[selected.unwrap()].action;
    assert_eq!(
        comparisons.len(),
        result.root_actions.len() * (result.root_actions.len() - 1) / 2
    );
    for offset in 0..result.root_actions.len() {
        let mut reordered = result.root_actions.clone();
        reordered.rotate_left(offset);
        reordered.reverse();
        let (index, _) = compare_symbolic_candidates(&reordered, None);
        assert_eq!(reordered[index.unwrap()].action, selected_action);
    }
    for root in &result.root_actions {
        // Branching evidence stores the pre-branch prefix at its root.
        // The summary may additionally include actions common to every
        // child; it must not count a branch-specific continuation.
        let common_steps = if let Some(first) = root.projection.clue_branches.first() {
            first
                .continuation
                .steps
                .iter()
                .enumerate()
                .take_while(|(index, step)| {
                    root.projection
                        .clue_branches
                        .iter()
                        .all(|branch| branch.continuation.steps.get(*index) == Some(*step))
                })
                .count()
        } else {
            root.projection.steps.len()
        };
        assert_eq!(common_steps, usize::from(root.symbolic_line.actions));
        assert!(root.projection.resources.unfunded_turn.is_none());
        check_branches(&root.projection);
    }
    let mut incomparable = result.root_actions[0].clone();
    incomparable.symbolic_line.actions = incomparable.symbolic_line.actions.saturating_add(1);
    assert_eq!(
        compare_endpoints(&result.root_actions[0], &incomparable),
        EndpointComparison::Incomparable
    );
    assert!(
        result
            .root_actions
            .iter()
            .all(|root| root.symbolic_line.actions > 0)
    );
    assert!(
        result
            .root_actions
            .iter()
            .any(|root| root.symbolic_line.actions > 1)
    );
    let mut alternatives = vec![result.root_actions[0].clone(); 2];
    alternatives[0].preference = crate::ActionPreference::new(1000, false);
    alternatives[0].symbolic_line.strikes = 1;
    alternatives[1].preference = crate::ActionPreference::new(1, false);
    alternatives[1].symbolic_line.strikes = 0;
    assert_eq!(
        best_symbolic_index(&alternatives, None),
        Some(1),
        "a larger heuristic must not hide a projected misplay"
    );
}

#[test]
fn opening_planning_is_deterministic_and_symbolic() {
    let state = FullState::new_standard(2, standard_deck()).unwrap();
    let information = InformationSet::new(&state.view_for(PlayerId::new(0)).unwrap()).unwrap();
    let first = plan_move(
        &information,
        SupportedConvention::None,
        PlannerConfig::default(),
    )
    .unwrap();
    let second = plan_move(
        &information,
        SupportedConvention::None,
        PlannerConfig::default(),
    )
    .unwrap();
    assert_eq!(first, second);
    assert_eq!(first.phase, PlannerPhase::Symbolic);
    assert!(!first.world_count.is_exact());
    assert_eq!(first.best_action, Action::Play(hanabi_core::CardId::new(4)));
}

#[test]
fn forced_continuation_is_the_only_planning_candidate() {
    let first = Action::Play(hanabi_core::CardId::new(0));
    let forced = Action::Play(hanabi_core::CardId::new(1));
    let analysis = ConventionAnalysis {
        actions: vec![
            ConventionAction {
                action: first,
                preference: crate::ActionPreference::new(900, false),
                reason: crate::ConventionActionReason::PromisedPlay,
            },
            ConventionAction {
                action: forced,
                preference: crate::ActionPreference::new(400, false)
                    .with_policy_tier(ConventionPolicyTier::Required),
                reason: crate::ConventionActionReason::PromisedPlay,
            },
        ],
        forced_action: Some(forced),
        ..ConventionAnalysis::default()
    };

    assert_eq!(
        planning_candidates(&analysis).as_ref(),
        &[ConventionAction {
            action: forced,
            preference: crate::ActionPreference::new(400, false)
                .with_policy_tier(ConventionPolicyTier::Required),
            reason: crate::ConventionActionReason::PromisedPlay,
        }]
    );
}

#[test]
fn required_policy_tier_outweighs_a_larger_heuristic_number() {
    let state = FullState::new_standard(2, standard_deck()).unwrap();
    let deductions = LogicalDeductions::new(state.view_for(PlayerId::new(0)).unwrap()).unwrap();
    let legal = deductions.view().legal_actions();
    let low_required = ConventionAction {
        action: legal[0],
        preference: crate::ActionPreference::new(1, false)
            .with_policy_tier(ConventionPolicyTier::Required),
        reason: crate::ConventionActionReason::PromisedPlay,
    };
    let high_admitted = ConventionAction {
        action: legal[1],
        preference: crate::ActionPreference::new(10_000, false),
        reason: crate::ConventionActionReason::OtherClue,
    };
    let evaluations = [
        symbolic_evaluation(&deductions, low_required),
        symbolic_evaluation(&deductions, high_admitted),
    ];

    assert_eq!(best_symbolic_index(&evaluations, None), Some(0));
}

#[test]
fn exact_solver_compiles_each_public_observation_once() {
    let state = FullState::new_standard(2, standard_deck()).unwrap();
    let view = state.view_for(PlayerId::new(0)).unwrap();
    let mut cache = ConventionAnalysisCache::default();

    cache
        .compile(view.clone(), SupportedConvention::None)
        .unwrap();
    cache.compile(view, SupportedConvention::None).unwrap();

    assert_eq!(cache.compilations, 1);
    assert_eq!(cache.entries.len(), 1);
}

#[test]
fn exact_solver_respects_observation_groups() {
    let mut state = FullState::new_standard(2, standard_deck()).unwrap();
    while state.deck_size() > 0 && !state.is_terminal() {
        let playable = state
            .hand(state.current_player())
            .unwrap()
            .iter()
            .find(|card| {
                let identity = state.card(**card).unwrap();
                identity.rank.number()
                    == u8::try_from(state.play_stacks()[identity.suit.index()].len()).unwrap() + 1
            });
        let action = playable.map_or_else(
            || {
                state
                    .legal_actions()
                    .into_iter()
                    .find(|action| matches!(action, Action::Discard(_)))
                    .unwrap_or_else(|| {
                        state
                            .legal_actions()
                            .into_iter()
                            .find(|action| matches!(action, Action::Clue { .. }))
                            .unwrap()
                    })
            },
            |card| Action::Play(*card),
        );
        state.apply(action).unwrap();
    }
    assert!(!state.is_terminal());
    let information =
        InformationSet::new(&state.view_for(state.current_player()).unwrap()).unwrap();
    let result = plan_move(
        &information,
        SupportedConvention::None,
        PlannerConfig {
            objective: PlanningObjective::ExpectedScore,
            exact_world_limit: 100_000,
            exact_node_limit: 1_000_000,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    assert_eq!(result.phase, PlannerPhase::Exact);
    assert!(result.world_count.is_exact());
    let best = result
        .root_actions
        .iter()
        .find(|evaluation| evaluation.action == result.best_action)
        .unwrap()
        .exact
        .unwrap();
    if result
        .root_actions
        .iter()
        .any(|evaluation| evaluation.exact.is_none())
    {
        let worlds = information
            .collect_worlds_after_count(
                &crate::BeliefConstraints::default(),
                usize::try_from(result.world_count.worlds()).unwrap(),
                &crate::AnalysisControl::default(),
            )
            .unwrap();
        assert_eq!(
            best,
            exact_value_upper_bound(&worlds),
            "unsearched roots require a proven global bound"
        );
    }
    let mut forced = SupportedConvention::None.analyze(information.deductions());
    forced.actions.truncate(1);
    let only_action = forced.actions[0].action;
    forced.preferred_action = Some(only_action);
    let single = plan_move_with_analysis(
        &information,
        SupportedConvention::None,
        &forced,
        PlannerConfig {
            exact_world_limit: 100_000,
            exact_node_limit: 1_000_000,
            ..PlannerConfig::default()
        },
    )
    .unwrap();
    assert_eq!(single.best_action, only_action);
    assert!(single.world_count.is_exact());
    assert_eq!(
        single.exact_nodes, 0,
        "a forced action needs no continuation search"
    );
    assert_eq!(single.phase, PlannerPhase::Symbolic);
}
