use hanabi_core::CardId;

use super::*;

#[test]
fn unknown_discard_risk_is_not_a_loss_beyond_the_shared_horizon() {
    let mut unknown = ConditionalPlan::new(2);
    assert_eq!(unknown.evidence.forecast_discard_risk(), None);
    unknown.record_unresolved_discard(CardId::new(5), false, false, false);
    assert_eq!(unknown.evidence.forecast_discard_risk(), None);
    unknown.record_unresolved_discard(CardId::new(5), false, false, true);
    assert_eq!(unknown.evidence.forecast_discard_risk(), Some(0));
    let mut plan = ConditionalPlan::new(2);
    plan.push(
        0,
        ProjectedAction {
            actor: PlayerId::new(0),
            action: Action::Discard(CardId::new(4)),
        },
        ProjectedConsequences {
            bottom_deck_risk: Some(Card::new(hanabi_core::Suit::Blue, hanabi_core::Rank::Three)),
            ..Default::default()
        },
    );
    plan.record_unresolved_discard(CardId::new(5), true, true, false);
    let evidence = plan.into_evidence();
    assert_eq!(evidence.risk_horizon(), 2);
    let mut speculative = evidence.clone();
    speculative
        .unresolved_discard
        .as_mut()
        .unwrap()
        .required_protection = false;
    assert_eq!(speculative.risk_horizon(), 1);
    assert_eq!(speculative.forecast_discard_risk(), None);
    speculative
        .unresolved_discard
        .as_mut()
        .unwrap()
        .strategically_selected = true;
    assert_eq!(speculative.risk_horizon(), 2);
    assert_eq!(speculative.comparable_bottom_deck_risks_at(2, false), 1);
    assert_eq!(speculative.comparable_bottom_deck_risks_at(2, true), 2);
    assert_eq!(evidence.comparable_bottom_deck_risks_at(2, false), 2);
    let mut immediate = speculative.clone();
    immediate.steps.clear();
    assert_eq!(immediate.comparable_bottom_deck_risks_at(1, false), 1);
    assert_eq!(evidence.maximum_bottom_deck_risks(), 1);
    assert_eq!(evidence.recorded_bottom_deck_risks_at(0), 0);
    assert_eq!(evidence.recorded_bottom_deck_risks_at(2), 1);
    assert_eq!(evidence.forecast_discard_risk(), Some(2));
    assert_eq!(
        evidence.bottom_deck_risks_at(0),
        0,
        "tail risk is retained but not charged before the comparison horizon"
    );
    assert_eq!(
        evidence.bottom_deck_risks_at(1),
        1,
        "the next unknown discard is outside a one-action prefix"
    );
    assert_eq!(
        evidence.bottom_deck_risks_at(2),
        2,
        "unknown next discard is a possible hazard only when reached"
    );
    let mut prefix = ConditionalPlan::new(2);
    prefix.add_clue_branch(
        0,
        vec![CardId::new(4)],
        ConditionalPlan {
            evidence,
            ..Default::default()
        },
    );
    prefix.add_clue_branch(0, vec![CardId::new(5)], ConditionalPlan::new(2));
    let evidence = prefix.into_evidence();
    assert_eq!(
        evidence.bottom_deck_risks_at(2),
        2,
        "mutually exclusive branches use a maximum, not a sum"
    );
    assert_eq!(
        evidence.forecast_discard_risk(),
        None,
        "a hypothetical clue outcome is not an unbranched forecast loss"
    );
}

