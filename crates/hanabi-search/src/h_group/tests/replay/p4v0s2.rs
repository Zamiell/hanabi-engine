use hanabi_core::{Card, CardId, Clue, Rank, Suit};

use super::*;
use crate::{
    ConventionRejectionReason, HGroupProfile, IdentitySet, LogicalDeductions,
    h_group::{
        candidate::CluePurpose,
        decision::{
            analyze_h_group_convention, infer_h_group, infer_h_group_from_replay,
            ordered_h_group_actions, select_h_group_action,
        },
        interpretation::{convention_card_inferences, h_group_clue_candidates},
        model::{HGroupClueKind, PerspectiveDepth},
        move_kind::HGroupMoveKind,
        perspective::{PerspectiveProjector, ProspectiveTransition},
        prospective::{ProspectiveClue, projected_h_group_replay, prospective_clue_view},
    },
};

#[test]
fn reviewed_rank_two_opening_queues_purple_before_an_early_five_save() {
    fn check(evidence: &crate::h_group::plan::ProjectionEvidence, expected: &[Action]) -> usize {
        let actions = evidence
            .steps
            .iter()
            .map(|step| step.projected.action)
            .collect::<Vec<_>>();
        assert_eq!(actions, expected[..actions.len()], "{evidence:#?}");
        assert!(
            evidence
                .steps
                .iter()
                .all(|step| step.consequences.strikes == 0)
        );
        evidence
            .clue_branches
            .iter()
            .map(|branch| check(&branch.continuation, expected))
            .max()
            .unwrap_or(0)
            .max(actions.len())
    }
    // User-reviewed p4v0s2 turn 2 line, projected from Bob's information.
    // Unknown draws and Bob's hand must not be filled from simulator truth.
    let state = position(p4v0s2(), 2);
    let view = view_at(&state, BOB);
    let root = Action::Clue {
        target: DONALD,
        clue: Clue::Rank(Rank::Two),
    };
    let (_, evidence) = crate::h_group::symbolic_line::project_h_group_projection(
        &view,
        HGroupProfile::Max,
        root,
        14,
        &crate::AnalysisControl::default(),
    )
    .unwrap();
    let expected = [
        root,
        Action::Play(CardId::new(11)), // p1
        Action::Play(CardId::new(15)), // g1
        Action::Clue {
            target: CATHY,
            clue: Clue::Suit(Suit::Purple),
        },
        Action::Play(CardId::new(7)),  // g2
        Action::Play(CardId::new(10)), // r1
        Action::Clue {
            target: ALICE,
            clue: Clue::Suit(Suit::Blue),
        },
        Action::Play(CardId::new(1)), // b1
        Action::Clue {
            target: ALICE,
            clue: Clue::Suit(Suit::Purple),
        },
        Action::Play(CardId::new(9)),  // p2
        Action::Play(CardId::new(13)), // r2
        Action::Play(CardId::new(0)),  // p3
        Action::Clue {
            target: DONALD,
            clue: Clue::Rank(Rank::Five),
        },
        Action::Discard(CardId::new(8)), // r4, turn 15 (not turn 11)
    ];
    assert_eq!(
        check(&evidence, &expected),
        expected.len(),
        "must actually reach the reviewed discard"
    );
}

#[test]
fn reviewed_yellow_play_is_not_a_redundant_invisible_alternative() {
    let state = position(p4v0s2(), 8);
    let view = actor_view(&state);
    // User-reviewed p4v0s2 turn 8: y1 is new information even though Bob
    // already has g2 to play; loading the hand is strategy, not illegality.
    let d = LogicalDeductions::new(view).unwrap();
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let yellow = candidates
        .iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: BOB,
                    clue: Clue::Suit(Suit::Yellow),
                }
        })
        .unwrap();
    assert!(yellow.immediate_play());
    assert_eq!(yellow.move_kind(), Some(HGroupMoveKind::PlayClue));
    let blue = candidates
        .iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: ALICE,
                    clue: Clue::Suit(Suit::Blue),
                }
        })
        .unwrap();
    assert!(
        yellow.score() < blue.score(),
        "give idle Alice an action rather than loading Bob"
    );
}

/// p4v0s2 #8: Donald's slot 1 is promised as red 3, with his unclued slot 2 as
/// the next Layered Finesse candidate. Slot 2 could be purple 3, but that is no
/// Good Touch promise, so the fixture's purple to Alice's purple 3 is allowed.
/// <https://hanabi.github.io/level-5/#the-layered-finesse>
#[test]
fn a_later_layer_is_not_a_good_touch_promise() {
    let d = actor_deductions(&position(p4v0s2(), 8));
    let replay = replay_h_group(&d, HGroupProfile::Max);
    let layered = replay
        .pending_connections
        .iter()
        .find(|connection| connection.actor == DONALD)
        .unwrap();
    let (first, second) = (layered.cards[0], layered.cards[1]);
    let purple_three = Card::new(Suit::Purple, Rank::Three);
    assert!(
        convention_card_inferences(&d, &replay)
            .iter()
            .any(|note| note.card == second && note.identities.contains(purple_three))
    );
    let promptable = replay.promptable();
    assert!(promptable.contains(&first) && !promptable.contains(&second));

    let purple = replay_action_at_turn(p4v0s2(), 7);
    assert!(
        h_group_clue_candidates(&d, HGroupProfile::Max)
            .iter()
            .any(|candidate| candidate.action == purple)
    );
}

/// User-reviewed p4v0s2 turn 8: Cathy supplies b2 behind a playable r1
/// layer. Alice needs only b1 + b3, so 4s to Bob cannot be a 4 Charm.
/// <https://hanabi.github.io/level-23/#the-4-charm>
#[test]
fn four_charm_counts_blind_plays_in_the_reactors_hand() {
    let fixture = p4v0s2();
    let state = position(fixture, 8);
    for observer in [ALICE, DONALD] {
        let view = state.view_for(observer).unwrap();
        let explicit = view
            .hands
            .iter()
            .flatten()
            .filter(|card| was_clued_before(&view, view.turn, card.id))
            .map(|card| card.id)
            .collect();
        assert_eq!(
            crate::h_group::recognition::unassigned_finesse_ranks(
                &view,
                DONALD,
                ALICE,
                Card::new(Suit::Blue, Rank::Four),
                std::array::from_fn(|suit| u8::try_from(view.play_stacks[suit].len()).unwrap()),
                &explicit,
                view.turn,
            ),
            2
        );
    }
    let deductions = actor_deductions(&state);
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    for clue in [Clue::Rank(Rank::Four), Clue::Suit(Suit::Blue)] {
        let action = Action::Clue { target: BOB, clue };
        assert!(
            !candidates
                .iter()
                .any(|candidate| candidate.action == action)
        );
        let mut after = state.clone();
        after.apply(action).unwrap();
        let d = deductions_for(&after, ALICE);
        let replay = replay_h_group(&d, HGroupProfile::Max);
        assert!(
            !replay
                .signals
                .iter()
                .any(|signal| signal.turn == 7 && signal.kind == HGroupMoveKind::Charm)
        );
    }
}

