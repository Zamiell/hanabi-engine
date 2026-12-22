use hanabi_core::{Card, CardId, Clue, PlayerId, Rank, Suit};

use super::*;
use crate::{
    HGroupLevel, HGroupProfile, IdentitySet, LogicalDeductions,
    h_group::{
        decision::{
            infer_h_group, infer_h_group_from_replay, ordered_h_group_actions,
            select_h_group_action,
        },
        identity::is_convention_trash,
        interpretation::h_group_clue_candidates,
        model::PerspectiveDepth,
        move_kind::HGroupMoveKind,
        perspective::{PerspectiveProjector, ProspectiveTransition},
        play_order::ordered_playable_cards,
        prospective::{prospective_clue_primary_interpretation, prospective_clue_signal_kinds},
    },
};

#[test]
fn anxiety_play_does_not_layer_a_gentlemans_discard() {
    // p4v0s3 turn 34: Alice's forced r3 play does not ask Bob to play g4.
    // Cathy already owns the exact g4 transferred by Bob on turn 26.
    let state = position(p4v0s3_before_turn1_purple(), 34);
    let d = actor_deductions(&state);
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    assert!(inferred.connection.is_none(), "{inferred:#?}");
    assert_eq!(
        select_h_group_action(&d, HGroupProfile::Max),
        Some(Action::Play(CardId::new(30))),
        "{inferred:#?}"
    );
}

#[test]
fn rank_four_locks_alice_into_the_leftmost_anxiety_play() {
    // Human-reviewed p4v0s3 turns 30–33: the 4s clue leaves both untouched
    // cards chop-moved. At zero tokens Alice must play leftmost slot 3 (r3).
    // https://hanabi.github.io/level-9/#the-anxiety-play-forcing-a-locked-player-to-play
    let state = position(p4v0s3_before_turn1_purple(), 33);
    let view = state.view_for(state.current_player()).unwrap();
    assert_eq!(view.clue_tokens, 0);
    let d = LogicalDeductions::new(view).unwrap();
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    assert_eq!(
        select_h_group_action(&d, HGroupProfile::Max),
        Some(Action::Play(CardId::new(1))),
        "{inferred:#?}"
    );
    let state = position(p4v0s3_before_turn1_purple(), 30);
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view.clone()).unwrap();
    let four = Action::Clue {
        target: ALICE,
        clue: Clue::Rank(Rank::Four),
    };
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    assert!(
        candidates.iter().any(|candidate| candidate.action == four),
        "{candidates:#?}"
    );
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    // This regression owns admission and the forced-play prefix. Full replay
    // parity still checks the root choice and the unresolved later 4 identity.
    let projection = &analysis
        .planner
        .root_actions
        .iter()
        .find(|candidate| candidate.action == four)
        .unwrap()
        .projection;
    assert_eq!(
        projection
            .steps
            .iter()
            .take(4)
            .map(|step| step.projected.action)
            .collect::<Vec<_>>(),
        vec![
            four,
            Action::Play(CardId::new(9)),
            Action::Play(CardId::new(32)),
            Action::Play(CardId::new(1))
        ],
        "{projection:#?}"
    );
}

#[test]
fn turn_twenty_six_does_not_assume_an_unfinished_play_line_is_safe() {
    // Reviewed GD of g4. A longer GD forecast must not lose to the shorter
    // play forecast merely because it reaches a later loss. An unresolved
    // clue in the play line is not evidence that the continuation is safe.
    let state = position(p4v0s3_before_turn1_purple(), 26);
    let view = state.view_for(state.current_player()).unwrap();
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    assert_eq!(
        analysis.planner.best_action,
        Action::Discard(CardId::new(7)),
        "{:#?}",
        analysis.planner.comparisons
    );
}