#[test]
fn shared_checkpoints_retain_conditional_tail_risk() {
    let mut prefix = ConditionalPlan::new(2);
    prefix.push(
        0,
        ProjectedAction {
            actor: PlayerId::new(0),
            action: Action::Clue {
                target: PlayerId::new(1),
                clue: hanabi_core::Clue::Rank(hanabi_core::Rank::Two),
            },
        },
        ProjectedConsequences {
            clues_spent: 1,
            ..Default::default()
        },
    );
    prefix.record_checkpoint(Some(crate::ProjectedPositionValue::default()));
    let safe = prefix.clone();
    let mut risky = prefix.clone();
    risky.push(
        1,
        ProjectedAction {
            actor: PlayerId::new(1),
            action: Action::Play(CardId::new(4)),
        },
        ProjectedConsequences {
            strikes: 1,
            save_principle_violation: Some(SavePrincipleViolation::UniqueDelayedPlayable),
            ..Default::default()
        },
    );
    risky.record_checkpoint(Some(crate::ProjectedPositionValue::default()));
    prefix.add_clue_branch(0, vec![CardId::new(4)], safe);
    prefix.add_clue_branch(0, vec![CardId::new(4), CardId::new(5)], risky);
    let evidence = prefix.into_evidence();
    assert_eq!(evidence.common_horizon(), 1);
    assert_eq!(evidence.checkpoints_at(1).len(), 2);
    assert_eq!(evidence.clue_cost_at(1), Some((1, 1)));
    assert_eq!(evidence.clue_cost_at(2), None);
    assert_eq!(evidence.maximum_strikes(), 1);
    let mut prefix_strike = evidence.clone();
    prefix_strike.steps[0].consequences.strikes = 2;
    assert_eq!(prefix_strike.maximum_strikes(), 2);
    assert_eq!(evidence.maximum_save_violations(), 1);
    assert_eq!(evidence.save_violations_at(1), 0);
    assert_eq!(evidence.save_violations_at(2), 1);
    assert_eq!(evidence.critical_losses_at(2), 0);
    let mut critical = evidence.clone();
    critical.clue_branches[1].continuation.steps[1]
        .consequences
        .save_principle_violation = Some(SavePrincipleViolation::CriticalCard);
    assert_eq!(critical.critical_losses_at(1), 0);
    assert_eq!(critical.critical_losses_at(2), 1);
}

#[test]
fn resource_schedules_require_prefix_funding_and_cap_refunds() {
    let mut unfunded = ResourceSchedule::new(0);
    assert!(!unfunded.apply(4, 1, 1));
    assert!(!unfunded.apply(5, 0, 1));
    assert_eq!(unfunded.unfunded_turn, Some(4));
    assert_eq!(unfunded.transitions, []);
    let mut funded = ResourceSchedule::new(MAX_CLUE_TOKENS);
    assert!(funded.apply(4, 0, 1));
    assert_eq!(funded.tokens, MAX_CLUE_TOKENS);
    assert!(funded.apply(5, 1, 0));
    assert_eq!(funded.tokens, MAX_CLUE_TOKENS - 1);
    assert!(ResourceSchedule::discard_then_clue(MAX_CLUE_TOKENS, 4).is_none());
    assert_eq!(ResourceSchedule::discard_then_clue(0, 4).unwrap().tokens, 0);
    assert!(!ResourceSchedule::funds_final_fives(0, 2, 1));
    assert!(ResourceSchedule::funds_final_fives(1, 2, 2));
}

#[test]
fn future_refund_requires_an_uninterrupted_play_in_every_branch() {
    let mut plan = ConditionalPlan::new(0);
    plan.push(
        0,
        ProjectedAction {
            actor: PlayerId::new(0),
            action: Action::Play(CardId::new(0)),
        },
        ProjectedConsequences {
            clues_gained: 1,
            score_gain: 1,
            ..Default::default()
        },
    );
    let evidence = plan.clone().into_evidence();
    assert_eq!(evidence.play_refunds_after(0), 1);
    assert_eq!(evidence.play_refunds_after(1), 0);
    let mut discard = evidence.clone();
    discard.steps[0].projected.action = Action::Discard(CardId::new(0));
    assert_eq!(discard.play_refunds_after(0), 0);
    let mut strike = evidence;
    strike.steps[0].consequences.strikes = 1;
    assert_eq!(strike.play_refunds_after(0), 0);
    let mut branches = ConditionalPlan::new(0);
    branches.add_clue_branch(0, vec![CardId::new(0)], plan);
    branches.add_clue_branch(0, vec![CardId::new(1)], ConditionalPlan::new(0));
    assert_eq!(branches.into_evidence().play_refunds_after(0), 0);
}