#[test]
fn two_new_duplicate_fours_still_violate_good_touch() {
    let fixture = p4v0s2();
    let state = position(fixture, 39);
    let deductions = actor_deductions(&state);
    let rank_four = Action::Clue {
        target: ALICE,
        clue: Clue::Rank(Rank::Four),
    };

    assert!(
        !h_group_clue_candidates(&deductions, HGroupProfile::Max)
            .iter()
            .any(|candidate| candidate.action == rank_four),
        "two newly touched copies would both look like future plays, so accounting for every physical copy does not excuse Good Touch",
    );
}

#[test]
fn move_thirty_two_resolves_the_demonstrated_bluff() {
    let fixture = p4v0s2();
    let state = position(fixture, 32);
    let deductions = actor_deductions(&state);
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);

    assert!(
        !inferred.playable_now.contains(&CardId::new(33)),
        "Bob's purple-5 play demonstrates Alice's Bluff and cancels the competing yellow-2 Finesse: {inferred:#?}",
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Discard(CardId::new(14))),
    );
}

#[test]
fn green_four_counterfactual_prefers_rank_four_to_bob() {
    let mut fixture = p4v0s2().clone();
    // Preserve the deck multiset while making Alice's ambiguous rank-4 card
    // green rather than yellow.
    fixture.deck.swap(2, 39);
    let state = position(&fixture, 31);
    let deductions = deductions_for(&state, CATHY);
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let rank_two = Action::Clue {
        target: ALICE,
        clue: Clue::Rank(Rank::Two),
    };
    let rank_four = Action::Clue {
        target: BOB,
        clue: Clue::Rank(Rank::Four),
    };
    let candidate = |action| {
        candidates
            .iter()
            .find(|candidate| candidate.action == action)
            .expect("both comparison clues are convention-valid")
    };

    assert!(candidate(rank_four).action_coverage() > candidate(rank_two).action_coverage());
    assert!(candidate(rank_four).score() > candidate(rank_two).score());
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(rank_four),
    );
}

#[test]
fn declined_rank_four_resolves_alices_card_as_yellow_four() {
    let fixture = p4v0s2();
    let state = position(fixture, 37);
    let deductions = actor_deductions(&state);
    let baseline_domain = || {
        crate::h_group::inverse_planning::baseline(|| {
            let ordinary = replay_h_group(&deductions, HGroupProfile::Max);
            assert_eq!(ordinary.strategic_deductions, []);
            convention_card_inferences(&deductions, &ordinary)
                .into_iter()
                .find(|note| note.card == CardId::new(2))
                .unwrap()
                .identities
        })
    };
    let ordinary_domain = baseline_domain();
    assert!(ordinary_domain.contains(Card::new(Suit::Green, Rank::Four)));
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    assert!(
        replay
            .strategic_deductions
            .iter()
            .any(|proof| proof.card == CardId::new(2)
                && proof.checked_assignments > 1
                && proof.witnesses.len() > 1
                && proof.is_valid()),
        "the exact note must have joint-hand evidence, not a one-world shortcut"
    );
    let inferred = infer_h_group_from_replay(&deductions, replay.clone(), HGroupProfile::Max);
    let yellow_four = Card::new(Suit::Yellow, Rank::Four);
    let card = inferred
        .cards
        .iter()
        .find(|card| card.card == CardId::new(2))
        .expect("Alice still holds card #2");

    assert_eq!(card.identities, IdentitySet::singleton(yellow_four));
    assert!(inferred.playable_now.contains(&CardId::new(2)));
    assert_eq!(
        baseline_domain(),
        ordinary_domain,
        "strategic conclusions must not contaminate lower-order counterfactual queries"
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(2))),
    );
}

