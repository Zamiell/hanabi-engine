use hanabi_core::{Clue, Suit};

use super::*;

#[test]
fn reviewed_turn_nineteen_counts_new_cards_not_old_connectors() {
    let replay = crate::test_fixtures::p4v0s1_before_turn27();
    let root = replay.state_at_turn(18).unwrap();
    let purple = Action::Clue {
        target: PlayerId::new(1),
        clue: Clue::Suit(Suit::Purple),
    };
    let mut alternative = root.clone();
    alternative.apply(purple).unwrap();
    let cases = [
        // User-reviewed turn 33: the blind p3 merely replaces Donald's
        // already secured p3; g4 is also already clued. Zero for one.
        (
            replay.state_at_turn(32).unwrap(),
            Action::Clue {
                target: PlayerId::new(2),
                clue: Clue::Suit(Suit::Green),
            },
            HGroupMoveKind::Bluff,
            0,
        ),
        (
            root.clone(),
            Action::Clue {
                target: PlayerId::new(0),
                clue: Clue::Rank(Rank::Four),
            },
            HGroupMoveKind::Bluff,
            2,
        ),
        (
            replay.state_at_turn(20).unwrap(),
            Action::Clue {
                target: PlayerId::new(3),
                clue: Clue::Suit(Suit::Purple),
            },
            HGroupMoveKind::Bluff,
            2,
        ),
        (root, purple, HGroupMoveKind::PlayClue, 2),
        (
            alternative,
            Action::Clue {
                target: PlayerId::new(1),
                clue: Clue::Suit(Suit::Green),
            },
            HGroupMoveKind::PlayClue,
            1,
        ),
    ];
    for (state, action, kind, efficiency) in cases {
        let source = state.view_for(state.current_player()).unwrap();
        let team = compiled_baseline_team(&source, HGroupProfile::Max);
        let baselines = (0..source.hands.len())
            .map(|player| {
                let observer = PlayerId::new(u8::try_from(player).unwrap());
                projected_line_state(&source, &team.projection(observer).unwrap())
            })
            .collect::<Vec<_>>();
        let outcome =
            clue_line_value(&source, HGroupProfile::Max, action, &baselines, Some(kind)).unwrap();
        assert_eq!(
            outcome.clue_efficiency, efficiency,
            "{action:?}: {outcome:?}"
        );
    }
}

#[test]
fn reviewed_red_finesse_adds_two_plays_not_one() {
    // User-reviewed p4v0s2 turn 5: red to Cathy secures r3 + r4;
    // red to Donald secures only r3. Older red-1 alternative slots
    // must not manufacture a separate red-4 promise.
    let replay = crate::test_fixtures::p4v0s2();
    let state = replay.state_at_turn(4).unwrap();
    let source = state.view_for(state.current_player()).unwrap();
    let team = compiled_baseline_team(&source, HGroupProfile::Max);
    let baselines = (0..4)
        .map(|player| {
            projected_line_state(&source, &team.projection(PlayerId::new(player)).unwrap())
        })
        .collect::<Vec<_>>();
    let outcomes = [2, 3].map(|target| {
        clue_line_value(
            &source,
            HGroupProfile::Max,
            Action::Clue {
                target: PlayerId::new(target),
                clue: Clue::Suit(Suit::Red),
            },
            &baselines,
            Some(HGroupMoveKind::PlayClue),
        )
        .unwrap()
    });
    let cards = outcomes.each_ref().map(|outcome| {
        outcome
            .public_actions
            .iter()
            .map(|action| action.card)
            .collect::<Vec<_>>()
    });
    assert_eq!(cards[0], vec![CardId::new(8), CardId::new(17)]);
    assert_eq!(cards[1], vec![CardId::new(17)]);
    assert_eq!(outcomes[0].convention_action_count, Some(2));
    assert_eq!(outcomes[0].clue_efficiency, 2);
    let deductions = LogicalDeductions::new(source).unwrap();
    let candidates =
        super::super::interpretation::h_group_clue_candidates(&deductions, HGroupProfile::Max)
            .into_iter()
            .map(super::super::candidate_pipeline::CompiledClueAction::proposal)
            .collect::<Vec<_>>();
    assert_eq!(
        candidates
            .iter()
            .max_by_key(|candidate| candidate.value.total())
            .unwrap()
            .action,
        Action::Clue {
            target: PlayerId::new(2),
            clue: Clue::Suit(Suit::Red)
        }
    );
}