#[test]
fn turn_thirty_visible_replacements_remove_discard_bdr() {
    // Human-reviewed p4v0s3 turn 30: all needed non-critical identities have
    // visible replacements. Bob's unknown chop must not acquire BDR merely
    // because it could contain an unseen critical card. The blue line loses r4.
    let state = position(p4v0s3_before_turn1_purple(), 30);
    let view = state.view_for(state.current_player()).unwrap();
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    let discard = analysis
        .planner
        .root_actions
        .iter()
        .find(|candidate| candidate.action == Action::Discard(CardId::new(5)))
        .unwrap();
    // The forecast now continues past the discard into one branch per card
    // it may reveal, and those branches end on moves that are not assessed,
    // so there is no whole-line risk total. The reviewed fact is about the
    // discard itself: it carries no risk in any branch.
    assert_eq!(
        discard.projection.steps[0].consequences.bottom_deck_risk,
        None
    );
    assert_eq!(discard.projection.bottom_deck_risks_at(1), 0);
    assert_eq!(discard.projection.unresolved_discard, None);
    let blue = analysis
        .planner
        .root_actions
        .iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: ALICE,
                    clue: Clue::Suit(Suit::Blue),
                }
        })
        .unwrap();
    assert!(blue.projection.steps.iter().any(|step| {
        step.consequences.bottom_deck_risk == Some(Card::new(Suit::Red, Rank::Four))
    }));
    // The updated human review prefers 4s, not discard. Keep this test about
    // risk assessment; the replay parity test owns the chosen-move expectation.
}

#[test]
fn red_one_precedes_transferred_green_four() {
    // Human-reviewed p4v0s3 turn 27: the GD establishes g4, but r1 leads
    // into Cathy's clued r2. A globally known transfer is not an urgent finesse.
    let state = position(p4v0s3_before_turn1_purple(), 27);
    let view = state.view_for(state.current_player()).unwrap();
    let deductions = LogicalDeductions::new(view.clone()).unwrap();
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    assert_eq!(
        ordered_playable_cards(&view, &inferred, HGroupProfile::Max).first(),
        Some(&CardId::new(29)),
        "{inferred:#?}"
    );
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    assert_eq!(analysis.planner.best_action, Action::Play(CardId::new(29)));
}

#[test]
fn red_clue_checks_cathys_actual_decision_turn() {
    // p4v0s3 turn 25: r1/r3 is unresolved immediately after red. Bob acts
    // before Cathy; admission must evaluate his response before rejecting r1.
    let state = position(p4v0s3_before_turn1_purple(), 25);
    let d = actor_deductions(&state);
    let red = Action::Clue {
        target: CATHY,
        clue: Clue::Suit(Suit::Red),
    };
    let after = ProspectiveTransition::clue(
        d.view(),
        CATHY,
        Clue::Suit(Suit::Red),
        &[CardId::new(9), CardId::new(29)],
    );
    let arrival = crate::h_group::prospective::project_recipient_arrival(
        &after,
        HGroupProfile::Max,
        CATHY,
        &[CardId::new(9), CardId::new(29)],
    )
    .unwrap();
    let recipient = arrival.projection(CATHY).unwrap();
    assert_eq!(recipient.deductions.view().turn, 26);
    assert_eq!(
        recipient
            .inferred
            .cards
            .iter()
            .find(|card| card.card == CardId::new(29))
            .unwrap()
            .identities,
        IdentitySet::singleton(Card::new(Suit::Red, Rank::One))
    );
    let hazard = crate::h_group::prospective::prospective_clue_hazard(
        d.view(),
        HGroupProfile::Max,
        CATHY,
        CardId::new(29),
        Clue::Suit(Suit::Red),
        &[CardId::new(9), CardId::new(29)],
        true,
    );
    assert_eq!(hazard, None);
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    assert!(
        candidates.iter().any(|candidate| candidate.action == red),
        "{candidates:#?}"
    );
}