#[test]
fn counterfactual_yellow_line_is_not_interrupted_by_an_early_save() {
    // Human-reviewed alternative to Donald's red clue on Hanab Live turn 36.
    // This is a counterfactual branch, not a change to the expert replay.
    let mut fixture = p4v0s2().clone();
    fixture.deck.swap(2, 39);
    let state = position(&fixture, 36);
    let view = state.view_for(DONALD).expect("Donald's legal view");
    let root = Action::Clue {
        target: BOB,
        clue: Clue::Suit(Suit::Yellow),
    };
    let (outcome, evidence) = crate::h_group::symbolic_line::project_h_group_projection(
        &view,
        HGroupProfile::Max,
        root,
        4,
        &crate::AnalysisControl::default(),
    )
    .expect("unlimited analysis");
    // Donald's short forecast of Alice may have her clue Bob's red 5 before
    // Cathy's yellow 5. Either way she clues a card to play, and Bob plays.
    // It must not have her spend the token on an unneeded Save of green 5.
    let actions = evidence
        .steps
        .iter()
        .map(|step| step.projected.action)
        .collect::<Vec<_>>();
    let save = Action::Clue {
        target: BOB,
        clue: Clue::Rank(Rank::Five),
    };
    assert_eq!(actions[0], root);
    assert!(matches!(actions[1], Action::Clue { .. }) && actions[1] != save);
    assert!(matches!(actions[2], Action::Play(_)), "{evidence:#?}");
    assert!(!actions.contains(&save), "{evidence:#?}");
    assert_eq!(outcome.strikes, 0);

    // On her own turn, Alice continues as reviewed: yellow to Cathy, after
    // which Bob plays yellow 4 and Cathy plays yellow 5.
    let mut state = state;
    state.apply(root).expect("legal counterfactual clue");
    let analysis = crate::analyze_position(
        &view_at(&state, ALICE),
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    let yellow = Action::Clue {
        target: CATHY,
        clue: Clue::Suit(Suit::Yellow),
    };
    assert_eq!(analysis.planner.best_action, yellow);
    let line = analysis
        .planner
        .root_actions
        .iter()
        .find(|candidate| candidate.action == yellow)
        .unwrap();
    assert_eq!(
        line.projection
            .steps
            .iter()
            .take(3)
            .map(|step| step.projected.action)
            .collect::<Vec<_>>(),
        [
            yellow,
            Action::Play(CardId::new(28)),
            Action::Play(CardId::new(38)),
        ]
    );
}

#[test]
fn counterfactual_finesse_checks_the_rest_of_alices_hand() {
    // p4v0s2, turn 36: changing the focal card alone is insufficient. A
    // different newest card in Alice's hand changes yellow to Bob's reading.
    crate::h_group::inverse_planning::baseline(|| {
        let mut fixture = p4v0s2().clone();
        fixture.deck.swap(2, 39);
        let interpretation = |fixture: &HanabiLiveReplay| {
            let state = position(fixture, 36);
            let view = view_at(&state, DONALD);
            crate::h_group::prospective::ProspectiveClue::new(
                &view,
                HGroupProfile::Max,
                BOB,
                Clue::Suit(Suit::Yellow),
                &[CardId::new(28)],
            )
            .primary_interpretation()
            .unwrap()
            .focus_identities
        };
        let ordinary = interpretation(&fixture);
        fixture.deck.swap(36, 39);
        let interfering = interpretation(&fixture);
        assert_eq!(
            ordinary,
            IdentitySet::singleton(Card::new(Suit::Yellow, Rank::Four))
        );
        assert!(interfering.contains(Card::new(Suit::Yellow, Rank::Five)));
        assert_ne!(ordinary, interfering);
    });
}

#[test]
fn gentlemans_discard_does_not_delay_an_immediate_five_refund() {
    // Counterfactual p4v0s2 turn 36: Bob can transfer y4 to Alice's newest
    // card, but playing it lets Cathy finish yellow immediately. The token
    // from the transfer is not a benefit over that already-funded sequence.
    crate::h_group::inverse_planning::baseline(|| {
        let mut fixture = p4v0s2().clone();
        fixture.deck.swap(2, 39);
        fixture.deck.swap(36, 39);
        let mut state = position(&fixture, 36);
        state
            .apply(Action::Clue {
                target: BOB,
                clue: Clue::Rank(Rank::Four),
            })
            .unwrap();
        state
            .apply(Action::Clue {
                target: CATHY,
                clue: Clue::Suit(Suit::Yellow),
            })
            .unwrap();
        let d = deductions_for(&state, BOB);
        assert_eq!(
            select_h_group_action(&d, HGroupProfile::Max),
            Some(Action::Play(CardId::new(28)))
        );
    });
}

#[test]
fn move_thirty_one_does_not_defer_a_one_for_one_play_clue() {
    let fixture = p4v0s2();
    let state = position(fixture, 31);
    let deductions = actor_deductions(&state);

    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Clue {
            target: ALICE,
            clue: Clue::Rank(Rank::Two),
        }),
        "an ordinary direct Play Clue must not be treated as a multi-action line merely because later inverse planning can resolve Alice's old rank-4 clue",
    );
}

#[test]
fn move_thirty_six_prefers_occupying_play_over_save() {
    let fixture = p4v0s2();
    let state = position(fixture, 36);
    let deductions = actor_deductions(&state);
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    assert!(
        !replay.cards.already_playing.contains(&CardId::new(34))
            && !replay.pending_connections.iter().any(|connection| {
                connection.actor == BOB && replay.pending_connections.is_active(connection)
            }),
        "Bob has no pre-existing play obligation before Donald's clue: {replay:#?}",
    );
    let five = Action::Clue {
        target: BOB,
        clue: Clue::Rank(Rank::Five),
    };
    let red = Action::Clue {
        target: BOB,
        clue: Clue::Suit(Suit::Red),
    };
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let candidate = |action| {
        candidates
            .iter()
            .find(|candidate| candidate.action == action)
            .expect("both ordinary clues remain convention-valid")
    };

    assert!(candidate(five).is_save() && !candidate(five).immediate_play());
    assert!(candidate(red).immediate_play() && !candidate(red).is_save());
    assert!(
        candidate(red).score() > candidate(five).score(),
        "red occupies Bob with red 5, postponing any discard of his green-5 chop; red={:#?}; five={:#?}",
        candidate(red),
        candidate(five),
    );
}

#[test]
/// User review (2026-12-10): at 1 clue, Donald discards first. Alice then
/// clues yellow to Cathy, Bob plays his 3-clued green 3, Cathy plays yellow
/// 5, and Donald gives green to Bob, finishing at #46. Cluing green first
/// finishes at #47.
fn move_forty_discards_before_the_green_finesse() {
    let fixture = p4v0s2_before_turn39();
    let state = position(fixture, 40);
    let view = state
        .view_for(state.current_player())
        .expect("Donald has a view");
    let target = BOB;
    let clue = Clue::Suit(Suit::Green);
    let touched = view.hands[target.index()]
        .iter()
        .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
        .map(|card| card.id)
        .collect::<Vec<_>>();
    let interpretation = ProspectiveClue::new(&view, HGroupProfile::Max, target, clue, &touched)
        .primary_interpretation();
    let interpretation = interpretation.expect("recipient recognizes the green clue");
    assert_eq!(interpretation.kind, HGroupClueKind::Play);
    assert_eq!(interpretation.focus, CardId::new(23));
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Discard(CardId::new(21))),
        "discarding first finishes a turn sooner; candidates={candidates:#?}",
    );
    let finished = position(fixture, 47);
    assert_eq!(finished.score(), 25);
}