#[test]
fn first_seed_delayed_red_five_protects_the_chop_before_its_deadline() {
    // Current reviewed fixture, turn 35: Donald's r4 will play before
    // Alice acts. A red clue gives Alice r5 to play, protecting y4 on chop.
    let replay = crate::test_fixtures::p4v0s1_before_turn34();
    let state = replay.state_at_turn(34).unwrap();
    let source = state.view_for(state.current_player()).unwrap();
    let team = compiled_baseline_team(&source, HGroupProfile::Max);
    let mut baselines = (0..4)
        .map(|player| {
            projected_line_state(&source, &team.projection(PlayerId::new(player)).unwrap())
        })
        .collect::<Vec<_>>();
    let value = clue_line_value(
        &source,
        HGroupProfile::Max,
        Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Suit(Suit::Red),
        },
        &baselines,
        Some(HGroupMoveKind::PlayClue),
    )
    .unwrap();
    let heights = std::array::from_fn(|suit| u8::try_from(source.play_stacks[suit].len()).unwrap());
    assert!(occupies_next_turn(
        &source,
        &baselines,
        &value,
        PlayerId::new(0),
        heights
    ));
    assert_eq!(
        secured_critical_chop_deadline_value(&source, &baselines, &value, heights, &[]),
        2
    );
    assert_eq!(bottom_deck_risk_protection(&source, &baselines, &value), 1);
    baselines[3].playable_now.clear();
    assert!(!occupies_next_turn(
        &source,
        &baselines,
        &value,
        PlayerId::new(0),
        heights
    ));
    assert_eq!(bottom_deck_risk_protection(&source, &baselines, &value), 0);
}

#[test]
fn reviewed_yellow_five_protection_is_independent_of_clue_label() {
    // User-reviewed p4v0s3 turn 5: both clues protect y5 #8, but
    // yellow gives Cathy the exact identity and its future play.
    let replay = crate::test_fixtures::p4v0s3_before_turn1_purple();
    let state = replay.state_at_turn(4).unwrap();
    let source = state.view_for(state.current_player()).unwrap();
    let team = compiled_baseline_team(&source, HGroupProfile::Max);
    let baselines = (0..4)
        .map(|player| {
            projected_line_state(&source, &team.projection(PlayerId::new(player)).unwrap())
        })
        .collect::<Vec<_>>();
    let outcomes = [Clue::Suit(Suit::Yellow), Clue::Rank(Rank::Five)].map(|clue| {
        clue_line_value(
            &source,
            HGroupProfile::Max,
            Action::Clue {
                target: PlayerId::new(2),
                clue,
            },
            &baselines,
            Some(HGroupMoveKind::PlayClue),
        )
        .unwrap()
    });
    assert_eq!(outcomes[0].protected_cards, vec![CardId::new(8)]);
    assert_eq!(outcomes[0].protected_cards, outcomes[1].protected_cards);
    assert_eq!(
        bottom_deck_risk_protection(&source, &baselines, &outcomes[0]),
        bottom_deck_risk_protection(&source, &baselines, &outcomes[1])
    );
    assert!(outcomes[0].strictly_improves_owner_knowledge(&outcomes[1]));
    assert!(!outcomes[1].strictly_improves_owner_knowledge(&outcomes[0]));
    // Invariant: losing a protected card cannot qualify as refinement.
    let mut loses_protection = outcomes[0].clone();
    loses_protection.protected_cards.clear();
    assert!(!loses_protection.strictly_improves_owner_knowledge(&outcomes[1]));
    let deductions = LogicalDeductions::new(source.clone()).unwrap();
    let available =
        super::super::interpretation::h_group_clue_candidates(&deductions, HGroupProfile::Max)
            .into_iter()
            .map(super::super::candidate_pipeline::CompiledClueAction::proposal)
            .collect::<Vec<_>>();
    let mut pair = [Clue::Suit(Suit::Yellow), Clue::Rank(Rank::Five)].map(|clue| {
        *available
            .iter()
            .find(|candidate| {
                candidate.action
                    == Action::Clue {
                        target: PlayerId::new(2),
                        clue,
                    }
            })
            .unwrap()
    });
    pair[0].value = super::super::candidate::ClueValue::new(383);
    pair[1].value = super::super::candidate::ClueValue::new(400);
    let mut with_third = pair.to_vec();
    let mut third = *available
        .iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: PlayerId::new(3),
                    clue: Clue::Rank(Rank::Two),
                }
        })
        .unwrap();
    third.value = super::super::candidate::ClueValue::new(400);
    with_third.push(third);
    apply_strategic_clue_values(&deductions, HGroupProfile::Max, &mut pair);
    apply_strategic_clue_values(&deductions, HGroupProfile::Max, &mut with_third);
    assert!(pair[0].score() > pair[1].score());
    assert!(with_third[0].score() > with_third[1].score());
    // Adding a protection option must not lower unrelated clues' scores
    // against actions outside this clue-only comparison (e.g. discard).
    assert_eq!(pair[0].score(), with_third[0].score());
    assert_eq!(pair[1].score(), with_third[1].score());
}

