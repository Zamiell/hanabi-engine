use super::*;
use hanabi_core::{Clue, PlayerId, Suit};

fn reviewed_source() -> PlayerView {
    let replay = crate::test_fixtures::p4v0s9();
    replay
        .state_at_turn(6)
        .unwrap()
        .view_for(PlayerId::new(1))
        .unwrap()
}

#[test]
fn reviewed_coverage_probability_weights_physical_copies() {
    let source = reviewed_source();
    let d = LogicalDeductions::new(source).unwrap();
    let id = Card::new(Suit::Red, Rank::Three);
    let control = AnalysisControl::default();
    let literal = probability(&d, &BeliefConstraints::default(), &[], id, &control)
        .unwrap()
        .unwrap();
    assert_eq!(literal.covered * 11, literal.total * 3);
    let good_touch = probability(
        &d,
        &BeliefConstraints::default(),
        &[(CardId::new(4), CardId::new(5))],
        id,
        &control,
    )
    .unwrap()
    .unwrap();
    assert_eq!(good_touch.covered * 275, good_touch.total * 83);
    assert!(!good_touch.majority());
    assert!(
        !Coverage {
            covered: 1,
            total: 2
        }
        .majority()
    );
    assert!(
        Coverage {
            covered: 2,
            total: 3
        }
        .majority()
    );
}

#[test]
fn incomplete_coverage_is_not_a_majority_estimate() {
    let mut source = reviewed_source();
    for held in &mut source.hands[1] {
        held.clues = hanabi_core::ClueFacts::default();
    }
    let id = Card::new(Suit::Red, Rank::Three);
    let d = LogicalDeductions::new(source.clone()).unwrap();
    assert_eq!(
        probability(
            &d,
            &BeliefConstraints::default(),
            &[],
            id,
            &AnalysisControl::default()
        )
        .unwrap(),
        None
    );
    assert_eq!(
        probability(
            &d,
            &BeliefConstraints::default(),
            &[],
            id,
            &AnalysisControl::new(crate::CancellationToken::default(), None, 0)
        ),
        Err(AnalysisStopped::WorkLimit)
    );
    source.hands[0][0].identity = None;
    let d = LogicalDeductions::new(source).unwrap();
    assert_eq!(
        probability(
            &d,
            &BeliefConstraints::default(),
            &[],
            id,
            &AnalysisControl::default()
        )
        .unwrap(),
        None
    );
}