#[test]
fn final_green_line_remains_committed_before_the_last_clue() {
    let after_clue = p4v0s2_green_line_branch(1);
    let after_clue_view = after_clue
        .view_for(ALICE)
        .expect("Alice has a view after the clue");
    let after_clue_deductions =
        LogicalDeductions::new(after_clue_view).expect("Alice's view is logical");
    let after_clue_replay = replay_h_group(&after_clue_deductions, HGroupProfile::Max);
    let clue_turn = after_clue_deductions
        .view()
        .history
        .last()
        .expect("green clue is the latest event")
        .turn;
    let green_clue = after_clue_replay
        .clues
        .iter()
        .find(|clue| clue.turn == clue_turn)
        .expect("the green clue has an interpretation");
    assert_eq!(green_clue.focus, CardId::new(23));
    assert!(
        green_clue
            .play_identities
            .contains(Card::new(Suit::Green, Rank::Five)),
        "Bob's green 5 remains the focus: {green_clue:#?}",
    );
    assert!(
        !after_clue_replay.signals.iter().any(|signal| {
            signal.turn == clue_turn && signal.kind == HGroupMoveKind::FocusInversion
        }),
        "green 3 is the first play in the line; it does not invert focus away from green 5: {:#?}",
        after_clue_replay.signals,
    );
    assert!(
        after_clue_replay.pending_connections.iter().any(|pending| {
            pending.actor == ALICE
                && pending.cards.first() == Some(&CardId::new(39))
                && pending.expected == Card::new(Suit::Green, Rank::Four)
        }),
        "the green clue must initially schedule Alice's green 4: {:#?}",
        after_clue_replay.pending_connections,
    );
    let state = p4v0s2_green_line_branch(4);
    let view = state
        .view_for(state.current_player())
        .expect("Donald has a view");
    let team = TeamConventionSnapshot::new(view, HGroupProfile::Max);
    let alice = team.projection(ALICE).expect("Alice has a projection");
    let bob = team.projection(BOB).expect("Bob has a projection");

    assert!(
        alice.replay.pending_connections.iter().any(|pending| {
            pending.actor == ALICE
                && pending.cards.first() == Some(&CardId::new(39))
                && pending.expected == Card::new(Suit::Green, Rank::Four)
        }),
        "Alice's executable green-4 connection must survive the later-layer discard: {:#?}",
        alice.replay.pending_connections,
    );
    assert!(
        alice.inferred.signals.iter().any(|signal| {
            signal.target == Some(ALICE)
                && signal.cards.contains(&CardId::new(39))
                && signal.identity == Some(Card::new(Suit::Green, Rank::Four))
                && signal.kind == HGroupMoveKind::LayeredFinesse
        }),
        "Alice still owes green 4: {:#?}",
        alice.inferred,
    );
    assert!(
        bob.inferred.clues.iter().any(|clue| {
            clue.focus == CardId::new(23)
                && matches!(clue.kind, HGroupClueKind::Play | HGroupClueKind::PlayOrSave)
                && clue
                    .play_identities
                    .contains(Card::new(Suit::Green, Rank::Five))
        }),
        "Bob still owns the green-5 focus: {:#?}",
        bob.inferred,
    );
}

#[test]
fn move_two_keeps_the_valid_but_stalled_purple_line() {
    let fixture = p4v0s2();
    let state = position(fixture, 2);
    let action = Action::Clue {
        target: ALICE,
        clue: Clue::Suit(Suit::Purple),
    };
    let view = state
        .view_for(state.current_player())
        .expect("current player has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let bob_inferences = infer_h_group(&deductions, HGroupProfile::Max);
    let green_focus = bob_inferences
        .cards
        .iter()
        .find(|card| card.card == CardId::new(7))
        .expect("Bob retains Alice's opening green focus");
    assert!(
        green_focus
            .identities
            .contains(Card::new(Suit::Green, Rank::One))
            && green_focus
                .identities
                .contains(Card::new(Suit::Green, Rank::Two)),
        "Bob retains the correlated green-1/green-2 promise from Alice's opening clue",
    );
    let hazard = ProspectiveClue::new(
        deductions.view(),
        HGroupProfile::Max,
        ALICE,
        Clue::Suit(Suit::Purple),
        &[CardId::new(0)],
    )
    .hazard(CardId::new(0), false);
    assert_eq!(
        hazard, None,
        "purple to Alice is a convention-valid Layered Finesse",
    );
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let rank_two_hazard = ProspectiveClue::new(
        deductions.view(),
        HGroupProfile::Max,
        DONALD,
        Clue::Rank(Rank::Two),
        &[CardId::new(13)],
    )
    .hazard(CardId::new(13), false);
    let mut rank_two_state = state.clone();
    rank_two_state
        .apply(Action::Clue {
            target: DONALD,
            clue: Clue::Rank(Rank::Two),
        })
        .expect("rank 2 is game-legal");
    let donald = deductions_for(&rank_two_state, DONALD);
    let donald_inferred = infer_h_group(&donald, HGroupProfile::Max);
    assert_eq!(
        rank_two_hazard, None,
        "rank 2 to Donald remains safe: {donald_inferred:#?}"
    );
    let purple_candidate = candidates
        .iter()
        .find(|candidate| candidate.action == action)
        .expect("purple to Alice remains a candidate");
    let rank_two_to_donald = candidates
        .iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: DONALD,
                    clue: Clue::Rank(Rank::Two),
                }
        })
        .expect("rank 2 to Donald remains a candidate");
    let mut after = state;
    after.apply(action).expect("purple clue is game-legal");
    assert!(
        purple_candidate.score() < rank_two_to_donald.score(),
        "the valid but stalled purple line must lose to a line that advances: purple={purple_candidate:#?}, rank two={rank_two_to_donald:#?}",
    );

    let cathy_deductions = deductions_for(&after, CATHY);
    let cathy_inferences = infer_h_group(&cathy_deductions, HGroupProfile::Max);
    assert!(
        !cathy_inferences.playable_now.contains(&CardId::new(11)),
        "Cathy sees Donald's purple 1 and must pass rather than blind-play her duplicate",
    );
    let donald_deductions = deductions_for(&after, DONALD);
    let donald_inferences = infer_h_group(&donald_deductions, HGroupProfile::Max);
    assert!(
        !donald_inferences.playable_now.contains(&CardId::new(14)),
        "Donald must not treat his purple 1 as the immediate continuation",
    );
}

