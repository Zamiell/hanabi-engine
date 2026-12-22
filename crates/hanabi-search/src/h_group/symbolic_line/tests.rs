use hanabi_core::{FullState, PlayerId, standard_deck};

use super::*;
use crate::{IdentitySet, SymbolicStopReason};

#[test]
fn reviewed_turn_thirty_compares_equal_elapsed_time() {
    let replay = crate::test_fixtures::p4v0s1_before_turn11();
    let state = replay.state_at_turn(29).unwrap();
    let source = state.view_for(state.current_player()).unwrap();
    let roots = [
        Action::Play(CardId::new(17)),
        Action::Clue {
            target: PlayerId::new(2),
            clue: Clue::Rank(hanabi_core::Rank::Four),
        },
    ];
    let mut values = Vec::new();
    for root in roots {
        let mut public = source.clone();
        for step in 0..4 {
            let (d, r) = PerspectiveProjector::new(&public, HGroupProfile::Max)
                .project(public.current_player, PerspectiveDepth::NestedRecipients)
                .unwrap();
            let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
            let action = if step == 0 {
                root
            } else if matches!(root, Action::Play(_)) && step >= 2 {
                Action::Discard(CardId::new(if step == 2 { 12 } else { 30 }))
            } else {
                select_h_group_action(&d, HGroupProfile::Max).unwrap()
            };
            public = apply_symbolic_action(&public, &d, &inferred, public.current_player, action)
                .unwrap()
                .0;
        }
        values.push(
            crate::h_group::frontier_value::evaluate(&source, &public, HGroupProfile::Max, root)
                .unwrap(),
        );
    }
    // User-reviewed counterfactuals, p4v0s1 turn 30: b5 / Save / discard /
    // discard versus 4s / r4 / Save / discard. No hidden draws are supplied.
    assert_eq!(values[0].score, values[1].score);
    assert!(values[1].playable_finesse_opportunities > values[0].playable_finesse_opportunities);
    assert!(values[1].development_preference(values[0], 1, 2));
    assert!(!values[0].development_preference(values[1], 2, 1));
    let analysis = crate::analyze_position(
        &source,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    assert_eq!(
        analysis.planner.best_action, roots[1],
        "{:#?}",
        analysis.planner
    );
    for root in roots {
        let result = analysis
            .planner
            .root_actions
            .iter()
            .find(|candidate| candidate.action == root)
            .unwrap();
        assert_eq!(result.symbolic_line.first_rotation.unwrap().actions, 4);
    }
}

#[test]
fn first_seed_projected_follow_up_preserves_the_reviewed_discharge() {
    let replay = crate::test_fixtures::p4v0s1_before_turn18();
    let state = replay.state_at_turn(33).unwrap();
    let source = state.view_for(PlayerId::new(1)).unwrap();
    let d = LogicalDeductions::new(source.clone()).unwrap();
    let inferred = super::super::decision::infer_h_group(&d, HGroupProfile::Max);
    let after = apply_symbolic_action(
        &source,
        &d,
        &inferred,
        source.current_player,
        Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Rank(hanabi_core::Rank::Four),
        },
    )
    .unwrap()
    .0;
    let (d, _) = PerspectiveProjector::new(&after, HGroupProfile::Max)
        .project(after.current_player, PerspectiveDepth::NestedRecipients)
        .unwrap();
    let yellow = super::super::interpretation::h_group_clue_candidates(&d, HGroupProfile::Max)
        .into_iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: PlayerId::new(0),
                    clue: Clue::Suit(hanabi_core::Suit::Yellow),
                }
        })
        .unwrap();
    let outcome =
        super::super::clue_outcome::scheduled_clue_outcome(d.view(), HGroupProfile::Max, &yellow)
            .unwrap();
    assert_eq!(
        outcome.clue_efficiency, 2,
        "the reviewed response obtains r4 and r5"
    );
    assert!(outcome.demonstrated_trash.contains(&CardId::new(29)));
    assert_eq!(
        yellow.checks().good_touch.verdict,
        crate::PrincipleVerdict::Exception
    );
    let mut unsupported = outcome.clone();
    unsupported.demonstrated_trash.clear();
    let validation = super::super::principle_validation::validate(
        &d,
        HGroupProfile::Max,
        &super::super::replay_h_group(&d, HGroupProfile::Max),
        &yellow,
        Some(&unsupported),
    );
    assert_eq!(
        validation.checks.good_touch.verdict,
        crate::PrincipleVerdict::Fail
    );
    let action = choose_follow_up(
        d.view(),
        &d,
        HGroupProfile::Max,
        &crate::AnalysisControl::default(),
        &[],
    )
    .unwrap();
    assert_eq!(
        action,
        Some(Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Suit(hanabi_core::Suit::Yellow),
        })
    );
}