#[test]
fn reviewed_opening_preserves_the_three_bluff_before_a_draw() {
    // User-reviewed p4v0s1 turn 1: Bob's p1 position enables the 3
    // Bluff saving p3/r3. Blue plays b1 and draws over that position;
    // playing p1 first leaves both blue cards available for a later clue.
    let replay = crate::test_fixtures::p4v0s1_before_turn18();
    let state = replay.state_at_turn(0).unwrap();
    let mut source = state.view_for(state.current_player()).unwrap();
    let deductions = LogicalDeductions::new(source.clone()).unwrap();
    let candidates =
        super::super::interpretation::h_group_clue_candidates(&deductions, HGroupProfile::Max)
            .into_iter()
            .map(super::super::candidate_pipeline::CompiledClueAction::proposal)
            .collect::<Vec<_>>();
    let losses = positional_opportunity_losses(&source, HGroupProfile::Max, &candidates);
    let blue = candidates
        .iter()
        .position(|candidate| {
            candidate.action
                == Action::Clue {
                    target: PlayerId::new(1),
                    clue: Clue::Suit(Suit::Blue),
                }
        })
        .unwrap();
    let bluff = candidates
        .iter()
        .position(|candidate| {
            candidate.action
                == Action::Clue {
                    target: PlayerId::new(3),
                    clue: Clue::Rank(Rank::Three),
                }
        })
        .unwrap();
    assert!(losses[blue]);
    assert!(!losses[bluff]);
    let team = compiled_baseline_team(&source, HGroupProfile::Max);
    let baselines = (0..4)
        .map(|player| {
            projected_line_state(&source, &team.projection(PlayerId::new(player)).unwrap())
        })
        .collect::<Vec<_>>();
    let outcome = clue_line_value(
        &source,
        HGroupProfile::Max,
        candidates[bluff].action,
        &baselines,
        candidates[bluff].move_kind(),
    )
    .unwrap();
    assert_eq!(outcome.protected_cards.len(), 2);
    assert_eq!(
        bottom_deck_risk_protection(&source, &baselines, &outcome),
        2
    );
    // Algorithm-only counterfactual: without a draw, removing an older
    // card does not replace the first finesse position.
    source.deck_size = 0;
    assert!(
        positional_opportunity_losses(&source, HGroupProfile::Max, &candidates)
            .iter()
            .all(|loss| !loss)
    );
}