#[test]
fn move_two_distinguishes_bluff_from_clandestine_finesse() {
    let fixture = p4v0s2();
    let state = position(fixture, 2);
    let view = state
        .view_for(state.current_player())
        .expect("current player has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let red = Action::Clue {
        target: DONALD,
        clue: Clue::Suit(Suit::Red),
    };
    let two = Action::Clue {
        target: DONALD,
        clue: Clue::Rank(Rank::Two),
    };
    let blue = Action::Clue {
        target: DONALD,
        clue: Clue::Suit(Suit::Blue),
    };
    let signal_kinds = |action| {
        let Action::Clue { target, clue } = action else {
            unreachable!();
        };
        let touched = deductions.view().hands[target.index()]
            .iter()
            .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
            .map(|card| card.id)
            .collect::<Vec<_>>();
        ProspectiveClue::new(
            deductions.view(),
            HGroupProfile::Max,
            target,
            clue,
            &touched,
        )
        .team_signal_kinds()
    };
    let red_signals = signal_kinds(red);
    let two_signals = signal_kinds(two);
    assert!(
        red_signals.contains(&HGroupMoveKind::Bluff),
        "red to Donald is a Bluff on Cathy's purple 1: {red_signals:?}",
    );
    assert!(
        two_signals.contains(&HGroupMoveKind::ClandestineFinesse),
        "rank 2 to Donald is a Clandestine Finesse through Cathy's purple 1 and red 1: {two_signals:?}",
    );
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let candidate = |action| {
        candidates
            .iter()
            .find(|candidate| candidate.action == action)
            .expect("candidate remains convention-valid")
    };
    assert_eq!(
        (
            candidate(red).convention_connection_steps(),
            candidate(two).convention_connection_steps(),
        ),
        (Some(1), Some(2)),
        "the Bluff must supply one connector and the Clandestine Finesse two; red signals: {red_signals:?}; rank-2 signals: {two_signals:?}; candidates: {candidates:#?}",
    );
    assert_eq!(
        (
            candidate(red).convention_action_count(),
            candidate(two).convention_action_count(),
        ),
        (Some(2), Some(3)),
        "the engine must compare the Bluff as a 2-for-1 and the Clandestine Finesse as a 3-for-1",
    );
    assert!(
        candidate(two).score() > candidate(red).score(),
        "the 3-for-1 Clandestine Finesse must beat the 2-for-1 Bluff: red={:#?}; two={:#?}",
        candidate(red),
        candidate(two),
    );
    assert_eq!(
        (
            candidate(blue).convention_action_count(),
            candidate(blue).convention_connection_steps(),
        ),
        (Some(1), Some(1)),
        "the Stacked Ejection secures one blind play; protecting blue 5 does not establish blue 1-4",
    );
    assert!(
        !candidate(blue).is_urgent_save(),
        "Donald's existing green-1 obligation prevents him from discarding the blue 5",
    );
    assert!(
        candidate(two).score() > candidate(blue).score(),
        "the 3-for-1 Clandestine Finesse must beat the one-play Stacked Ejection: blue={:#?}; two={:#?}",
        candidate(blue),
        candidate(two),
    );
}

#[test]
fn move_two_scores_rank_three_as_a_bluff_not_a_delayed_play() {
    let fixture = p4v0s2();
    let state = position(fixture, 2);
    let deductions = actor_deductions(&state);
    let rank_three = Action::Clue {
        target: ALICE,
        clue: Clue::Rank(Rank::Three),
    };
    let candidate = h_group_clue_candidates(&deductions, HGroupProfile::Max)
        .into_iter()
        .find(|candidate| candidate.action == rank_three)
        .expect("rank 3 remains a legal 3 Bluff");

    assert_eq!(candidate.purpose(), CluePurpose::Advanced);
    assert_eq!(candidate.connection_steps(), 0);
    assert_eq!(candidate.convention_connection_steps(), Some(1));
    // User-reviewed: one blind play plus protection of the focused 3 is
    // 2-for-1 efficiency, not two immediately executable plays.
    assert_eq!(candidate.convention_action_count(), Some(2));
    let clandestine = h_group_clue_candidates(&deductions, HGroupProfile::Max)
        .into_iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: DONALD,
                    clue: Clue::Rank(Rank::Two),
                }
        })
        .expect("the reviewed Reverse Clandestine Finesse remains valid");
    assert!(
        clandestine.score() > candidate.score(),
        "the 3-for-1 must beat the 2-for-1 without invented coverage or a false blue-5 deadline"
    );
    assert!(
        candidate.score() < 400,
        "a 3 Bluff gets Cathy's immediate blind play but does not promise purple 2 or make Alice's purple 3 playable: {candidate:#?}",
    );
}

#[test]
fn yellow_to_bob_must_not_expose_critical_chop() {
    // User-reviewed p4v0s2 turn 25: y2 through Donald's y1 is still
    // possible, so Alice cannot rely on Bob playing the focused y1.
    let state = position(p4v0s2(), 25);
    let view = actor_view(&state);
    let after = prospective_clue_view(
        &view,
        BOB,
        Clue::Suit(Suit::Yellow),
        &[CardId::new(5), CardId::new(28)],
    );
    let (d, r) = projected_h_group_replay(&after, HGroupProfile::Max, BOB).unwrap();
    let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
    assert_eq!(
        inferred
            .cards
            .iter()
            .find(|card| card.card == CardId::new(5))
            .unwrap()
            .identities,
        IdentitySet::singleton(Card::new(Suit::Yellow, Rank::One))
            .union(IdentitySet::singleton(Card::new(Suit::Yellow, Rank::Two)))
    );
    assert!(!inferred.playable_now.contains(&CardId::new(5)));
    let deductions = LogicalDeductions::new(view).unwrap();
    assert!(
        !h_group_clue_candidates(&deductions, HGroupProfile::Max)
            .iter()
            .any(|c| c.action
                == Action::Clue {
                    target: BOB,
                    clue: Clue::Suit(Suit::Yellow)
                })
    );
}

#[test]
fn turn_six_blue_is_a_five_color_ejection() {
    // User-reviewed p4v0s2 turn 6: Cathy ejects p2 #9 and Donald saves b5 #12.
    // https://hanabi.github.io/level-16/#the-5-color-ejection-5ce
    let state = position(p4v0s2(), 6);
    let view = actor_view(&state);
    let deductions = LogicalDeductions::new(view.clone()).unwrap();
    let after = prospective_clue_view(&view, DONALD, Clue::Suit(Suit::Blue), &[CardId::new(12)]);
    let (cathy, _) = projected_h_group_replay(&after, HGroupProfile::Max, CATHY).unwrap();
    assert_eq!(
        select_h_group_action(&cathy, HGroupProfile::Max),
        Some(Action::Play(CardId::new(9)))
    );
    let action = Action::Clue {
        target: DONALD,
        clue: Clue::Suit(Suit::Blue),
    };
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.action == action),
        "{candidates:#?}"
    );
    let admitted = candidates
        .iter()
        .find(|candidate| candidate.action == action)
        .unwrap();
    assert_eq!(
        admitted.checks().minimum_clue_value.new_cards,
        2,
        "the old layered alternatives did not already secure Cathy's p2 and Donald's b5"
    );
    let analysis = analyze_h_group_convention(&deductions, HGroupProfile::Max);
    assert!(
        analysis
            .actions
            .iter()
            .any(|candidate| candidate.action == action),
        "{:?}",
        analysis.actions
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(action)
    );
    let after_play = position(p4v0s2(), 8);
    let donald = deductions_for(&after_play, DONALD);
    let knowledge = infer_h_group(&donald, HGroupProfile::Max);
    assert_eq!(
        knowledge
            .cards
            .iter()
            .find(|card| card.card == CardId::new(12))
            .unwrap()
            .identities,
        IdentitySet::singleton(Card::new(Suit::Blue, Rank::Five))
    );
}