#[test]
fn two_save_preserves_positional_red_options() {
    // Human-reviewed p4v0s3 turn 24: Bob/Cathy both have r1 on Finesse
    // Position. Saving r2 leaves a possible r1 -> prompted r2 -> r3 line.
    // Donald may hold r3, but neither its identity nor a future Bluff is known.
    let state = position(p4v0s3_before_turn1_purple(), 24);
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view.clone()).unwrap();
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let candidate = |rank| {
        *candidates
            .iter()
            .find(|candidate| {
                candidate.action
                    == Action::Clue {
                        target: CATHY,
                        clue: Clue::Rank(rank),
                    }
            })
            .unwrap()
    };
    let direct =
        crate::h_group::positional_value::evaluate(&d, HGroupProfile::Max, *candidate(Rank::One));
    let save =
        crate::h_group::positional_value::evaluate(&d, HGroupProfile::Max, *candidate(Rank::Two));
    // Superseded: this test once required a Pang of Guilt here. The user's
    // later p4v0s2 #31 ruling applies it only while 2-for-1s are still needed
    // (future efficiency >= 1.00). Here it is 0.625, so the direct 1s costs no
    // Pang. The reviewed 2 Save still wins on its own conditional prompt chain.
    assert_eq!(direct.foregone_blind_plays, 0);
    assert_eq!(save.foregone_blind_plays, 0);
    assert_eq!(save.conditional_prompt_chains, 1);
    assert!(view.hands[3].iter().all(|card| card.identity.is_none()));
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    assert_eq!(
        analysis.planner.best_action,
        candidate(Rank::Two).action,
        "{analysis:#?}"
    );
}

#[test]
fn rank_four_recipient_does_not_stomp_the_red_one() {
    // Reviewed alternative at p4v0s3 turn 24: Donald's 4s promises Alice
    // r4 through Cathy's r1. Alice must not spend another clue naming r1.
    let state = position(p4v0s3_before_turn1_purple(), 24);
    let source = state.view_for(DONALD).unwrap();
    let source = ProspectiveTransition::clue_by(
        &source,
        DONALD,
        ALICE,
        Clue::Rank(Rank::Four),
        &[CardId::new(3), CardId::new(22)],
    );
    let (d, replay) = PerspectiveProjector::new(&source, HGroupProfile::Max)
        .project(ALICE, PerspectiveDepth::NestedRecipients)
        .unwrap();
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    assert_eq!(
        inferred
            .cards
            .iter()
            .find(|note| note.card == CardId::new(3))
            .unwrap()
            .identities,
        IdentitySet::singleton(Card::new(Suit::Red, Rank::Four)),
        "{inferred:#?}"
    );
    assert!(
        !candidates.iter().any(|candidate| candidate.action
            == Action::Clue {
                target: CATHY,
                clue: Clue::Rank(Rank::One),
            }),
        "candidates: {candidates:#?}; pending: {:#?}; clues: {:#?}",
        replay.pending_connections,
        replay.clues
    );
}

#[test]
fn two_save_does_not_invent_a_prompt_on_a_chop_moved_card() {
    let state = position(p4v0s3_before_turn1_purple(), 22);
    let view = state.view_for(BOB).unwrap();
    let d = LogicalDeductions::new(view.clone()).unwrap();
    // Human-reviewed turn 22. The old precheck treated Cathy's Chop-Moved
    // p4 as a potential r1 Prompt using only its literal clue mask. Trust the
    // actual recipient interpretation and its ordinary safety validation.
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    assert!(
        candidates.iter().any(|candidate| candidate.action
            == Action::Clue {
                target: CATHY,
                clue: Clue::Rank(Rank::Two)
            }
            && candidate.is_save()),
        "{candidates:#?}"
    );
}

#[test]
fn cannot_tempo_a_chop_moved_duplicate_purple_three() {
    // Turn 20: Alice's p3 is Chop Moved, not positively clued. Donald's
    // known p3 is already playing, so purple cannot bypass Good Touch by
    // being reclassified as a Tempo Clue Chop Move.
    let state = position(p4v0s3_before_turn1_purple(), 20);
    let d = deductions_for(&state, DONALD);
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    assert!(
        !candidates.iter().any(|candidate| candidate.action
            == Action::Clue {
                target: ALICE,
                clue: Clue::Suit(Suit::Purple)
            }),
        "{candidates:#?}"
    );
}