#[test]
fn first_seed_projected_purple_five_keeps_its_direct_clue() {
    // Counterfactual from reviewed p4v0s1 turn 29, not a new optimal-move
    // oracle: playing r2 and then cluing r4 Prompts Donald's clued r3.
    // That Prompt must not also manufacture a Bluff on Cathy's p5.
    let replay = crate::test_fixtures::p4v0s1_before_turn18();
    let state = replay.state_at_turn(28).unwrap();
    let mut view = state.view_for(PlayerId::new(0)).unwrap();
    for action in [
        Action::Play(CardId::new(26)),
        Action::Clue {
            target: PlayerId::new(3),
            clue: Clue::Rank(hanabi_core::Rank::Four),
        },
        Action::Discard(CardId::new(18)),
        Action::Play(CardId::new(13)),
    ] {
        let (d, replay) = PerspectiveProjector::new(&view, HGroupProfile::Max)
            .project(view.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let inferred = infer_h_group_from_replay(&d, replay, HGroupProfile::Max);
        view = apply_symbolic_action(&view, &d, &inferred, view.current_player, action)
            .unwrap()
            .0;
    }
    let d = LogicalDeductions::new(view).unwrap();
    let action = Action::Clue {
        target: PlayerId::new(2),
        clue: Clue::Suit(hanabi_core::Suit::Purple),
    };
    let touched = [CardId::new(22)];
    let primary = super::super::prospective::ProspectiveClue::new(
        d.view(),
        HGroupProfile::Max,
        PlayerId::new(2),
        Clue::Suit(hanabi_core::Suit::Purple),
        &touched,
    )
    .primary_interpretation();
    let hazard = super::super::prospective::ProspectiveClue::new(
        d.view(),
        HGroupProfile::Max,
        PlayerId::new(2),
        Clue::Suit(hanabi_core::Suit::Purple),
        &touched,
    )
    .hazard(CardId::new(22), true);
    assert!(hazard.is_none());
    assert_eq!(
        primary.as_ref().unwrap().play_identities,
        IdentitySet::singleton(Card::new(
            hanabi_core::Suit::Purple,
            hanabi_core::Rank::Five
        ))
    );
    assert!(
        super::super::interpretation::h_group_clue_candidates(&d, HGroupProfile::Max)
            .iter()
            .any(|c| c.action == action),
        "primary={primary:#?}; hazard={hazard:#?}"
    );
}

#[test]
fn first_seed_projected_save_is_not_penalized_for_an_extra_unknown_turn() {
    // Real turn-23 alternative: the rank-2 line reaches Bob's turn 34
    // with Alice's critical y4 exposed. Do not treat a possible discard
    // later in the Save line as worse than a shorter unknown frontier.
    let replay = crate::test_fixtures::p4v0s1_before_turn18();
    let state = replay.state_at_turn(22).unwrap();
    let mut view = state.view_for(PlayerId::new(2)).unwrap();
    let actions = [
        Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Rank(hanabi_core::Rank::Two),
        },
        Action::Play(CardId::new(14)),
        Action::Play(CardId::new(21)),
        Action::Discard(CardId::new(5)),
        Action::Play(CardId::new(25)),
        Action::Play(CardId::new(12)),
        Action::Play(CardId::new(26)),
        Action::Discard(CardId::new(16)),
        Action::Clue {
            target: PlayerId::new(1),
            clue: Clue::Rank(hanabi_core::Rank::Five),
        },
        Action::Play(CardId::new(13)),
        Action::Discard(CardId::new(1)),
    ];
    for action in actions {
        let (d, replay) = PerspectiveProjector::new(&view, HGroupProfile::Max)
            .project(view.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let inferred = infer_h_group_from_replay(&d, replay, HGroupProfile::Max);
        view = apply_symbolic_action(&view, &d, &inferred, view.current_player, action)
            .unwrap()
            .0;
    }
    let (d, _) = PerspectiveProjector::new(&view, HGroupProfile::Max)
        .project(view.current_player, PerspectiveDepth::NestedRecipients)
        .unwrap();
    let selected = choose_follow_up(
        d.view(),
        &d,
        HGroupProfile::Max,
        &crate::AnalysisControl::default(),
        &[],
    )
    .unwrap();
    assert!(
        matches!(selected, Some(Action::Clue { target, .. }) if target == PlayerId::new(0)),
        "{selected:?}"
    );
}

#[test]
fn first_seed_turn_35_eliminates_discard_risk_without_an_exact_face() {
    let replay = crate::test_fixtures::p4v0s1_before_turn18();
    let state = replay.state_at_turn(34).unwrap();
    let view = state.view_for(PlayerId::new(2)).unwrap();
    let deductions = LogicalDeductions::new(view.clone()).unwrap();
    let inferred = super::super::decision::infer_h_group(&deductions, HGroupProfile::Max);
    let domain = super::super::chop_safety::discard_domain(
        &deductions,
        &inferred,
        HGroupProfile::Max,
        CardId::new(18),
    )
    .unwrap();
    assert!(domain.len() > 1);
    assert!(
        domain.iter().all(|identity| {
            !super::super::identity::is_eventually_useful(&view, identity)
                || view
                    .hands
                    .iter()
                    .flatten()
                    .any(|held| held.identity == Some(identity))
        }),
        "{domain:?}"
    );
    let plan = project_h_group_plan(
        &view,
        HGroupProfile::Max,
        Action::Discard(CardId::new(18)),
        1,
    );
    assert_eq!(plan.summarize().discards, 1);
    assert_eq!(plan.summarize().clues_gained, 1);
    let evidence = plan.into_evidence();
    assert_eq!(evidence.discard_branches.len(), domain.len());
    for branch in &evidence.discard_branches {
        assert!(domain.contains(branch.identity));
        assert_eq!(branch.continuation.resources.tokens, 2);
        assert_eq!(
            branch.continuation.steps[0].interpreted_identities,
            Some(domain)
        );
        assert_eq!(branch.continuation.frontier, PlanFrontier::Limit);
        assert_eq!(branch.continuation.checkpoints[0].actions, 1);
    }
    let (_, leaf) = project_leaf_projection(
        &view,
        HGroupProfile::Max,
        Action::Discard(CardId::new(18)),
        &crate::AnalysisControl::default(),
    )
    .unwrap();
    assert_eq!(leaf.discard_branches.len(), domain.len());
    for branch in &leaf.discard_branches {
        assert_eq!(branch.continuation.checkpoints[0].value.clues, 2);
        assert!(branch.continuation.steps.len() <= view.hands.len());
    }
    assert!(evidence.unresolved_discard.is_none());
    // An ordinary unknown card with genuinely useful possibilities is
    // not certified trash by the absence of an observed misplay/loss.
    assert!(
        safe_discard_domain(
            &view,
            observer_reading(&view, HGroupProfile::Max).as_ref(),
            HGroupProfile::Max,
            CardId::new(31)
        )
        .is_none()
    );
    // A hidden last-copy 5 has no BDR in the narrow sense, but is not
    // safe to discard. Never certify safety from the BDR boolean alone.
    let bob = state.view_for(PlayerId::new(1)).unwrap();
    assert!(
        safe_discard_domain(
            &bob,
            observer_reading(&bob, HGroupProfile::Max).as_ref(),
            HGroupProfile::Max,
            CardId::new(19)
        )
        .is_none()
    );
    assert!(
        view.hands[2]
            .iter()
            .find(|held| held.id == CardId::new(18))
            .unwrap()
            .identity
            .is_none()
    );
}

#[test]
fn reviewed_turn_eleven_distinguishes_blue_three_risk_from_yellow_trash() {
    // Human-reviewed p4v0s3 turn 11: 4s to Bob loses Donald's only
    // visible b3; the 3s Self-Bluff instead leaves Bob to discard y1.
    let replay = crate::test_fixtures::p4v0s3_before_turn1_purple();
    let state = replay.state_at_turn(10).unwrap();
    let source = state.view_for(state.current_player()).unwrap();
    assert_eq!(
        important_discard(&source, HGroupProfile::Max, CardId::new(17)),
        (
            None,
            Some(Card::new(hanabi_core::Suit::Blue, hanabi_core::Rank::Three))
        )
    );
    assert_eq!(
        important_discard(&source, HGroupProfile::Max, CardId::new(5)),
        (None, None)
    );
    // Bob's p4 has a replacement in Cathy's hidden hand, but Cathy cannot
    // use that simulator truth. Donald, who sees both copies, can.
    let donald = state.view_for(PlayerId::new(3)).unwrap();
    assert_eq!(
        important_discard(&donald, HGroupProfile::Max, CardId::new(16)),
        (None, None)
    );
}

#[test]
fn reviewed_fourth_replay_purple_allows_rank_three_self_bluff() {
    // Human-reviewed p4v0s3 turn 11: after Bob's purple clue, Cathy's
    // rank-3 clue to Donald is a Self-Bluff on Donald's newest card.
    let replay = crate::test_fixtures::p4v0s3_before_turn1_purple();
    let state = replay.state_at_turn(9).unwrap();
    let mut public = state.view_for(state.current_player()).unwrap();
    for clue in [
        Clue::Suit(hanabi_core::Suit::Purple),
        Clue::Rank(hanabi_core::Rank::Three),
    ] {
        let action = Action::Clue {
            target: PlayerId::new(3),
            clue,
        };
        let (d, r) = PerspectiveProjector::new(&public, HGroupProfile::Max)
            .project(public.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
        if matches!(clue, Clue::Rank(_)) {
            let analysis = crate::SupportedConvention::HGroup(HGroupProfile::Max).analyze(&d);
            assert!(
                analysis
                    .actions
                    .iter()
                    .any(|candidate| candidate.action == action)
            );
        }
        public = apply_symbolic_action(&public, &d, &inferred, public.current_player, action)
            .unwrap()
            .0;
    }
    let (d, _) = PerspectiveProjector::new(&public, HGroupProfile::Max)
        .project(public.current_player, PerspectiveDepth::NestedRecipients)
        .unwrap();
    assert_eq!(
        select_h_group_action(&d, HGroupProfile::Max),
        Some(Action::Play(CardId::new(19)))
    );
}

#[test]
fn reviewed_fourth_replay_turn_ten_projects_strategic_followups() {
    let replay = crate::test_fixtures::p4v0s3_before_turn1_purple();
    let state = replay.state_at_turn(9).unwrap();
    let source = state.view_for(state.current_player()).unwrap();
    for (target, suit) in [
        (3, hanabi_core::Suit::Purple),
        (2, hanabi_core::Suit::Green),
    ] {
        let plan = project_h_group_plan(
            &source,
            HGroupProfile::Max,
            Action::Clue {
                target: PlayerId::new(target),
                clue: Clue::Suit(suit),
            },
            4,
        );
        if suit == hanabi_core::Suit::Green {
            let mut counterfactual = replay.state_at_turn(9).unwrap();
            counterfactual
                .apply(Action::Clue {
                    target: PlayerId::new(2),
                    clue: Clue::Suit(hanabi_core::Suit::Green),
                })
                .unwrap();
            counterfactual
                .apply(Action::Clue {
                    target: PlayerId::new(3),
                    clue: Clue::Suit(hanabi_core::Suit::Purple),
                })
                .unwrap();
            let d =
                LogicalDeductions::new(counterfactual.view_for(PlayerId::new(3)).unwrap()).unwrap();
            assert_eq!(
                super::super::decision::infer_h_group(&d, HGroupProfile::Max)
                    .connection
                    .map(|connection| connection.card),
                Some(CardId::new(19))
            );
            assert_eq!(
                plan.into_evidence().steps[1].projected.action,
                Action::Clue {
                    target: PlayerId::new(3),
                    clue: Clue::Suit(hanabi_core::Suit::Purple)
                }
            );
        }
    }
}

#[test]
fn reviewed_purple_projection_does_not_invent_a_finesse_from_an_unseen_focus() {
    let replay = crate::test_fixtures::p4v0s3_before_turn1_purple();
    let state = replay.state_at_turn(9).unwrap();
    let source = state.view_for(state.current_player()).unwrap();
    let plan = project_h_group_plan(
        &source,
        HGroupProfile::Max,
        Action::Clue {
            target: PlayerId::new(3),
            clue: Clue::Suit(hanabi_core::Suit::Purple),
        },
        12,
    );
    assert_eq!(plan.into_evidence().maximum_strikes(), 0);
}

#[test]
fn reviewed_purple_line_keeps_the_draw_blank() {
    let replay = crate::test_fixtures::p4v0s3_before_turn1_purple();
    let state = replay.state_at_turn(9).unwrap();
    let root = Action::Clue {
        target: PlayerId::new(3),
        clue: Clue::Suit(hanabi_core::Suit::Purple),
    };
    // Branch from the reviewed position, not the fixture's later history.
    let source = state.view_for(state.current_player()).unwrap();
    let mut public = source.clone();
    for action in [root, Action::Play(CardId::new(8))] {
        let (d, r) = PerspectiveProjector::new(&public, HGroupProfile::Max)
            .project(public.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let notes = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
        public = apply_symbolic_action(&public, &d, &notes, public.current_player, action)
            .unwrap()
            .0;
    }
    let clue = Action::Clue {
        target: PlayerId::new(2),
        clue: Clue::Rank(hanabi_core::Rank::Two),
    };
    let touched = touched_cards(
        &public,
        PlayerId::new(2),
        Clue::Rank(hanabi_core::Rank::Two),
    )
    .unwrap();
    let after = ProspectiveTransition::symbolic_clue_by(
        &public,
        public.current_player,
        PlayerId::new(2),
        Clue::Rank(hanabi_core::Rank::Two),
        &touched,
    );
    for blank in public.hands[2]
        .iter()
        .filter(|card| card.identity.is_none())
    {
        assert!(!touched.contains(&blank.id));
        assert_eq!(
            after.hands[2]
                .iter()
                .find(|card| card.id == blank.id)
                .unwrap()
                .clues,
            blank.clues
        );
        if let hanabi_core::ObservedEvent::Clued {
            touched, untouched, ..
        } = &after.history.last().unwrap().event
        {
            assert!(!touched.contains(&blank.id));
            assert!(!untouched.contains(&blank.id));
        } else {
            panic!("expected clue event");
        }
    }
    let control = crate::AnalysisControl::default();
    let plan = continue_plan::<true>(
        &PlanContext::new(&public, HGroupProfile::Max, clue, 2, &control),
        public.clone(),
        Some(clue),
        ConditionalPlan::new(public.clue_tokens),
        false,
        BranchBudgets {
            reveal: 0,
            private: 32,
        },
    )
    .unwrap();
    let evidence = plan.into_evidence();
    assert_eq!(evidence.clue_branches, []);
    assert_eq!(evidence.steps[0].projected.action, clue);
    assert_eq!(
        evidence.steps[1].projected.action,
        Action::Play(CardId::new(20))
    );
}

#[test]
fn priority_projection_does_not_prove_absence_from_a_blank_hand() {
    // Reviewed p4v0s415 turn 19, projected from Cathy: her hidden r5
    // cannot be used as either present or absent in Bob's visible hands.
    let replay = crate::test_fixtures::p4v0s415();
    let state = replay.state_at_turn(18).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let (outcome, evidence) = project_h_group_projection(
        &view,
        HGroupProfile::Max,
        Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Suit(hanabi_core::Suit::Purple),
        },
        32,
        &crate::AnalysisControl::default(),
    )
    .unwrap();
    assert_eq!(outcome.strikes, 0, "{outcome:?}");
    assert!(matches!(
        outcome.stop_reason,
        SymbolicStopReason::UnknownInterpretation | SymbolicStopReason::UnknownIdentity
    ));
    // Priority may select a different preceding play. Test the forbidden
    // inference, not the old policy's exact three-action prefix.
    assert!(
        !evidence.steps.iter().any(|step| {
            step.turn == 21 && step.projected.action == Action::Play(CardId::new(25))
        }),
        "do not execute Bob's unsupported blind play: {evidence:#?}"
    );
    let mut public = ProspectiveTransition::clue_by(
        &view,
        view.current_player,
        PlayerId::new(0),
        Clue::Suit(hanabi_core::Suit::Purple),
        &[CardId::new(19), CardId::new(24)],
    );
    for (actor, card, identity) in [
        (
            3,
            17,
            Card::new(hanabi_core::Suit::Red, hanabi_core::Rank::Four),
        ),
        (
            0,
            19,
            Card::new(hanabi_core::Suit::Purple, hanabi_core::Rank::One),
        ),
    ] {
        public = ProspectiveTransition::successful_play(
            &public,
            PlayerId::new(actor),
            CardId::new(card),
            identity,
        );
    }
    let (deductions, state) = PerspectiveProjector::new(&public, HGroupProfile::Max)
        .project(public.current_player, PerspectiveDepth::NestedRecipients)
        .unwrap();
    let inferred = infer_h_group_from_replay(&deductions, state, HGroupProfile::Max);
    let play = Action::Play(CardId::new(25));
    assert!(has_unresolved_requirement(&public, &inferred, play));
    // Algorithmic domain boundary: if every blank excludes red, none can
    // redirect this r5 Priority interpretation. This is not a fixture edit.
    for card in public
        .hands
        .iter_mut()
        .flatten()
        .filter(|card| card.identity.is_none())
    {
        card.clues
            .add_negative_clue(Clue::Suit(hanabi_core::Suit::Red));
    }
    assert!(!has_unresolved_requirement(&public, &inferred, play));
}

#[test]
fn clue_givers_blank_hand_does_not_create_a_charm_branch() {
    let replay = crate::test_fixtures::p4v0s1_before_turn18();
    let state = replay.state_at_turn(0).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let target = PlayerId::new(2);
    let clue = Clue::Rank(hanabi_core::Rank::Four);
    let public = ProspectiveTransition::clue_by(
        &view,
        view.current_player,
        target,
        clue,
        &touched_cards(&view, target, clue).unwrap(),
    );
    let (d, r) = PerspectiveProjector::new(&public, HGroupProfile::Max)
        .project(public.current_player, PerspectiveDepth::NestedRecipients)
        .unwrap();
    let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
    let action = Action::Play(CardId::new(4));
    // September 10 clarification: the giver cannot supply an unknown
    // connector. No invented negative clue facts are needed to rule it out.
    assert!(!has_unresolved_requirement(&public, &inferred, action));
}

#[test]
fn reviewed_save_continues_through_the_next_policy_choice() {
    // p4v0s2 turn 8: test projection mechanics, not optimality of the Save.
    let replay = crate::test_fixtures::p4v0s2();
    let state = replay.state_at_turn(7).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let root = Action::Clue {
        target: PlayerId::new(2),
        clue: Clue::Rank(hanabi_core::Rank::Two),
    };
    let plan = project_h_group_plan(&view, HGroupProfile::Max, root, 32);
    assert!(plan.len() > 1, "must advance beyond the root clue");
    assert!(plan.len() <= 32);
}

#[test]
fn reusing_selected_perspectives_preserves_complete_projection_evidence() {
    // A reviewed replay branch, used only to compare implementations, not
    // to assert that the Save is strategically preferred.
    let replay = crate::test_fixtures::p4v0s2();
    let state = replay.state_at_turn(7).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let root = Action::Clue {
        target: PlayerId::new(2),
        clue: Clue::Rank(hanabi_core::Rank::Two),
    };
    for limit in [0, 1, 2, 16] {
        let control = crate::AnalysisControl::default();
        let original = project_h_group_plan_with_control::<false>(
            &view,
            HGroupProfile::Max,
            root,
            limit,
            &control,
        )
        .unwrap();
        let reused = project_h_group_plan_with_control::<true>(
            &view,
            HGroupProfile::Max,
            root,
            limit,
            &control,
        )
        .unwrap();
        assert_eq!(original, reused, "projection horizon {limit}");
    }
}

#[test]
fn unknown_root_identity_ends_the_line_at_a_symbolic_branch() {
    let state = FullState::new_standard(2, standard_deck()).unwrap();
    let view = state.view_for(PlayerId::new(0)).unwrap();
    let outcome = project_h_group_line(
        &view,
        HGroupProfile::Max,
        Action::Play(view.hands[0][0].id),
        32,
    );

    assert_eq!(outcome.actions, 0);
    assert_eq!(outcome.stop_reason, SymbolicStopReason::UnknownIdentity);
}

#[test]
fn symbolic_action_limit_has_a_distinct_stop_reason() {
    let state = FullState::new_standard(2, standard_deck()).unwrap();
    let view = state.view_for(PlayerId::new(0)).unwrap();
    let outcome = project_h_group_line(
        &view,
        HGroupProfile::Max,
        Action::Play(view.hands[0][0].id),
        0,
    );

    assert_eq!(outcome.actions, 0);
    assert_eq!(outcome.stop_reason, SymbolicStopReason::Limit);
}