#[test]
fn cathy_does_not_stomp_donalds_pending_purple_finesse() {
    // User-reviewed p4v0s2 turn 3 after Bob's hypothetical purple to Alice.
    // Project Cathy from Bob's view, without revealing Bob's own cards.
    let state = position(p4v0s2(), 2);
    let source = view_at(&state, BOB);
    let after = ProspectiveTransition::clue_by(
        &source,
        BOB,
        ALICE,
        Clue::Suit(Suit::Purple),
        &[CardId::new(0)],
    );
    let (deductions, replay) = PerspectiveProjector::new(&after, HGroupProfile::Max)
        .project(CATHY, PerspectiveDepth::NestedRecipients)
        .unwrap();
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let analysis = analyze_h_group_convention(&deductions, HGroupProfile::Max);
    assert!(replay.clues.iter().any(|prior| {
        prior.focus == CardId::new(0)
            && prior.unresolved_visible_prefix.iter().any(|step| {
                step.actor == DONALD
                    && step.cards == [CardId::new(14)]
                    && step.expected == Card::new(Suit::Purple, Rank::One)
            })
    }));
    let stomp = Action::Clue {
        target: DONALD,
        clue: Clue::Suit(Suit::Purple),
    };
    assert!(
        !candidates.iter().any(|candidate| candidate.action == stomp),
        "{candidates:#?}"
    );
    assert!(
        analysis
            .rejected_actions
            .iter()
            .any(|rejected| rejected.action == stomp
                && rejected.reason == ConventionRejectionReason::RedundantOutcome)
    );
    assert!(
        !candidates.iter().any(|candidate| candidate.action
            == Action::Clue {
                target: DONALD,
                clue: Clue::Rank(Rank::One)
            }),
        "the rank-1 clue only names the same pending g1 and p1"
    );
    assert!(
        !replay
            .pending_connections
            .iter()
            .any(|step| step.actor == CATHY && step.expected == Card::new(Suit::Purple, Rank::Two)),
        "the visible prefix must not commit Cathy's unknown follow-up as purple 2"
    );
    assert!(candidates.iter().any(|candidate| candidate.action
        == Action::Clue {
            target: ALICE,
            clue: Clue::Suit(Suit::Blue)
        }));
    let save = candidates
        .iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: DONALD,
                    clue: Clue::Rank(Rank::Five),
                }
        })
        .unwrap();
    assert!(!save.is_urgent_save(), "{save:#?}");
    assert!(
        analysis.actions.iter().any(|candidate| {
            candidate.action == save.action
                && candidate.preference.policy_tier() == crate::ConventionPolicyTier::Deferred
        }),
        "the Early Save stays admitted, but must not displace the playable-chop clue"
    );
    assert_eq!(
        crate::h_group::symbolic_line::choose_follow_up(
            deductions.view(),
            &deductions,
            HGroupProfile::Max,
            &crate::AnalysisControl::default(),
            &[],
        )
        .unwrap(),
        Some(Action::Clue {
            target: ALICE,
            clue: Clue::Suit(Suit::Blue)
        }),
        "{candidates:#?}"
    );
}

#[test]
fn reviewed_ambiguous_purple_line_passes_back_instead_of_duplicating() {
    // Human-reviewed counterfactual from p4v0s2 turn 2. Cathy defers to
    // Donald, and Donald must not make her duplicate p1 as the next rank.
    // The extra 5 Save only supplies Cathy's unrelated intervening action.
    let mut state = position(p4v0s2(), 2);
    for action in [
        Action::Clue {
            target: ALICE,
            clue: Clue::Suit(Suit::Purple),
        },
        Action::Clue {
            target: ALICE,
            clue: Clue::Suit(Suit::Blue),
        },
        Action::Play(CardId::new(15)),
        Action::Play(CardId::new(1)),
        Action::Play(CardId::new(7)),
        Action::Clue {
            target: DONALD,
            clue: Clue::Rank(Rank::Five),
        },
    ] {
        state.apply(action).unwrap();
    }
    let d = deductions_for(&state, DONALD);
    assert!(
        crate::h_group::prospective::assumed_play_has_unsafe_inference(
            d.view(),
            HGroupProfile::Max,
            CardId::new(14),
            Card::new(Suit::Purple, Rank::One)
        )
    );
    assert!(
        !ordered_h_group_actions(&d, HGroupProfile::Max).contains(&Action::Play(CardId::new(14)))
    );
}

#[test]
fn save_does_not_preempt_an_arriving_promised_play() {
    // p4v0s2 turn 5: Cathy's promised r1 makes Donald's r2 playable before
    // his next turn. His b5 is not an urgent Save merely because r1 is
    // absent from the stack at Alice's current turn.
    let state = position(p4v0s2(), 5);
    let d = deductions_for(&state, ALICE);
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let save = candidates
        .iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: DONALD,
                    clue: Clue::Rank(Rank::Five),
                }
        })
        .unwrap();
    assert!(!save.is_urgent_save(), "{save:#?}");
}

#[test]
fn move_sixteen_does_not_reinterpret_an_already_promised_play_as_a_bluff() {
    let fixture = p4v0s2();
    let state = position(fixture, 17);
    let deductions = deductions_for(&state, ALICE);
    let inferences = infer_h_group(&deductions, HGroupProfile::Max);
    let blue_one = Card::new(Suit::Blue, Rank::One);
    let note = inferences
        .cards
        .iter()
        .find(|note| note.card == CardId::new(1))
        .expect("Alice retains her focused blue card");

    assert_eq!(note.identities, IdentitySet::singleton(blue_one));
    assert!(
        !inferences.signals.iter().any(|signal| {
            signal.kind == HGroupMoveKind::Bluff
                && signal.cards == [CardId::new(17), CardId::new(1)]
        }),
        "Donald's already-promised red 3 must not resolve Cathy's later blue clue as a Bluff",
    );
}