#[test]
fn reviewed_visible_coverage_applies_to_root_and_forecast() {
    // p4v0s9 turn7: Cathy sees Bob's touched r3. The reviewed conditional
    // policy says to play p1 in this covered world, as well as when Bob's
    // forecast gives that world a strict majority.
    let fixture = crate::test_fixtures::p4v0s9();
    let source = fixture
        .state_at_turn(6)
        .unwrap()
        .view_for(PlayerId::new(2))
        .unwrap();
    let result = crate::analyze_position(
        &source,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig {
            objective: crate::PlanningObjective::PerfectScore,
            ..crate::PlannerConfig::default()
        },
    )
    .unwrap();
    let play_action = Action::Play(CardId::new(10));
    assert_eq!(result.planner.best_action, play_action);
    let play = result
        .planner
        .root_actions
        .iter()
        .find(|c| c.action == play_action)
        .unwrap();
    let clue = result
        .planner
        .root_actions
        .iter()
        .find(|c| {
            c.action
                == Action::Clue {
                    target: PlayerId::new(0),
                    clue: Clue::Suit(Suit::Blue),
                }
        })
        .unwrap();
    assert!(result.planner.comparisons.iter().any(|c| c.reason
        == ComparisonReason::KnownCoverageScheduling
        && c.preferred == play_action));
    assert_eq!(play.projection.maximum_save_violations(), 0);
    assert_eq!(play.projection.maximum_bottom_deck_risks(), 0);
    let mut basis = None;
    let (known, _) =
        crate::diagnostics::capture_decisions(|| known_coverage(&source, play, clue, &mut basis));
    assert_eq!(
        known,
        Some(EndpointComparison::PreferLeft(
            ComparisonReason::KnownCoverageScheduling
        ))
    );
    assert_eq!(basis.unwrap().horizon, 8);
    assert_eq!(
        known_coverage(&source, clue, play, &mut None),
        Some(EndpointComparison::PreferRight(
            ComparisonReason::KnownCoverageScheduling
        ))
    );
    let d = LogicalDeductions::new(source.clone()).unwrap();
    assert_eq!(
        crate::h_group::choose_follow_up(
            &source,
            &d,
            HGroupProfile::Max,
            &AnalysisControl::default(),
            &[],
        )
        .unwrap(),
        Some(play_action)
    );
    for control in 0..4 {
        let mut masked = source.clone();
        match control {
            0 => masked.hands[1][1].identity = None,
            1 => masked.hands[1][1].clues = hanabi_core::ClueFacts::default(),
            2 => masked.hands[2][0].identity = Some(Card::new(Suit::Blue, Rank::Three)),
            _ => {
                masked.hands[3]
                    .iter_mut()
                    .find(|c| c.id == CardId::new(15))
                    .unwrap()
                    .identity = Some(Card::new(Suit::Blue, Rank::Five));
            }
        }
        assert_eq!(
            known_coverage(&masked, play, clue, &mut None),
            None,
            "control {control}"
        );
    }
    let mut unsafe_play = play.clone();
    unsafe_play.projection.steps[5]
        .consequences
        .bottom_deck_risk = Some(Card::new(Suit::Red, Rank::Three));
    assert_eq!(known_coverage(&source, &unsafe_play, clue, &mut None), None);
    unsafe_play = play.clone();
    unsafe_play.projection.steps[0].consequences.strikes = 1;
    assert_eq!(known_coverage(&source, &unsafe_play, clue, &mut None), None);
    unsafe_play = play.clone();
    unsafe_play.projection.checkpoints.clear();
    assert_eq!(known_coverage(&source, &unsafe_play, clue, &mut None), None);
}

fn refined_source(restricted: bool, exclude_draw: bool, known: bool) -> PlayerView {
    let mut source = reviewed_source();
    if restricted {
        for held in &mut source.hands[1][..2] {
            held.clues.add_negative_clue(Clue::Suit(Suit::Blue));
            held.clues.add_negative_clue(Clue::Suit(Suit::Purple));
        }
    }
    if exclude_draw {
        source.hands[1][3]
            .clues
            .add_negative_clue(Clue::Rank(Rank::Three));
    }
    if known {
        source.hands[1][1]
            .clues
            .add_positive_clue(Clue::Suit(Suit::Red));
    }
    source
}