#[test]
fn green_gets_more_new_plays_than_rank_four() {
    let state = position(p4v0s3_before_turn1_purple(), 17);
    let d = deductions_for(&state, ALICE);
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    for (clue, count) in [(Clue::Suit(Suit::Green), 2), (Clue::Rank(Rank::Four), 1)] {
        let candidate = candidates
            .iter()
            .find(|candidate| candidate.action == Action::Clue { target: BOB, clue })
            .unwrap();
        let outcome = crate::h_group::clue_outcome::scheduled_clue_outcome(
            d.view(),
            HGroupProfile::Max,
            candidate,
        )
        .unwrap();
        assert_eq!(outcome.action_coverage, count, "{clue:?}: {outcome:#?}");
    }
}

#[test]
fn green_continuation_plays_instead_of_inventing_an_urgent_ejection() {
    // Reviewed turn 17 continuation, from Alice's perspective: Bob plays
    // the transferred p2, then Cathy plays g2 to advance the green Finesse.
    // In particular Alice's hidden cards and Bob's new draw stay unknown.
    let state = position(p4v0s3_before_turn1_purple(), 17);
    let source = state.view_for(ALICE).unwrap();
    let source = ProspectiveTransition::clue_by(
        &source,
        ALICE,
        BOB,
        Clue::Suit(Suit::Green),
        &[CardId::new(7)],
    );
    let source = ProspectiveTransition::successful_play(
        &source,
        BOB,
        CardId::new(18),
        Card::new(Suit::Purple, Rank::Two),
    );
    let (d, _) = PerspectiveProjector::new(&source, HGroupProfile::Max)
        .project(CATHY, PerspectiveDepth::NestedRecipients)
        .unwrap();
    assert!(!prospective_play_has_unsafe_inference(
        &d,
        HGroupProfile::Max,
        CardId::new(11)
    ));
    assert_eq!(
        select_h_group_action(&d, HGroupProfile::Max),
        Some(Action::Play(CardId::new(11)))
    );
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    assert!(!candidates.iter().any(|candidate| candidate.action
        == Action::Clue {
            target: DONALD,
            clue: Clue::Suit(Suit::Blue),
        }));
    assert!(
        !candidates
            .iter()
            .any(|candidate| candidate.target() == DONALD && candidate.is_urgent_save())
    );
    assert_eq!(
        ordered_h_group_actions(&d, HGroupProfile::Max).first(),
        Some(&Action::Play(CardId::new(11)))
    );
    assert_eq!(
        crate::h_group::symbolic_line::choose_follow_up(
            d.view(),
            &d,
            HGroupProfile::Max,
            &crate::AnalysisControl::default(),
            &[],
        )
        .unwrap(),
        Some(Action::Play(CardId::new(11)))
    );
    let source = ProspectiveTransition::successful_play(
        &source,
        CATHY,
        CardId::new(11),
        Card::new(Suit::Green, Rank::Two),
    );
    let (donald, _) = PerspectiveProjector::new(&source, HGroupProfile::Max)
        .project(DONALD, PerspectiveDepth::NestedRecipients)
        .unwrap();
    let inferred = infer_h_group(&donald, HGroupProfile::Max);
    assert_eq!(
        select_h_group_action(&donald, HGroupProfile::Max),
        Some(Action::Play(CardId::new(14))),
        "{inferred:#?}"
    );
    let decision = crate::h_group::symbolic_line::choose_follow_up(
        donald.view(),
        &donald,
        HGroupProfile::Max,
        &crate::AnalysisControl::default(),
        &[],
    )
    .unwrap();
    // Alice's partial-world forecast need not choose Donald's actual replay
    // move: he may instead Save Cathy's r2. The regression here is avoiding
    // the critical b5 discard that used to win by hiding behind a zero-length
    // forecast. Actual turn-20 move parity is tested by the complete replay.
    assert!(decision.is_some());
    assert_ne!(decision, Some(Action::Discard(CardId::new(21))));
}