#[test]
fn move_sixteen_keeps_donalds_promised_red_three_due() {
    let fixture = p4v0s2();
    let state = position(fixture, 16);
    let deductions = actor_deductions(&state);
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    let inferences = infer_h_group_from_replay(&deductions, replay.clone(), HGroupProfile::Max);

    assert!(
        inferences.playable_now.contains(&CardId::new(17)),
        "the earlier red connection remains due after red 1 and red 2 play; pending={:#?}; signals={:#?}",
        replay.pending_connections,
        replay.signals
    );
}

#[test]
fn move_twenty_three_keeps_cathys_red_four_after_the_connection() {
    let fixture = p4v0s2();
    let state = position(fixture, 23);
    let deductions = actor_deductions(&state);
    let inferences = infer_h_group(&deductions, HGroupProfile::Max);

    assert!(
        inferences.playable_now.contains(&CardId::new(8)),
        "completing red 1 through red 3 must leave the original red-4 focus due"
    );
}

#[test]
fn move_six_admits_the_blue_stacked_ejection() {
    let fixture = p4v0s2();
    let state = position(fixture, 6);
    let view = state
        .view_for(state.current_player())
        .expect("Bob has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let action = Action::Clue {
        target: DONALD,
        clue: Clue::Suit(Suit::Blue),
    };
    let touched = vec![CardId::new(12)];
    let signals = ProspectiveClue::new(
        deductions.view(),
        HGroupProfile::Max,
        DONALD,
        Clue::Suit(Suit::Blue),
        &touched,
    )
    .team_signal_kinds();
    let hazard = ProspectiveClue::new(
        deductions.view(),
        HGroupProfile::Max,
        DONALD,
        Clue::Suit(Suit::Blue),
        &touched,
    )
    .hazard(CardId::new(12), false);

    assert!(
        signals.contains(&HGroupMoveKind::StackedEjection),
        "blue to Donald must be recognized as a Stacked Ejection: {signals:?}",
    );
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let candidate = candidates
        .iter()
        .find(|candidate| candidate.action == action)
        .unwrap_or_else(|| {
            panic!(
                "the recognized Stacked Ejection must survive candidate admission: signals={signals:?}; ordinary-play hazard={hazard:?}"
            )
        });
    assert!(
        candidate.is_urgent_save(),
        "the recognized Stacked Ejection must survive candidate admission: signals={signals:?}; ordinary-play hazard={hazard:?}",
    );
}

#[test]
fn move_seven_has_a_consistent_stacked_ejection_belief() {
    let fixture = p4v0s2();
    let state = position(fixture, 7);
    let view = state.view_for(CATHY).expect("Cathy has a view");
    let deductions = LogicalDeductions::new(view.clone()).expect("logical view");
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    let analysis = crate::SupportedConvention::HGroup(HGroupProfile::Max).analyze(&deductions);
    let information = crate::InformationSet::new(&view).expect("information set is valid");

    assert!(
        inferred.playable_now.contains(&CardId::new(9)),
        "the Stacked Ejection must instruct Cathy to play her purple 2: {inferred:#?}",
    );
    assert!(
        !inferred.discard_now.contains(&CardId::new(10)),
        "Cathy cannot be required to discard her still-active red-1 connector",
    );
    assert_eq!(
        inferred
            .cards
            .iter()
            .find(|card| card.card == CardId::new(10))
            .map(|card| card.identities),
        Some(IdentitySet::singleton(Card::new(Suit::Red, Rank::One))),
        "the red clue must preserve the identity of Cathy's active red-1 connector",
    );
    assert!(
        information
            .world_count_up_to(&analysis.belief_constraints, 1)
            .worlds()
            > 0,
        "the Stacked Ejection constraints must admit Cathy's actual information set: constraints={:#?}; inferences={:#?}",
        analysis.belief_constraints,
        inferred,
    );
}

#[test]
fn move_eight_resolves_the_blue_focus_as_blue_five() {
    let fixture = p4v0s2();
    let state = position(fixture, 8);
    let deductions = deductions_for(&state, DONALD);
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    let blue_five = Card::new(Suit::Blue, Rank::Five);

    assert_eq!(
        inferred
            .cards
            .iter()
            .find(|card| card.card == CardId::new(12))
            .map(|card| card.identities),
        Some(IdentitySet::singleton(blue_five)),
        "the resolved 5 Color Ejection must replace the apparent blue-1 interpretation",
    );
    assert!(
        !inferred.playable_now.contains(&CardId::new(12)),
        "blue 5 is saved but cannot play on an empty blue stack",
    );
}

#[test]
fn move_eight_admits_purple_to_alice() {
    let fixture = p4v0s2();
    let state = position(fixture, 8);
    let deductions = actor_deductions(&state);
    let action = Action::Clue {
        target: ALICE,
        clue: Clue::Suit(Suit::Purple),
    };
    let convention = crate::SupportedConvention::HGroup(HGroupProfile::Max).analyze(&deductions);
    assert!(
        convention
            .actions
            .iter()
            .any(|candidate| candidate.action == action),
        "purple directly plays Alice's purple 3; rejected={:#?}",
        convention.rejected_actions
    );
}

#[test]
fn move_ten_preserves_the_visible_red_continuation() {
    let fixture = p4v0s2();
    let state = position(fixture, 10);
    let view = state
        .view_for(state.current_player())
        .expect("Bob has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let rank_four = Action::Clue {
        target: ALICE,
        clue: Clue::Rank(Rank::Four),
    };
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let candidate = candidates
        .iter()
        .find(|candidate| candidate.action == rank_four)
        .expect("rank 4 to Alice is convention-valid");
    assert!(
        candidate.preserves_visible_continuation(),
        "cluing now preserves Donald's red 2, which unlocks the visible red 3"
    );
    let analysis = analyze_max(deductions.view(), crate::PlanningObjective::PerfectScore)
        .expect("move-10 position is analyzable");
    assert_eq!(analysis.planner.best_action, rank_four);
}