#[test]
fn reviewed_opening_does_not_merge_bluff_and_clandestine_alternatives() {
    // User-reviewed p4v0s2 turn 2: 3 Bluff is 2-for-1; the Reverse
    // Clandestine Finesse is 3-for-1. Neither invents extra purple plays.
    let replay = crate::test_fixtures::p4v0s2();
    let state = replay.state_at_turn(1).unwrap();
    let source = state.view_for(state.current_player()).unwrap();
    let team = compiled_baseline_team(&source, HGroupProfile::Max);
    let baselines = (0..4)
        .map(|player| {
            projected_line_state(&source, &team.projection(PlayerId::new(player)).unwrap())
        })
        .collect::<Vec<_>>();
    for (target, rank, count, allowed) in [
        (0, Rank::Three, 2, vec![CardId::new(11)]),
        (
            3,
            Rank::Two,
            3,
            vec![CardId::new(11), CardId::new(10), CardId::new(13)],
        ),
    ] {
        let outcome = clue_line_value(
            &source,
            HGroupProfile::Max,
            Action::Clue {
                target: PlayerId::new(target),
                clue: Clue::Rank(rank),
            },
            &baselines,
            Some(if rank == Rank::Three {
                HGroupMoveKind::Bluff
            } else {
                HGroupMoveKind::PlayClue
            }),
        )
        .unwrap();
        assert_eq!(outcome.convention_action_count, Some(count));
        let occupied = occupied_by_visible_connection(
            &source,
            &team.projection(source.observer).unwrap().replay,
        );
        assert!(
            occupied.contains(&PlayerId::new(3)),
            "Donald's green-1 obligation occupies him before either clue"
        );
        assert_eq!(
            secured_critical_chop_deadline_value(&source, &baselines, &outcome, [0; 5], &occupied),
            0,
            "neither clue has to rescue Donald's blue-5 chop on this turn"
        );
        assert_ne!(outcome.public_actions, []);
        for action in &outcome.public_actions {
            assert!(allowed.contains(&action.card), "{outcome:#?}");
            assert_eq!(
                action.identities,
                IdentitySet::singleton(source.identity(action.card).unwrap()),
                "{outcome:#?}"
            );
        }
    }
}

#[test]
fn reviewed_turn_ten_credits_direct_and_indirect_purple_three_protection() {
    // User-reviewed p4v0s9 turn 10: both alternatives protect Donald's
    // p3 (#17), although the rank-4 clue only physically touches Cathy.
    let replay = crate::test_fixtures::p4v0s9();
    let state = replay.state_at_turn(9).unwrap();
    let source = state.view_for(state.current_player()).unwrap();
    let team = compiled_baseline_team(&source, HGroupProfile::Max);
    let baselines = (0..4)
        .map(|player| {
            projected_line_state(&source, &team.projection(PlayerId::new(player)).unwrap())
        })
        .collect::<Vec<_>>();
    for action in [
        Action::Clue {
            target: PlayerId::new(2),
            clue: Clue::Rank(Rank::Four),
        },
        Action::Clue {
            target: PlayerId::new(3),
            clue: Clue::Suit(Suit::Purple),
        },
    ] {
        let outcome = clue_line_value(
            &source,
            HGroupProfile::Max,
            action,
            &baselines,
            Some(HGroupMoveKind::PlayClue),
        )
        .unwrap();
        assert!(
            outcome.protected_cards.contains(&CardId::new(17)),
            "{action:?}: {outcome:#?}"
        );
        assert!(!outcome.protected_cards.contains(&CardId::new(14)));
        assert!(!outcome.protected_cards.contains(&CardId::new(15)));
        assert_eq!(
            bottom_deck_risk_protection(&source, &baselines, &outcome),
            1,
            "{action:?}: {:?}",
            outcome
                .protected_cards
                .iter()
                .map(|card| (*card, source.identity(*card)))
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn reviewed_double_bluff_alternative_does_not_rescue_a_safe_red_two() {
    // Human-reviewed p4v0s1 turn 14: Cathy plays, rather than discards;
    // Alice or Bob has time to arrange the red-2 clue afterwards.
    let replay = crate::test_fixtures::p4v0s1_before_turn18();
    let state = replay.state_at_turn(13).unwrap();
    let source = state.view_for(state.current_player()).unwrap();
    let team = compiled_baseline_team(&source, HGroupProfile::Max);
    let baselines = (0..4)
        .map(|player| {
            projected_line_state(&source, &team.projection(PlayerId::new(player)).unwrap())
        })
        .collect::<Vec<_>>();
    let outcome = clue_line_value(
        &source,
        HGroupProfile::Max,
        Action::Clue {
            target: PlayerId::new(2),
            clue: Clue::Suit(Suit::Red),
        },
        &baselines,
        Some(HGroupMoveKind::PlayClue),
    )
    .unwrap();
    assert!(outcome.protected_cards.contains(&CardId::new(18)));
    assert_eq!(
        bottom_deck_risk_protection(&source, &baselines, &outcome),
        0
    );
}