#[test]
fn leaves_the_shared_green_clue_to_unoccupied_alice() {
    // Reviewed p4v0s3 turn 16: Donald can play/transfer p2; Alice has no
    // play and can give the same green clue to Bob without losing the line.
    let state = position(p4v0s3_before_turn1_purple(), 16);
    let deductions = deductions_for(&state, DONALD);
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Discard(CardId::new(12))),
    );
}

#[test]
fn chop_moved_duplicate_does_not_discard_the_purple_connector() {
    // Human-reviewed alternative at p4v0s3 turn 11: 4s to Bob makes Donald's
    // p3 exact. Alice's visible p3 is only Chop Moved, not arranged to play.
    let mut state = position(p4v0s3_before_turn1_purple(), 11);
    state
        .apply(Action::Clue {
            target: BOB,
            clue: Clue::Rank(Rank::Four),
        })
        .unwrap();
    let deductions = deductions_for(&state, DONALD);
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    assert!(inferred.chop_moved.contains(&CardId::new(0)));
    assert!(!inferred.clued_or_promised().contains(&CardId::new(0)));
    assert!(inferred.clued_or_promised().contains(&CardId::new(14)));
    assert!(!is_convention_trash(
        deductions.view(),
        Card::new(Suit::Purple, Rank::Three),
        &inferred.clued_or_promised(),
        &inferred.cards,
    ));
    assert_ne!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Discard(CardId::new(14)))
    );
}

#[test]
fn turn_seventeen_admits_the_reviewed_green_connection() {
    // Human-reviewed p4v0s3 turn 17: Cathy's promised g2 plays after Bob's
    // next turn, then her g3 connects Bob's g4. Do not require another g2
    // Prompt merely because Bob must wait for this Reverse Finesse.
    // https://hanabi.github.io/level-2/#the-reverse-finesse
    let state = position(p4v0s3_before_turn1_purple(), 17);
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view.clone()).unwrap();
    let target = BOB;
    let clue = Clue::Suit(Suit::Green);
    let interpretation = prospective_clue_primary_interpretation(
        &view,
        HGroupProfile::Max,
        target,
        clue,
        &[CardId::new(7)],
    );
    let interpretation = interpretation.expect("recipient recognizes the delayed play");
    assert_eq!(
        interpretation.focus_identities,
        IdentitySet::singleton(Card::new(Suit::Green, Rank::Four))
    );
    assert!(interpretation.hypotheses.iter().any(|hypothesis| {
        hypothesis.connection_steps.iter().any(|step| {
            step.actor == CATHY
                && step.cards == [CardId::new(23)]
                && step.expected == Card::new(Suit::Green, Rank::Three)
        })
    }));
    assert!(
        h_group_clue_candidates(&d, HGroupProfile::Max)
            .iter()
            .any(|candidate| candidate.action == Action::Clue { target, clue })
    );
}