#[test]
fn move_thirteen_uses_the_actors_gentlemans_discard_perspective() {
    let fixture = p4v0s2();
    let state = position(fixture, 13);
    let view = state
        .view_for(state.current_player())
        .expect("Alice has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let analysis = analyze_max(deductions.view(), crate::PlanningObjective::PerfectScore)
        .expect("move-13 position is analyzable");

    assert_eq!(
        analysis.planner.best_action,
        Action::Discard(CardId::new(19)),
        "Alice sees Bob's matching purple 4 on Finesse Position and transfers her promised copy"
    );
}

#[test]
fn gentlemans_discard_transfers_from_the_recipients_perspective() {
    let fixture = p4v0s2();
    let state = position(fixture, 14);
    let view = state.view_for(BOB).expect("Bob has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    let purple_four = Card::new(Suit::Purple, Rank::Four);
    let note = inferred
        .cards
        .iter()
        .find(|note| note.card == CardId::new(6))
        .expect("Bob tracks his Finesse-position card");

    assert_eq!(note.identities, IdentitySet::singleton(purple_four));
    assert!(
        inferred.playable_now.contains(&CardId::new(6))
            && inferred.connection.is_none()
            && !note.finessed
            && note.play_obligation.is_none(),
        "the recipient must project the transferred purple-4 play without seeing his own card: {inferred:#?}",
    );

    let later = position(fixture, 25);
    let later_deductions = deductions_for(&later, BOB);
    let later_inferred = infer_h_group(&later_deductions, HGroupProfile::Max);
    assert!(
        later_inferred.cards.iter().any(|note| {
            note.card == CardId::new(6) && note.identities == IdentitySet::singleton(purple_four)
        }) && (later_inferred.playable_now.contains(&CardId::new(6))
            || later_inferred
                .connection
                .is_some_and(|connection| connection.card == CardId::new(6))),
        "Bob's projected purple-4 action must remain live until he performs it: {later_inferred:#?}",
    );
}

#[test]
fn move_fourteen_applies_normal_priority_to_the_transferred_card() {
    let fixture = p4v0s2();
    let state = position(fixture, 14);
    let deductions = actor_deductions(&state);

    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(7))),
        "the exact Gentleman's-Discard note counts as clued for Priority, so green 2 precedes purple 4",
    );
}

#[test]
fn move_eighteen_can_park_the_transferred_play_for_a_multi_action_clue() {
    let fixture = p4v0s2();
    let state = position(fixture, 18);
    let deductions = actor_deductions(&state);

    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Clue {
            target: CATHY,
            clue: Clue::Suit(Suit::Blue),
        }),
        "the blue clue schedules two team actions while the exact purple 4 remains safely parked",
    );
}

#[test]
fn move_fifteen_admits_the_blue_layered_play_clue() {
    let fixture = p4v0s2();
    let state = position(fixture, 15);
    let deductions = actor_deductions(&state);
    let blue_to_alice = Action::Clue {
        target: ALICE,
        clue: Clue::Suit(Suit::Blue),
    };
    let convention = crate::SupportedConvention::HGroup(HGroupProfile::Max).analyze(&deductions);

    assert!(
        convention
            .actions
            .iter()
            .any(|candidate| candidate.action == blue_to_alice),
        "the clue must establish Alice's blue 1, Cathy's blue 2, and Alice's blue 3; rejected={:#?}",
        convention.rejected_actions
    );
}

#[test]
fn move_twenty_six_does_not_reinterpret_a_transferred_play_as_a_bluff() {
    let fixture = p4v0s2();
    let state = position(fixture, 27);
    let deductions = deductions_for(&state, DONALD);
    let inferences = infer_h_group(&deductions, HGroupProfile::Max);
    let yellow_one = Card::new(Suit::Yellow, Rank::One);
    let note = inferences
        .cards
        .iter()
        .find(|note| note.card == CardId::new(30))
        .expect("Donald retains his focused yellow card");

    assert_eq!(note.identities, IdentitySet::singleton(yellow_one));
    assert!(
        !inferences.signals.iter().any(|signal| {
            signal.kind == HGroupMoveKind::Bluff
                && signal.cards == [CardId::new(6), CardId::new(30)]
        }),
        "Bob's transferred purple 4 must not resolve Alice's later yellow clue as a Bluff",
    );
}

#[test]
fn move_two_keeps_but_penalizes_rank_two_to_cathy() {
    let fixture = p4v0s2();
    let mut state = position(fixture, 2);
    let action = Action::Clue {
        target: CATHY,
        clue: Clue::Rank(Rank::Two),
    };
    let giver = actor_deductions(&state);
    state.apply(action).expect("rank 2 is game-legal");
    let recipient = deductions_for(&state, CATHY);
    let inferred = infer_h_group(&recipient, HGroupProfile::Max);
    let focus = inferred
        .cards
        .iter()
        .find(|note| note.card == CardId::new(9))
        .expect("Cathy's focused 2 has a convention note");
    assert!(
        focus.identities.contains(Card::new(Suit::Green, Rank::Two)),
        "the clue retains green 2 through the visible green-1 Reverse Finesse routes: {inferred:#?}",
    );
    assert!(
        focus
            .identities
            .contains(Card::new(Suit::Purple, Rank::Two)),
        "the clue also retains purple 2 through Donald's purple 1: {inferred:#?}",
    );
    let candidates = h_group_clue_candidates(&giver, HGroupProfile::Max);
    let cathy = candidates
        .iter()
        .find(|candidate| candidate.action == action)
        .expect("rank 2 to Cathy remains convention-readable");
    let donald = candidates
        .iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: DONALD,
                    clue: Clue::Rank(Rank::Two),
                }
        })
        .expect("rank 2 to Donald remains a candidate");
    assert!(
        cathy.score() < donald.score(),
        "Cathy retains several delayed branches but acquires no executable action: cathy={cathy:#?}; donald={donald:#?}",
    );
}

#[test]
fn rank_one_play_connects_to_rank_two_instead_of_becoming_a_bluff() {
    let fixture = p4v0s2();
    let state = position(fixture, 4);
    let alice = ALICE;
    let deductions = deductions_for(&state, alice);
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    assert!(
        !inferred
            .signals
            .iter()
            .any(|signal| signal.turn == 1 && signal.kind == HGroupMoveKind::Bluff),
        "any rank 1 connects to a rank-2 clue under Cathy's Connecting Principle: {inferred:#?}",
    );
}

#[test]
fn donald_resolves_the_ambiguous_layer_by_playing_green_one() {
    let fixture = p4v0s2();
    let state = position(fixture, 4);
    let donald = state.current_player();
    let deductions = deductions_for(&state, donald);
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(15))),
        "Cathy's off-suit layer transfers the ambiguous green-1 obligation to Donald",
    );
}