#[test]
fn reviewed_majority_changes_forecast_without_revealing_cards() {
    // Hypothetical information refinements of the reviewed turn-6 position,
    // not invented game histories or new convention authorities.
    for (restricted, exclude_draw, known, wants_play) in [
        (false, false, false, false),
        (true, false, false, true),
        (true, true, false, false),
        (true, false, true, true),
    ] {
        let source = refined_source(restricted, exclude_draw, known);
        let mass = probability(
            &LogicalDeductions::new(source.clone()).unwrap(),
            &BeliefConstraints::default(),
            &[(CardId::new(4), CardId::new(5))],
            Card::new(Suit::Red, Rank::Three),
            &AnalysisControl::default(),
        )
        .unwrap()
        .unwrap();
        let (numerator, denominator) = if known {
            (1, 1)
        } else if !restricted {
            (83, 275)
        } else if exclude_draw {
            (1, 2)
        } else {
            (17, 33)
        };
        assert_eq!(mass.covered * denominator, mass.total * numerator);
        let before = source.clone();
        let mut actor = source.clone();
        actor.observer = PlayerId::new(2);
        if known {
            actor.hands[1][1].identity = Some(Card::new(Suit::Red, Rank::Three));
        }
        for held in &mut actor.hands[2] {
            held.identity = None;
        }
        let d = LogicalDeductions::new(actor).unwrap();
        let (action, decisions) = crate::diagnostics::capture_decisions(|| {
            crate::h_group::choose_follow_up(
                &source,
                &d,
                HGroupProfile::Max,
                &AnalysisControl::default(),
                &[],
            )
            .unwrap()
        });
        assert_eq!(
            action,
            Some(if wants_play {
                Action::Play(CardId::new(10))
            } else {
                Action::Clue {
                    target: PlayerId::new(0),
                    clue: Clue::Suit(Suit::Blue),
                }
            }),
            "restricted={restricted}, exclude_draw={exclude_draw}"
        );
        assert_eq!(source, before);
        assert!(source.hands[1].iter().all(|c| c.identity.is_none()));
        // Once Cathy is known to see the replacement, playing wins on the
        // ordinary line comparison. Only the uncertain case needs the
        // majority rule, so only it records one.
        if wants_play && !known {
            let decision = decisions
                .iter()
                .find(|d| {
                    d.comparisons
                        .iter()
                        .any(|c| c.reason == ComparisonReason::MajorityCoverage)
                })
                .unwrap();
            let comparison = decision
                .comparisons
                .iter()
                .find(|c| c.reason == ComparisonReason::MajorityCoverage)
                .unwrap();
            let (_, covered, total) = comparison
                .basis
                .as_ref()
                .unwrap()
                .coverage_probability
                .unwrap();
            assert_eq!(covered * denominator, total * numerator);
            assert_safety_controls(&source, &d, decision);
        }
    }
}
fn mark_critical(evidence: &mut crate::ProjectionEvidence) -> bool {
    if let Some(step) = evidence
        .steps
        .iter_mut()
        .find(|s| s.consequences.save_principle_violation.is_some())
    {
        step.consequences.save_principle_violation =
            Some(crate::SavePrincipleViolation::CriticalCard);
        return true;
    }
    evidence
        .private_branches
        .iter_mut()
        .any(|b| mark_critical(&mut b.continuation))
}

fn assert_safety_controls(
    source: &PlayerView,
    d: &LogicalDeductions,
    decision: &crate::ProjectedDecision,
) {
    let play = decision
        .candidates
        .iter()
        .find(|c| c.action == Action::Play(CardId::new(10)))
        .unwrap();
    // The majority choice must not relabel a conditional discard safe.
    // The same loss assertion now traverses conditional continuations:
    // their losses must not be fabricated in the shared public prefix.
    assert!(play.projection.maximum_save_violations() > 0);
    let clue_index = decision.candidates.iter().position(|c| matches!(c.action, Action::Clue { target, clue: Clue::Suit(Suit::Blue) } if target == PlayerId::new(0))).unwrap();
    let clue = &decision.candidates[clue_index];
    let mut connected = source.clone();
    connected.hands[2][1].identity = Some(Card::new(Suit::Blue, Rank::Three));
    assert!(!eligible(
        &connected,
        play,
        &play.projection,
        clue,
        PlayerId::new(0)
    ));
    assert!(covered_policy_case(&connected, play, clue, PlayerId::new(0)).is_none());
    let mut refund = source.clone();
    refund.hands[3]
        .iter_mut()
        .find(|card| card.id == CardId::new(15))
        .unwrap()
        .identity = Some(Card::new(Suit::Blue, Rank::Five));
    assert!(!eligible(
        &refund,
        play,
        &play.projection,
        clue,
        PlayerId::new(0)
    ));
    assert!(covered_policy_case(&refund, play, clue, PlayerId::new(0)).is_none());
    let mut unsafe_play = play.clone();
    unsafe_play.projection.steps[0].consequences.strikes = 1;
    assert!(!eligible(
        source,
        &unsafe_play,
        &unsafe_play.projection,
        clue,
        PlayerId::new(0)
    ));
    assert!(covered_policy_case(source, &unsafe_play, clue, PlayerId::new(0)).is_none());
    let mut critical = decision.candidates.clone();
    let modified = critical
        .iter_mut()
        .find(|c| c.action == play.action)
        .unwrap();
    assert!(mark_critical(&mut modified.projection));
    assert!(
        choose(
            source,
            d.view(),
            HGroupProfile::Max,
            &critical,
            clue_index,
            &mut Vec::new(),
            &AnalysisControl::default()
        )
        .unwrap()
        .is_none()
    );
}