#[test]
fn opening_color_clue_is_a_four_charm() {
    let fixture = p4v0s3_before_turn1_purple();
    let state = position(fixture, 1);
    let deductions = deductions_for(&state, ALICE);
    let charm = Action::Clue {
        target: DONALD,
        clue: Clue::Suit(Suit::Yellow),
    };
    let rank_charm = Action::Clue {
        target: DONALD,
        clue: Clue::Rank(Rank::Four),
    };

    assert!(
        !h_group_clue_candidates(&deductions, HGroupProfile::Level(HGroupLevel::Level22))
            .iter()
            .any(|candidate| candidate.action == charm),
        "the Charm must not be available before Level 23"
    );
    assert!(
        h_group_clue_candidates(&deductions, HGroupProfile::Level(HGroupLevel::Level23))
            .iter()
            .any(|candidate| candidate.action == charm),
        "Level 23 permits a 4 Charm with either a color clue or a rank clue"
    );
    assert!(
        h_group_clue_candidates(&deductions, HGroupProfile::Level(HGroupLevel::Level23))
            .iter()
            .any(|candidate| candidate.action == rank_charm),
        "the ordinary rank form of the 4 Charm remains available"
    );

    let after_clue = position(fixture, 2);
    let deductions = deductions_for(&after_clue, BOB);
    let replay = replay_h_group(&deductions, HGroupProfile::Level(HGroupLevel::Level23));
    assert!(
        replay.signals.iter().any(|signal| {
            signal.kind == HGroupMoveKind::Charm
                && signal.target == Some(BOB)
                && signal.cards == [CardId::new(4)]
        }),
        "the color 4 Charm must force Bob's Fourth Finesse Position: {replay:#?}"
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Level(HGroupLevel::Level23)),
        Some(Action::Play(CardId::new(4))),
        "Bob must immediately prove the Charm by blind-playing his Fourth Finesse Position",
    );
}

#[test]
fn move_three_uses_the_charm_settled_prompt_without_inverting_focus() {
    let fixture = p4v0s3_before_turn1_purple();
    let state = position(fixture, 3);
    let deductions = actor_deductions(&state);
    let rank_two = Clue::Rank(Rank::Two);
    let rank_two_touched = deductions.view().hands[3]
        .iter()
        .filter(|card| {
            card.identity
                .is_some_and(|identity| rank_two.matches(identity))
        })
        .map(|card| card.id)
        .collect::<Vec<_>>();
    assert!(
        !prospective_clue_signal_kinds(
            deductions.view(),
            HGroupProfile::Max,
            DONALD,
            rank_two,
            &rank_two_touched,
        )
        .contains(&HGroupMoveKind::FocusInversion),
        "a 2 Save remains chop-focused; filling in the collateral yellow 2 does not invert focus",
    );

    let expected = Action::Clue {
        target: BOB,
        clue: Clue::Rank(Rank::Three),
    };
    assert!(
        h_group_clue_candidates(&deductions, HGroupProfile::Max)
            .iter()
            .any(|candidate| candidate.action == expected),
        "the Charm-settled yellow 4 must not block Donald's yellow-2 Prompt into Bob's yellow 3",
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(expected),
    );
}

#[test]
fn move_five_uses_the_visible_reverse_prompt() {
    let fixture = p4v0s3_before_turn1_purple();
    let before_clue = position(fixture, 5);
    let deductions = actor_deductions(&before_clue);
    let yellow = Action::Clue {
        target: CATHY,
        clue: Clue::Suit(Suit::Yellow),
    };
    assert!(
        h_group_clue_candidates(&deductions, HGroupProfile::Max)
            .iter()
            .any(|candidate| candidate.action == yellow),
        "yellow 5 connects through Donald's visible, previously clued yellow 4",
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(yellow),
    );

    let after_clue = position(fixture, 6);
    let deductions = actor_deductions(&after_clue);
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(6))),
        "the visible reverse Prompt must not create a false yellow-4 Layered Finesse in Bob's hand",
    );
}

#[test]
fn move_seven_recognizes_the_accounted_yellow_trash_chop_move() {
    let fixture = p4v0s3_before_turn1_purple();
    let state = position(fixture, 7);
    let deductions = actor_deductions(&state);
    let expected = Action::Clue {
        target: ALICE,
        clue: Clue::Suit(Suit::Yellow),
    };
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.action == expected),
        "yellow 1-3 are played, Donald has the promised yellow 4, and Cathy has the gotten yellow 5, so Alice's yellow card is known trash: {candidates:#?}",
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(expected),
    );
}