#[test]
fn incompatible_alternatives_do_not_accumulate_guaranteed_progress() {
    let mut plan = ConditionalPlan::new(1);
    plan.assess(Some(crate::ProjectedPositionValue::default()));
    for suit in [hanabi_core::Suit::Red, hanabi_core::Suit::Blue] {
        plan.add_alternative(ConditionalAlternative {
            after_step: 0,
            condition: HiddenCardCondition {
                observer: PlayerId::new(0),
                owner: PlayerId::new(0),
                card: CardId::new(1),
                identity: Card::new(suit, hanabi_core::Rank::Two),
            },
            follow_up: PlanStep {
                interpreted_identities: None,
                turn: 1,
                projected: ProjectedAction {
                    actor: PlayerId::new(1),
                    action: Action::Clue {
                        target: PlayerId::new(0),
                        clue: hanabi_core::Clue::Suit(suit),
                    },
                },
                depends_on: None,
                consequences: ProjectedConsequences {
                    clues_spent: 1,
                    ..Default::default()
                },
            },
            latest_turn: 1,
            resources: ResourceSchedule::new(1),
        });
    }
    plan.push(
        0,
        ProjectedAction {
            actor: PlayerId::new(0),
            action: Action::Play(CardId::new(2)),
        },
        ProjectedConsequences {
            score_gain: 1,
            ..Default::default()
        },
    );
    let summary = plan.summarize();
    assert_eq!(summary.actions, 1);
    assert_eq!(summary.score_gain, 1);
    assert_eq!(summary.clues_spent, 0);
    assert_eq!(summary.position_value.unwrap().conditional_successors, 1);
    assert_eq!(plan.evidence.resources.tokens, 1);
    assert!(
        plan.evidence
            .alternatives
            .iter()
            .all(|branch| branch.follow_up.depends_on == Some(0))
    );
}

#[test]
fn projected_steps_record_dependencies_and_summarize_consequences() {
    let mut plan = ConditionalPlan::default();
    plan.push(
        0,
        ProjectedAction {
            actor: PlayerId::new(0),
            action: Action::Play(CardId::new(1)),
        },
        ProjectedConsequences {
            score_gain: 1,
            ..ProjectedConsequences::default()
        },
    );
    plan.push(
        1,
        ProjectedAction {
            actor: PlayerId::new(1),
            action: Action::Discard(CardId::new(5)),
        },
        ProjectedConsequences {
            discards: 1,
            clues_gained: 1,
            ..ProjectedConsequences::default()
        },
    );
    plan.stop_at(PlanFrontier::IdentityBranch);

    assert_eq!(plan.evidence.steps[0].depends_on, None);
    assert_eq!(plan.evidence.steps[1].depends_on, Some(0));
    assert_eq!(
        plan.summarize(),
        SymbolicLineOutcome {
            actions: 2,
            score_gain: 1,
            discards: 1,
            clues_gained: 1,
            stop_reason: SymbolicStopReason::UnknownIdentity,
            ..SymbolicLineOutcome::default()
        }
    );
}

#[test]
fn worlds_agree_unless_a_card_has_two_identities() {
    use hanabi_core::{Rank, Suit};
    let red = Card::new(Suit::Red, Rank::Four);
    let green = Card::new(Suit::Green, Rank::Four);
    let (a, b) = (CardId::new(3), CardId::new(7));
    assert!(worlds_agree(&[], &[(a, red)]));
    assert!(worlds_agree(&[(a, red)], &[(a, red), (b, green)]));
    assert!(worlds_agree(&[(a, red)], &[(b, green)]));
    assert!(!worlds_agree(&[(a, red)], &[(a, green)]));
}