#[test]
fn move_nine_discards_the_trash_chop_move_target_off_chop() {
    let fixture = p4v0s3_before_turn1_purple();
    let state = position(fixture, 9);
    let deductions = actor_deductions(&state);
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    assert_ne!(
        inferred.chops[0],
        Some(CardId::new(2)),
        "the Trash Chop Move moved Alice's chop beyond the clued yellow trash",
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Discard(CardId::new(2))),
        "discarding off-chop known trash does not end the Early Game",
    );
}

#[test]
fn move_eight_uses_the_demonstrated_charm_identity_as_a_prompt() {
    let fixture = p4v0s3_before_turn1_purple();
    let state = position(fixture, 8);
    let deductions = actor_deductions(&state);
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    assert_eq!(
        replay.cards.facts.known_identity(CardId::new(15)),
        Some(Card::new(Suit::Yellow, Rank::Four)),
        "Bob's demonstrated Charm proves the hidden clue focus is yellow 4 to Donald",
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(15))),
        "the proven yellow 4 is the visible reverse Prompt for Cathy's yellow 5",
    );
}

#[test]
fn gentlemans_discard_is_not_a_self_created_sacrifice() {
    // Reviewed p4v0s3 turns 16–18: Donald transfers p2 to Bob's #18.
    let fixture = p4v0s3_before_turn1_purple();
    for (turn, observer) in [(16, 0), (16, 1), (17, 1)] {
        let state = fixture
            .state_at_turn(turn)
            .expect("reviewed prefix is legal");
        let deductions = deductions_for(&state, PlayerId::new(observer));
        let inferred = infer_h_group(&deductions, HGroupProfile::Max);
        if observer == 1 {
            assert!(
                inferred.cards.iter().any(|note| {
                    note.card == CardId::new(18)
                        && note.identities
                            == IdentitySet::singleton(Card::new(Suit::Purple, Rank::Two))
                }),
                "Bob must receive the transfer: {inferred:#?}"
            );
            assert!(inferred.playable_now.contains(&CardId::new(18)));
        }
        assert!(inferred.signals.iter().any(|signal| {
            signal.turn == 15
                && signal.kind == HGroupMoveKind::GentlemansDiscard
                && signal.target == Some(BOB)
                && signal.cards.contains(&CardId::new(18))
        }));
        assert!(!inferred.signals.iter().any(|signal| {
            signal.turn == 15 && signal.kind == HGroupMoveKind::SacrificeDiscard
        }));
    }
}

#[test]
fn projects_the_received_purple_two() {
    let state = position(p4v0s3_before_turn1_purple(), 17);
    let source = state.view_for(ALICE).unwrap();
    let source = ProspectiveTransition::clue_by(
        &source,
        ALICE,
        BOB,
        Clue::Suit(Suit::Green),
        &[CardId::new(7)],
    );
    let (deductions, replay) = PerspectiveProjector::new(&source, HGroupProfile::Max)
        .project(BOB, PerspectiveDepth::NestedRecipients)
        .unwrap();
    let inferred = infer_h_group_from_replay(&deductions, replay, HGroupProfile::Max);
    assert!(
        inferred.playable_now.contains(&CardId::new(18)),
        "{inferred:#?}"
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(18)))
    );
}

#[test]
fn possible_prompt_waits_for_visible_finesse() {
    // User-reviewed turn 17: Donald must let Cathy demonstrate g3; g2 is
    // its prerequisite, not a decline of the visible Finesse.
    for turn in [17, 19, 23] {
        let state = p4v0s3_before_turn1_purple().state_at_turn(turn).unwrap();
        let d = deductions_for(&state, DONALD);
        let inferred = infer_h_group(&d, HGroupProfile::Max);
        assert!(
            !inferred.playable_now.contains(&CardId::new(17)),
            "turn {turn}: {inferred:#?}"
        );
        if turn == 19 {
            assert_eq!(
                select_h_group_action(&d, HGroupProfile::Max),
                Some(Action::Play(CardId::new(14)))
            );
        }
    }
}
