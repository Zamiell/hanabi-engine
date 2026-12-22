use hanabi_core::{Card, CardId, Clue, PlayerId, Rank, Suit};

use super::*;
use crate::{
    HGroupProfile, IdentitySet, LogicalDeductions,
    h_group::{
        decision::{
            analyze_h_group_convention, infer_h_group, infer_h_group_from_replay,
            ordered_h_group_actions, select_h_group_action,
        },
        identity::is_convention_trash,
        information_value::convention_information_value,
        interpretation::{elimination_finesse_card, h_group_clue_candidates},
        model::{
            CardSet, FixCondition, HGroupConnection, HGroupConnectionKind, HGroupIdentityStatus,
            HGroupPlayObligation, PerspectiveDepth, RequiredFix,
        },
        move_kind::HGroupMoveKind,
        perspective::{PerspectiveProjector, ProspectiveTransition},
        play_order::ordered_playable_cards,
        prospective::{
            compiled_prospective_clue, projected_h_group_replay, prospective_clue_hazard,
            prospective_clue_primary_interpretation, prospective_clue_signal_kinds,
            prospective_clue_view,
        },
        replay_memo::replay_h_group_inner,
    },
};

#[test]
fn final_clue_does_not_override_an_available_play() {
    // Human-reviewed p4v0s415 turn 45: Alice can advance p4 -> p5 herself.
    // The final-clue-over-idle-discard preference must not override a play.
    let fixture = p4v0s415_before_turn27();
    let state = position(fixture, 45);
    let analysis = crate::analyze_position(
        &state.view_for(ALICE).unwrap(),
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    let green = analysis
        .planner
        .root_actions
        .iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: CATHY,
                    clue: Clue::Suit(Suit::Green),
                }
        })
        .unwrap();
    assert!(!green.preference.advances_terminal_plan());
    // Clarity: the extra GD token is surplus; p4 directly then the existing
    // p5 promise completes just as soon without transferring a blind card.
    // https://hanabi.github.io/level-6/#clarity-principle-part-1
    assert_eq!(analysis.planner.best_action, Action::Play(CardId::new(34)));
    let transfer = analysis
        .planner
        .root_actions
        .iter()
        .find(|candidate| candidate.action == Action::Discard(CardId::new(34)))
        .unwrap();
    let play = analysis
        .planner
        .root_actions
        .iter()
        .find(|candidate| candidate.action == Action::Play(CardId::new(34)))
        .unwrap();
    assert!(
        play.preference > transfer.preference,
        "retain the legal transfer, but prefer clarity"
    );
    // Resource-accounting counterfactual, not an assertion about optimal play:
    // without tokens the same completion needs funding, so do not claim that
    // the transfer token is surplus just because all needed cards are held.
    let mut unfunded = state.view_for(ALICE).unwrap();
    unfunded.clue_tokens = 0;
    let d = LogicalDeductions::new(unfunded).unwrap();
    let actions = analyze_h_group_convention(&d, HGroupProfile::Max);
    let play = actions
        .actions
        .iter()
        .find(|candidate| candidate.action == Action::Play(CardId::new(34)))
        .unwrap();
    let transfer = actions
        .actions
        .iter()
        .find(|candidate| candidate.action == Action::Discard(CardId::new(34)))
        .unwrap();
    assert!(transfer.preference > play.preference);
}

#[test]
fn playable_five_save_does_not_eject() {
    // Human-reviewed p4v0s415 turn 34: both g5 and b5 play immediately;
    // choosing rank over color therefore does not forgo a play (RCE premise).
    // https://hanabi.github.io/extras/ejections/#the-rank-choice-ejection-with-a-number-2-or-a-number-5-rce
    let fixture = p4v0s415_before_turn27();
    let before = position(fixture, 34);
    let d = deductions_for(&before, BOB);
    assert!(h_group_clue_candidates(&d, HGroupProfile::Max).iter().any(
        |candidate| candidate.action
            == Action::Clue {
                target: ALICE,
                clue: Clue::Rank(Rank::Five)
            }
    ));
    let state = position(fixture, 35);
    for observer in 0..4 {
        let d = deductions_for(&state, PlayerId::new(observer));
        let inferred = infer_h_group(&d, HGroupProfile::Max);
        assert!(
            !inferred
                .signals
                .iter()
                .any(|s| s.turn == 33 && s.kind == HGroupMoveKind::RankChoiceEjection),
            "observer {observer}"
        );
    }
}

#[test]
fn reviewed_pending_finesse_still_blocks_a_queued_bluff() {
    // p4v0s415 turn 3: Donald owes the blind play for Alice's yellow card.
    let fixture = p4v0s415_reviewed_branch();
    let state = position(fixture, 3);
    let d = deductions_for(&state, DONALD);
    let replay = replay_h_group(&d, HGroupProfile::Max);
    assert!(crate::h_group::bluff::bluff_is_queued(
        &replay.pending_connections,
        DONALD,
        None,
    ));
}

#[test]
fn reviewed_finessed_red_three_cannot_be_promised_by_a_later_three_clue() {
    // User ruling, p4v0s415 #12 (Donald to act): Bob's #7 red clue was a
    // play clue and the red card got negative 3 from Bob's #11 3 clue, so it
    // is red 4. Red 3 must come from Cathy's visible unclued red 3, which is
    // finessed; Cathy's red 2 on #12 answers that red clue, not the 3 clue.
    // Donald's 3 in slot 1 is therefore blue 3, not red 3.
    let fixture = p4v0s415();
    let state = position(fixture, 12);
    let notes = |view: PlayerView| {
        let deductions = LogicalDeductions::new(view).unwrap();
        let inferred = infer_h_group(&deductions, HGroupProfile::Max);
        let note = |card| {
            inferred
                .cards
                .iter()
                .find(|note| note.card == CardId::new(card))
                .unwrap()
                .identities
        };
        (note(17), note(18))
    };
    let view = state.view_for(DONALD).unwrap();
    // Donald's own red hypotheses (red 1 to red 4) settle to red 4 once
    // red 1 and red 2 play and the 3 clue rules out red 3, so he records
    // the same finesse on Cathy's red 3 that everyone else saw on #7.
    let deductions = LogicalDeductions::new(view.clone()).unwrap();
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    assert!(replay.pending_connections.iter().any(|connection| {
        connection.focus == CardId::new(17)
            && connection.cards == [CardId::new(9)]
            && connection.expected == Card::new(Suit::Red, Rank::Three)
            && connection.focus_identity == Card::new(Suit::Red, Rank::Four)
    }));
    let (red, three) = notes(view.clone());
    assert_eq!(
        red,
        IdentitySet::singleton(Card::new(Suit::Red, Rank::Four))
    );
    assert_eq!(
        three,
        IdentitySet::singleton(Card::new(Suit::Blue, Rank::Three))
    );
    // Negative control: without a visible red 3, Donald has no red 4
    // connection to reserve it, so the later 3 clue keeps red 3 possible.
    let mut hidden = view;
    for card in &mut hidden.hands[2] {
        if card.identity == Some(Card::new(Suit::Red, Rank::Three)) {
            card.identity = None;
        }
    }
    let (_, three) = notes(hidden);
    assert!(three.contains(Card::new(Suit::Red, Rank::Three)));
}

#[test]
fn demonstrated_layer_pause_is_not_vetoed_by_generic_play_order() {
    // Reviewed p4v0s415 T10 3s to Donald; at T12 the new b3 play may
    // interrupt the already-demonstrated yellow layer. This tests the
    // permission and downstream forecast, not an unconditional pause rule.
    let fixture = p4v0s415();
    let state = position(fixture, 12);
    let view = state.view_for(state.current_player()).unwrap();
    let deductions = LogicalDeductions::new(view.clone()).unwrap();
    let mut inferred = infer_h_group(&deductions, HGroupProfile::Max);
    let ordered = ordered_playable_cards(&view, &inferred, HGroupProfile::Max);
    for card in [CardId::new(13), CardId::new(18)] {
        assert_eq!(
            crate::h_group::decision::semantic_play_order(
                &view,
                &inferred,
                HGroupProfile::Max,
                card,
                &ordered
            ),
            None
        );
    }
    inferred.demonstrated_connections.clear();
    for card in [CardId::new(13), CardId::new(18)] {
        assert!(
            crate::h_group::decision::semantic_play_order(
                &view,
                &inferred,
                HGroupProfile::Max,
                card,
                &ordered
            )
            .is_some()
        );
    }
    let state = position(fixture, 10);
    let view = state.view_for(state.current_player()).unwrap();
    let (_, projection) = crate::SupportedConvention::HGroup(HGroupProfile::Max)
        .project_symbolic_projection(
            &view,
            Action::Clue {
                target: DONALD,
                clue: Clue::Rank(Rank::Three),
            },
            32,
            &crate::AnalysisControl::default(),
        )
        .unwrap();
    let donald = projection
        .steps
        .iter()
        .find(|step| step.projected.actor == DONALD)
        .unwrap();
    assert_eq!(donald.projected.action, Action::Play(CardId::new(18)));
}

#[test]
fn demonstrated_yellow_layer_is_shared_across_observer_projections() {
    let fixture = p4v0s415();
    for turn in [4, 8, 11, 12] {
        let state = fixture.state_at_turn(turn).unwrap();
        for observer in 0..4 {
            let view = state.view_for(PlayerId::new(observer)).unwrap();
            let (d, r) = PerspectiveProjector::new(&view, HGroupProfile::Max)
                .project(ALICE, PerspectiveDepth::NestedRecipients)
                .unwrap();
            let inferred = infer_h_group_from_replay(&d, r.clone(), HGroupProfile::Max);
            let note = inferred
                .cards
                .iter()
                .find(|n| n.card == CardId::new(2))
                .unwrap();
            assert_eq!(
                note.identities,
                IdentitySet::singleton(Card::new(Suit::Yellow, Rank::Two)),
                "turn={turn} source={observer} clues={:?} signals={:?} pending={:?}",
                r.clues,
                r.signals,
                r.pending_connections
            );
            assert!(!inferred.playable_now.contains(&CardId::new(2)));
            assert!(
                r.pending_connections.iter().any(|connection| {
                    connection.actor == DONALD
                        && connection.focus == CardId::new(2)
                        && connection.expected == Card::new(Suit::Yellow, Rank::One)
                }),
                "the public y1 obligation must remain assigned to Donald"
            );
        }
    }
    let state = position(fixture, 12);
    let view = state.view_for(DONALD).unwrap();
    let outcome = crate::h_group::symbolic_line::project_h_group_line(
        &view,
        HGroupProfile::Max,
        Action::Play(CardId::new(18)),
        32,
    );
    assert_eq!(
        outcome.strikes, 0,
        "b3 continuation must not invent a y1 play from Alice's y2"
    );
}

/// Slot-selection invariants using the reviewed p4v0s415 turn-35 notes.
/// <https://hanabi.github.io/level-18/#the-elimination-finesse>
#[test]
fn elimination_finesse_slot_selection_respects_notes_and_chop_moves() {
    let fixture = p4v0s415_reviewed_branch();
    let state = position(fixture, 35);
    let deductions = actor_deductions(&state);
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    let actor = BOB;
    let select = |moved: &CardSet, excluded: Option<CardId>| {
        elimination_finesse_card(
            actor,
            &replay.hands[1],
            CardId::new(33),
            Card::new(Suit::Purple, Rank::Two),
            &replay.cards.facts,
            moved,
            |card| Some(card) != excluded,
        )
    };
    assert_eq!(select(&CardSet::default(), None), Some(CardId::new(6)));
    assert_eq!(
        select(&[CardId::new(6)].into_iter().collect(), None),
        Some(CardId::new(25))
    );
    assert_eq!(
        select(
            &[CardId::new(6), CardId::new(25), CardId::new(28)]
                .into_iter()
                .collect(),
            None
        ),
        Some(CardId::new(6))
    );
    assert_eq!(
        select(&CardSet::default(), Some(CardId::new(6))),
        Some(CardId::new(25))
    );
}

/// Same reviewed clue: admission, connection proof, and owner agree without
/// granting any special admission score or overriding clue safety.
#[test]
fn elimination_finesse_is_admitted_and_understood_by_its_owner() {
    let fixture = p4v0s415_reviewed_branch();
    let state = position(fixture, 35);
    let view = state.view_for(state.current_player()).unwrap();
    let deductions = LogicalDeductions::new(view.clone()).unwrap();
    let target = DONALD;
    let clue = Clue::Rank(Rank::Three);
    assert!(
        h_group_clue_candidates(&deductions, HGroupProfile::Max)
            .iter()
            .any(|candidate| candidate.action == Action::Clue { target, clue })
    );
    assert_eq!(
        prospective_clue_hazard(
            &view,
            HGroupProfile::Max,
            target,
            CardId::new(33),
            clue,
            &[CardId::new(33)],
            false
        ),
        None
    );
    let interpretation = prospective_clue_primary_interpretation(
        &view,
        HGroupProfile::Max,
        target,
        clue,
        &[CardId::new(33)],
    )
    .unwrap();
    assert!(interpretation.hypotheses.iter().any(|hypothesis| {
        hypothesis.connection_steps.iter().any(|step| {
            step.actor == BOB
                && step.cards == [CardId::new(6)]
                && step.expected == Card::new(Suit::Purple, Rank::Two)
        })
    }));
    let after = position(fixture, 36);
    let owner = deductions_for(&after, BOB);
    assert_eq!(
        infer_h_group(&owner, HGroupProfile::Max)
            .connection
            .map(|connection| connection.card),
        Some(CardId::new(6))
    );
}

#[test]
fn three_bluff_does_not_chop_move_recipient_cards() {
    // Human-reviewed p4v0s415 turn 30 is a 3 Bluff, not a Trash Chop Move.
    // #18's historical rank-3 promise cannot account for p3 after #18 played b3.
    // https://hanabi.github.io/level-13/#the-3-bluff
    let fixture = p4v0s415_before_turn27();
    for turn in [30, 31, 39] {
        let state = fixture.state_at_turn(turn).unwrap();
        for observer in 0..4 {
            let deductions = deductions_for(&state, PlayerId::new(observer));
            let inferred = infer_h_group(&deductions, HGroupProfile::Max);
            assert!(
                !inferred.signals.iter().any(|signal| {
                    signal.turn == 29
                        && matches!(
                            signal.kind,
                            HGroupMoveKind::ChopMove | HGroupMoveKind::TrashChopMove
                        )
                }),
                "turn {turn}, observer {observer}: {:#?}",
                inferred.signals
            );
            assert!(
                !inferred.signals.iter().any(|signal| {
                    signal.turn == 30 && signal.kind == HGroupMoveKind::TimeTravelChopMove
                }),
                "the blind play secures p3; it is not a zero-value Time Travel Chop Move: turn {turn}, observer {observer}"
            );
        }
    }
}

#[test]
fn turn_thirty_one_bluff_keeps_secured_duplicate_playable() {
    // Reviewed p4v0s415 turn 31: Cathy blind-plays g4 although Alice's
    // other g4 is already secured. Both p2s are visible in Bob's hand.
    // https://hanabi.github.io/level-13/#the-3-bluff
    let fixture = p4v0s415_before_turn27();
    let state = position(fixture, 31);
    let view = state.view_for(state.current_player()).unwrap();
    let deductions = LogicalDeductions::new(view.clone()).unwrap();
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    let newest = inferred
        .cards
        .iter()
        .find(|card| card.card == CardId::new(32))
        .unwrap();
    assert!(
        newest
            .identities
            .contains(Card::new(Suit::Green, Rank::Four)),
        "{newest:#?}"
    );
    assert_eq!(newest.promised_identity, None, "no unseen p2 exists");
    assert_eq!(newest.play_obligation, Some(HGroupPlayObligation::Forced));
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .expect("the owner's hand must admit a consistent world");
    assert_eq!(analysis.planner.best_action, Action::Play(CardId::new(32)));
}

#[test]
fn resolved_three_bluff_does_not_create_hesitation_play() {
    // Branch from reviewed p4v0s415 turn 30. A disconnected g4 establishes
    // a 3 Bluff; Donald can discard while his saved 3 remains unplayable.
    // This asserts interpretation, not that the alternative is optimal.
    // https://hanabi.github.io/level-13/#the-3-bluff
    let fixture = p4v0s415_before_turn27();
    let mut state = position(fixture, 30);
    for action in [
        Action::Clue {
            target: DONALD,
            clue: Clue::Rank(Rank::Three),
        },
        Action::Play(CardId::new(32)),
        Action::Discard(CardId::new(21)),
    ] {
        state.apply(action).unwrap();
    }
    let deductions = deductions_for(&state, ALICE);
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    assert!(
        inferred
            .signals
            .iter()
            .any(|signal| { signal.turn == 30 && signal.kind == HGroupMoveKind::Bluff })
    );
    assert!(
        !inferred.signals.iter().any(|signal| {
            signal.turn == 31 && signal.kind == HGroupMoveKind::HesitationBlindPlay
        }),
        "a resolved Bluff does not imply a missing p2: {inferred:#?}"
    );
}

#[test]
fn move_thirty_bluff_must_not_touch_played_purple_one() {
    // User-reviewed p4v0s415 turn 30: purple would newly touch Donald's
    // p3 #33 AND p1 #26, although p1 #19 already played on turn 21.
    // https://hanabi.github.io/beginner/good-touch-principle/
    let fixture = p4v0s415_before_turn27();
    let state = position(fixture, 30);
    let view = state.view_for(state.current_player()).unwrap();
    assert_eq!(view.play_stacks[Suit::Purple.index()].len(), 1);
    assert_eq!(
        view.identity(CardId::new(26)),
        Some(Card::new(Suit::Purple, Rank::One))
    );
    let deductions = LogicalDeductions::new(view).unwrap();
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let clue = |clue| Action::Clue {
        target: DONALD,
        clue,
    };
    assert!(
        candidates
            .iter()
            .all(|candidate| candidate.action != clue(Clue::Suit(Suit::Purple))),
        "a Bluff cannot waive Good Touch for its collateral p1: {candidates:#?}"
    );
    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.action == clue(Clue::Rank(Rank::Three))),
        "the clean rank-3 alternative must remain available"
    );
}

#[test]
fn move_eight_keeps_a_loaded_clue_in_superposition() {
    let fixture = p4v0s415_reviewed_branch();
    let state = position(fixture, 8);
    let deductions = actor_deductions(&state);
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    let red_focus = inferred
        .cards
        .iter()
        .find(|note| note.card == CardId::new(17))
        .expect("Donald tracks the newly red-clued card");

    assert!(
        red_focus.identities.len() > 1 && !inferred.playable_now.contains(&CardId::new(17)),
        "the newer red clue remains direct/delayed while Donald owes the older yellow-1 connection: {inferred:#?}",
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(14))),
        "the older blind-play obligation remains mandatory: inference={inferred:#?}; candidates={:#?}",
        h_group_clue_candidates(&deductions, HGroupProfile::Max),
    );
}

#[test]
fn move_ten_admits_the_direct_rank_three_play_clue() {
    let fixture = p4v0s415_reviewed_branch();
    let state = position(fixture, 10);
    let view = state
        .view_for(state.current_player())
        .expect("Bob has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let expected = Action::Clue {
        target: DONALD,
        clue: Clue::Rank(Rank::Three),
    };
    let hazard = prospective_clue_hazard(
        deductions.view(),
        HGroupProfile::Max,
        DONALD,
        CardId::new(18),
        Clue::Rank(Rank::Three),
        &[CardId::new(18)],
        true,
    );
    let mut after = state.clone();
    after
        .apply(expected)
        .expect("rank 3 is a legal game action");
    let recipient_deductions = deductions_for(&after, DONALD);
    let recipient_replay = replay_h_group(&recipient_deductions, HGroupProfile::Max);
    let recipient_inferred = infer_h_group(&recipient_deductions, HGroupProfile::Max);

    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.action == expected),
        "rank 3 to Donald remains a direct play clue; hazard={hazard:#?}; recipient clue={:#?}; recipient card={:#?}; pending={:#?}; candidates={candidates:#?}",
        recipient_replay.clues.last(),
        recipient_inferred
            .cards
            .iter()
            .find(|card| card.card == CardId::new(18)),
        replay.pending_connections,
    );
}

#[test]
fn move_seven_is_a_fix_of_the_promised_red_one() {
    let fixture = p4v0s415_reviewed_branch();
    let before = position(fixture, 7);
    let before_deductions = actor_deductions(&before);
    let before_replay = replay_h_group(&before_deductions, HGroupProfile::Max);
    let after = position(fixture, 8);
    for observer in [ALICE, DONALD] {
        let after_deductions = deductions_for(&after, observer);
        let after_replay = replay_h_group(&after_deductions, HGroupProfile::Max);

        assert!(
            after_replay
                .signals
                .at_turn(6, HGroupMoveKind::FixClue)
                .any(|signal| signal.cards.contains(&CardId::new(3))),
            "green to Alice must fix the red-1 promise on #3 for observer {observer:?}; before pending={:#?}; after pending={:#?}; after signals={:#?}",
            before_replay.pending_connections,
            after_replay.pending_connections,
            after_replay.signals,
        );
    }
}

// Reviewed p4v0s415 T7 is a Fix of Alice's promised r1 (#3), not
// a new green Play Clue. A nested observer cannot see Alice's unknown green
// face, but the immediate repair still explains the preceding loaded clue.
#[test]
fn reviewed_hidden_fix_survives_nested_perspectives() {
    let fixture = p4v0s415();
    for turn in [7, 12, 13] {
        let state = fixture.state_at_turn(turn).unwrap();
        for source in [ALICE, DONALD] {
            let view = state.view_for(source).unwrap();
            let (d, r) = PerspectiveProjector::new(&view, HGroupProfile::Max)
                .project(BOB, PerspectiveDepth::NestedRecipients)
                .unwrap();
            assert!(
                r.cards.facts.fixed_cards().contains(&CardId::new(3)),
                "turn={turn} source={source:?}"
            );
            assert!(
                !r.pending_connections
                    .iter()
                    .any(|c| c.focus == CardId::new(3))
            );
            if source == ALICE {
                assert_eq!(
                    d.view().identity(CardId::new(3)),
                    None,
                    "recognizing the Fix must not assign its hypothetical face"
                );
            }
        }
    }
    // A different legal clue after the same loaded clue does not repair #3.
    let mut state = position(fixture, 7);
    state
        .apply(Action::Clue {
            target: DONALD,
            clue: Clue::Suit(Suit::Blue),
        })
        .unwrap();
    let view = state.view_for(ALICE).unwrap();
    let (_, r) = PerspectiveProjector::new(&view, HGroupProfile::Max)
        .project(BOB, PerspectiveDepth::NestedRecipients)
        .unwrap();
    assert!(!r.cards.facts.fixed_cards().contains(&CardId::new(3)));
}

#[test]
fn reviewed_load_clue_rewinds_priority_before_good_touch() {
    // T13 Alice loads Bob's off-finesse-position b4 after Donald's paused b3.
    let fixture = p4v0s415();
    let state = position(fixture, 13);
    let d = actor_deductions(&state);
    let target = BOB;
    let touched = [CardId::new(4)];
    let before = TeamConventionSnapshot::new(d.view().clone(), HGroupProfile::Max)
        .projection(target)
        .unwrap();
    assert!(
        before
            .replay
            .cards
            .facts
            .active_priority()
            .contains(&CardId::new(7))
    );
    assert_eq!(
        before.replay.cards.facts.known_identity(CardId::new(7)),
        Some(Card::new(Suit::Blue, Rank::Four))
    );
    for clue in [Clue::Suit(Suit::Blue), Clue::Rank(Rank::Four)] {
        let snapshot = crate::h_group::prospective::compiled_prospective_clue(
            d.view(),
            HGroupProfile::Max,
            target,
            clue,
            &touched,
        )
        .unwrap();
        let bob = snapshot.projection(target).unwrap();
        assert!(
            !bob.replay
                .cards
                .facts
                .active_priority()
                .contains(&CardId::new(7))
        );
        assert!(
            !bob.replay
                .cards
                .facts
                .identity_claims()
                .iter()
                .any(|claim| claim.source == HGroupMoveKind::Priority
                    && claim.cards.contains(&CardId::new(7)))
        );
        assert!(
            bob.inferred.playable_now.contains(&touched[0]),
            "clue={clue:?} note={:?} clues={:?}",
            bob.inferred.cards,
            bob.inferred.clues.last()
        );
        assert!(!bob.inferred.playable_now.contains(&CardId::new(7)));
        assert_eq!(
            crate::h_group::prospective::prospective_clue_hazard(
                d.view(),
                HGroupProfile::Max,
                target,
                touched[0],
                clue,
                &touched,
                true
            ),
            None
        );
        assert!(
            h_group_clue_candidates(&d, HGroupProfile::Max)
                .iter()
                .any(|c| c.action == Action::Clue { target, clue })
        );
    }
}

#[test]
fn reviewed_direct_play_clue_does_not_reinterpret_an_older_blind_response() {
    // Hypothetical purple-to-Alice alternative at reviewed p4v0s415 T10.
    // Cathy already owes r2 for Donald's older red clue. Alice's visible p1
    // neither requires a Bluff nor provides a Double Bluff connection.
    let fixture = p4v0s415();
    let mut state = position(fixture, 10);
    state
        .apply(Action::Clue {
            target: ALICE,
            clue: Clue::Suit(Suit::Purple),
        })
        .unwrap();
    state.apply(Action::Play(CardId::new(11))).unwrap();
    let d = deductions_for(&state, DONALD);
    let notes = infer_h_group(&d, HGroupProfile::Max);
    assert!(
        !notes.signals.iter().any(|s| s.turn == 10
            && matches!(s.kind, HGroupMoveKind::Bluff | HGroupMoveKind::DoubleBluff))
    );
    assert!(!notes.playable_now.contains(&CardId::new(18)));
}

#[test]
fn reviewed_opening_clued_play_is_not_a_bluff_response() {
    let fixture = p4v0s415();
    // Cathy already knows g1 from T1. Bob's T2 yellow cannot Bluff that
    // clued card; Donald's actual finesse position remains the truthful line.
    for turn in [2, 3, 12] {
        let state = fixture.state_at_turn(turn).unwrap();
        for observer in 0..4 {
            let d = deductions_for(&state, PlayerId::new(observer));
            let r = replay_h_group(&d, HGroupProfile::Max);
            assert!(
                !r.signals.iter().any(|signal| signal.turn == 1
                    && signal.kind == HGroupMoveKind::Bluff
                    && signal.cards.contains(&CardId::new(8))),
                "turn={turn} observer={observer}"
            );
        }
    }
}

#[test]
fn reviewed_four_clue_does_not_invent_a_second_red_five_in_a_draw() {
    let fixture = p4v0s415();
    let state = position(fixture, 16);
    let view = state.view_for(state.current_player()).unwrap();
    let (_, projection) = crate::SupportedConvention::HGroup(HGroupProfile::Max)
        .project_symbolic_projection(
            &view,
            Action::Clue {
                target: ALICE,
                clue: Clue::Rank(Rank::Four),
            },
            32,
            &crate::AnalysisControl::default(),
        )
        .unwrap();
    assert!(
        projection
            .steps
            .iter()
            .any(|step| step.projected.action == Action::Play(CardId::new(23))),
        "Cathy's r5 must not be blocked by an impossible duplicate in an unknown draw: {projection:?}"
    );
}

#[test]
fn reviewed_finesse_commits_green_three_but_direct_green_leaves_it_waiting() {
    // User-reviewed p4v0s415 T16, 2026-09-28. Both hypothetical branches
    // preserve Donald's hidden hand and leave all subsequent draws unknown.
    let fixture = p4v0s415();
    let state = position(fixture, 16);
    let source = state.view_for(DONALD).unwrap();
    for finesse in [true, false] {
        let after = if finesse {
            let clue = ProspectiveTransition::clue_by(
                &source,
                DONALD,
                ALICE,
                Clue::Rank(Rank::Four),
                &[CardId::new(3)],
            );
            ProspectiveTransition::discard(
                &clue,
                ALICE,
                CardId::new(0),
                Card::new(Suit::Blue, Rank::One),
            )
        } else {
            let played = ProspectiveTransition::successful_play(
                &source,
                DONALD,
                CardId::new(17),
                Card::new(Suit::Red, Rank::Four),
            );
            ProspectiveTransition::clue_by(
                &played,
                ALICE,
                BOB,
                Clue::Suit(Suit::Green),
                &[CardId::new(7), CardId::new(22)],
            )
        };
        let after = ProspectiveTransition::successful_play(
            &after,
            BOB,
            CardId::new(22),
            Card::new(Suit::Green, Rank::Two),
        );
        let (d, r) = PerspectiveProjector::new(&after, HGroupProfile::Max)
            .project(BOB, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let notes = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
        assert_eq!(
            notes.playable_now.contains(&CardId::new(7)),
            finesse,
            "{notes:?}"
        );
        assert!(d.view().hands[1].iter().all(|card| card.identity.is_none()));
        assert!(
            after
                .hands
                .iter()
                .flatten()
                .filter(|card| card.id.index() >= 24)
                .all(|card| card.identity.is_none())
        );
    }
}

#[test]
fn reviewed_known_playable_discard_from_fully_clued_hand_transfers() {
    // p4v0s415 T29: the user discards Alice's known g4 and Cathy plays
    // the transferred g4 on T31. A fully clued hand does not turn this
    // voluntary transfer into a sacrifice of an unplayable future card.
    let fixture = p4v0s415();
    let green_four = Card::new(Suit::Green, Rank::Four);
    let source = position(fixture, 28).view_for(DONALD).unwrap();
    let clued = ProspectiveTransition::clue_by(
        &source,
        DONALD,
        ALICE,
        Clue::Rank(Rank::Five),
        &[CardId::new(24), CardId::new(27)],
    );
    let discarded = ProspectiveTransition::discard(&clued, ALICE, CardId::new(3), green_four);
    let projected = ProspectiveTransition::successful_play(
        &discarded,
        BOB,
        CardId::new(28),
        Card::new(Suit::Yellow, Rank::Three),
    );
    for view in [position(fixture, 31).view_for(DONALD).unwrap(), projected] {
        for observer in [ALICE, CATHY, DONALD] {
            let (deductions, replay) = PerspectiveProjector::new(&view, HGroupProfile::Max)
                .project(observer, PerspectiveDepth::NestedRecipients)
                .unwrap();
            let inferred = infer_h_group_from_replay(&deductions, replay, HGroupProfile::Max);
            let signals = inferred
                .signals
                .iter()
                .filter(|s| s.turn == 28)
                .collect::<Vec<_>>();
            assert!(
                !signals
                    .iter()
                    .any(|s| s.kind == HGroupMoveKind::SacrificeDiscard),
                "{observer:?}: {signals:?}"
            );
            assert!(
                signals
                    .iter()
                    .any(|s| s.kind == HGroupMoveKind::GentlemansDiscard
                        && s.target == Some(CATHY)
                        && s.cards == [CardId::new(32)]),
                "{observer:?}: {signals:?}"
            );
            if observer == CATHY {
                assert!(inferred.playable_now.contains(&CardId::new(32)));
                assert!(
                    deductions.view().hands[2]
                        .iter()
                        .all(|card| card.identity.is_none())
                );
            }
        }
    }
}

#[test]
fn reviewed_duplicate_collateral_uses_leftmost_play_before_trash() {
    // p4v0s415 T32, user review: purple to Alice secures p3, leaving
    // Bob's two collateral purples inferred as p4. The newer real p4
    // plays before the older duplicate p2; playing it makes both trash.
    let fixture = p4v0s415();
    for completed in [35, 37, 41] {
        let view = fixture
            .state_at_turn(completed)
            .unwrap()
            .view_for(BOB)
            .unwrap();
        let d = LogicalDeductions::new(view).unwrap();
        let inferred = infer_h_group(&d, HGroupProfile::Max);
        assert_ne!(
            crate::h_group::decision::convention_known_trash_discard(d.view(), &inferred),
            Some(CardId::new(34)),
            "same-clue peer is not independent evidence of a spare p4 at {completed}"
        );
        if completed == 37 {
            assert_eq!(
                select_h_group_action(&d, HGroupProfile::Max),
                Some(Action::Discard(CardId::new(25)))
            );
            // Counterfactual independent identification is sufficient: the
            // restriction concerns shared inference, not every duplicate.
            let mut identified = d.view().clone();
            identified.hands[1]
                .iter_mut()
                .find(|card| card.id == CardId::new(6))
                .unwrap()
                .clues
                .add_positive_clue(Clue::Rank(Rank::Four));
            assert_eq!(
                crate::h_group::decision::convention_known_trash_discard(&identified, &inferred),
                Some(CardId::new(34))
            );
        }
    }
    let state = position(fixture, 42);
    let view = state.view_for(BOB).unwrap();
    assert!(view.hands[1].iter().all(|card| card.identity.is_none()));
    let d = LogicalDeductions::new(view).unwrap();
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    for card in [CardId::new(6), CardId::new(34)] {
        assert_eq!(
            inferred
                .cards
                .iter()
                .find(|note| note.card == card)
                .unwrap()
                .identities,
            IdentitySet::singleton(Card::new(Suit::Purple, Rank::Four))
        );
    }
    assert_eq!(
        crate::h_group::decision::preferred_due_play_card(d.view(), &inferred, HGroupProfile::Max),
        Some(CardId::new(34))
    );
    let after = position(fixture, 43).view_for(BOB).unwrap();
    let d = LogicalDeductions::new(after).unwrap();
    assert!(
        !infer_h_group(&d, HGroupProfile::Max)
            .playable_now
            .contains(&CardId::new(6))
    );
}

#[test]
fn opening_delayed_play_clue_stays_in_superposition_until_the_finesse_is_demonstrated() {
    let yellow_one = Card::new(Suit::Yellow, Rank::One);
    let yellow_two = Card::new(Suit::Yellow, Rank::Two);
    let unresolved = IdentitySet::singleton(yellow_one).union(IdentitySet::singleton(yellow_two));

    for turn in [2, 3] {
        let state = p4v0s415_reviewed_branch()
            .state_at_turn(turn)
            .expect("fixture prefix is legal");
        let view = state.view_for(ALICE).expect("Alice has a view");
        let deductions = LogicalDeductions::new(view).expect("valid deductions");
        let inferred = infer_h_group(&deductions, HGroupProfile::Max);
        let focus = inferred
            .cards
            .iter()
            .find(|note| note.card == CardId::new(2))
            .expect("Alice's yellow-clued focus has a convention note");

        assert_eq!(
            focus.identities, unresolved,
            "before Donald blind-plays, the clue can still mean direct yellow 1 or delayed yellow 2 at turn {turn}"
        );
    }

    let demonstrated = position(p4v0s415_reviewed_branch(), 5);
    let deductions = deductions_for(&demonstrated, ALICE);
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    let focus = inferred
        .cards
        .iter()
        .find(|note| note.card == CardId::new(2))
        .expect("Alice's yellow-clued focus has a convention note");

    assert_eq!(focus.identities, IdentitySet::singleton(yellow_two));
}

#[test]
fn proven_layered_yellow_line_eliminates_yellow_one_from_the_new_focus() {
    let expected = IdentitySet::singleton(Card::new(Suit::Yellow, Rank::Three));

    for turn in [5, 6, 7, 8] {
        let state = p4v0s415_reviewed_branch()
            .state_at_turn(turn)
            .expect("fixture prefix is legal");
        let deductions = deductions_for(&state, CATHY);
        let replay = replay_h_group(&deductions, HGroupProfile::Max);
        let inferred = infer_h_group_from_replay(&deductions, replay.clone(), HGroupProfile::Max);
        let focus = inferred
            .cards
            .iter()
            .find(|note| note.card == CardId::new(16))
            .expect("Cathy's yellow-clued focus has a convention note");

        assert_eq!(
            focus.identities, expected,
            "Donald already owns the demonstrated yellow-1 promise and Alice owns yellow 2, so Good Touch makes Cathy's new yellow focus exactly yellow 3 at turn {turn}; replay={replay:#?}"
        );
        assert_eq!(focus.identity_status, HGroupIdentityStatus::Settled);
        assert!(
            !inferred.playable_now.contains(&CardId::new(16)),
            "yellow 3 remains delayed until its promised predecessors play at turn {turn}; clues={:#?}",
            replay.clues
        );
    }
}

#[test]
fn move_33_does_not_treat_an_ungotten_card_as_a_green_five() {
    let state = position(p4v0s415_reviewed_branch(), 33);
    let actor = state.current_player();
    let view = state.view_for(actor).expect("current player has a view");
    let deductions = LogicalDeductions::new(view.clone()).expect("valid deductions");
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);

    assert_eq!(
        ordered_playable_cards(&view, &inferred, HGroupProfile::Max),
        vec![CardId::new(27), CardId::new(3)]
    );
}

#[test]
fn move_35_prefers_rank_three_to_donald() {
    // User ruling (docs/replay-reviews/p4v0s415.json,
    // t35-branch-low-future-efficiency-prefers-tempo): future efficiency is
    // 0.31, so the extra Elimination Finesse of 4 to Alice is not needed and
    // the tempo of 3 to Donald matters more.
    let state = position(p4v0s415_reviewed_branch(), 35);
    let view = state
        .view_for(state.current_player())
        .expect("current player has a view");
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig {
            objective: crate::PlanningObjective::PerfectScore,
            ..crate::PlannerConfig::default()
        },
    )
    .expect("fixture position is analyzable");
    assert_eq!(
        analysis.planner.best_action,
        Action::Clue {
            target: DONALD,
            clue: Clue::Rank(Rank::Three),
        },
        "roots={:#?}",
        analysis.planner.root_actions
    );
}

#[test]
fn move_35_uses_the_oldest_matching_elimination_note() {
    let replay_fixture = p4v0s415_reviewed_branch();
    let state = position(replay_fixture, 35);
    let actor = state.current_player();
    let view = state.view_for(actor).expect("current player has a view");
    let deductions = LogicalDeductions::new(view.clone()).expect("valid deductions");
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    let purple_two = Card::new(Suit::Purple, Rank::Two);
    let notes = replay
        .signals
        .iter()
        .rev()
        .find(|signal| {
            signal.kind == HGroupMoveKind::Elimination
                && signal.target == Some(BOB)
                && signal.identity == Some(purple_two)
        })
        .expect("discarded purple 2 creates elimination notes");
    assert_eq!(
        notes.cards,
        [CardId::new(6), CardId::new(25), CardId::new(28)]
    );
    assert!(!notes.cards.contains(&CardId::new(38)));

    let clue = Action::Clue {
        target: DONALD,
        clue: Clue::Rank(Rank::Three),
    };
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    assert!(
        candidates.iter().any(|candidate| candidate.action == clue),
        "rank 3 must use James's oldest purple-2 elimination note: {candidates:#?}"
    );

    let after_clue = position(replay_fixture, 36);
    let james_deductions = deductions_for(&after_clue, BOB);
    let james_inferences = infer_h_group(&james_deductions, HGroupProfile::Max);
    assert_eq!(
        james_inferences.connection,
        Some(HGroupConnection {
            card: CardId::new(6),
            identity: purple_two,
            kind: HGroupConnectionKind::Finesse,
            focus: CardId::new(33),
        })
    );
    assert!(james_inferences.signals.iter().any(|signal| {
        signal.kind == HGroupMoveKind::EliminationFinesse
            && signal.cards == [CardId::new(6)]
            && signal.identity == Some(purple_two)
    }));

    let after_connector = position(replay_fixture, 39);
    let libster_deductions = deductions_for(&after_connector, DONALD);
    let libster_inferences = infer_h_group(&libster_deductions, HGroupProfile::Max);
    assert!(libster_inferences.playable_now.contains(&CardId::new(33)));
}

#[test]
fn move_36_compares_purple_and_four_after_good_touch_closure() {
    let state = position(p4v0s415_reviewed_branch(), 36);
    let actor = state.current_player();
    let view = state.view_for(actor).expect("current player has a view");
    let deductions = LogicalDeductions::new(view.clone()).expect("valid deductions");
    let purple = Action::Clue {
        target: ALICE,
        clue: Clue::Suit(Suit::Purple),
    };
    let four = Action::Clue {
        target: ALICE,
        clue: Clue::Rank(Rank::Four),
    };
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let score = |action| {
        candidates
            .iter()
            .find(|candidate| candidate.action == action)
            .unwrap_or_else(|| panic!("missing candidate {action:?}: {candidates:#?}"))
            .score()
    };

    assert_eq!(
        score(purple),
        score(four) + 1,
        "both clues secure purple 4 and the automatic purple 5; only the color tie-break remains: {candidates:#?}"
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(purple),
        "purple must beat rank 4 once redundant Good Touch deductions are normalized: {candidates:#?}"
    );
}

#[test]
fn move_41_plays_the_promised_purple_four_after_the_connection() {
    let state = position(p4v0s415_reviewed_branch(), 41);
    let actor = state.current_player();
    let deductions = deductions_for(&state, actor);
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    assert!(
        inferred.playable_now.contains(&CardId::new(34)),
        "purple 4 should become playable after its connector: {inferred:#?}"
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(34)))
    );
}

#[test]
fn move_45_plays_the_automatic_good_touch_purple_five() {
    let state = position(p4v0s415_reviewed_branch(), 45);
    let actor = state.current_player();
    let deductions = deductions_for(&state, actor);
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    let purple_five = inferred
        .cards
        .iter()
        .find(|note| note.card == CardId::new(24))
        .expect("the older purple card retains its Good Touch note");

    assert_eq!(
        purple_five.identities,
        IdentitySet::singleton(Card::new(Suit::Purple, Rank::Five))
    );
    assert!(inferred.playable_now.contains(&CardId::new(24)));
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(24)))
    );
}

#[test]
fn final_move_exhausts_all_worlds_before_the_last_draw() {
    let replay = p4v0s415_reviewed_branch();
    let state = position(replay, 46);
    let actor = state.current_player();
    let view = state.view_for(actor).expect("the actor has a legal view");
    assert!(
        view.deck_size > 1,
        "the old exact-search gate would reject this position"
    );

    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig {
            objective: crate::PlanningObjective::PerfectScore,
            ..crate::PlannerConfig::default()
        },
    )
    .expect("the final position is analyzable");
    assert_eq!(analysis.planner.phase, crate::PlannerPhase::Exact);
    assert!(analysis.planner.world_count.is_exact());
    assert_eq!(
        analysis.planner.best_action,
        replay_action_at_turn(replay, 45)
    );
    let exact = analysis
        .planner
        .root_actions
        .iter()
        .find(|evaluation| evaluation.action == analysis.planner.best_action)
        .and_then(|evaluation| evaluation.exact)
        .expect("the selected play has an exact terminal proof");
    assert_eq!(exact.worlds, analysis.planner.world_count.worlds());
    assert_eq!(exact.perfect_worlds, exact.worlds);
    assert_eq!(exact.score_sum, 25 * exact.worlds);
    assert_eq!(exact.strikeout_worlds, 0);
}

#[test]
fn move_43_prefers_the_final_play_clue_with_known_trash_collateral() {
    let replay_fixture = p4v0s415_reviewed_branch();
    let state = position(replay_fixture, 43);
    let actor = state.current_player();
    let view = state.view_for(actor).expect("current player has a view");
    let deductions = LogicalDeductions::new(view).expect("valid deductions");
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    let own_note = inferred
        .cards
        .iter()
        .find(|note| note.card == CardId::new(29))
        .expect("NoMercy's oldest card has a logical domain");
    assert!(own_note.identities.len() > 1, "#29's identity is unknown");
    assert!(
        own_note
            .identities
            .iter()
            .all(|identity| is_convention_trash(
                deductions.view(),
                identity,
                &inferred.clued_or_promised(),
                &inferred.cards,
            )),
        "every remaining identity in NoMercy's hand is nevertheless trash"
    );

    let green = Action::Clue {
        target: BOB,
        clue: Clue::Suit(Suit::Green),
    };
    let five = Action::Clue {
        target: BOB,
        clue: Clue::Rank(Rank::Five),
    };
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let score = |action| {
        candidates
            .iter()
            .find(|candidate| candidate.action == action)
            .unwrap_or_else(|| panic!("missing candidate {action:?}: {candidates:#?}"))
            .score()
    };
    assert!(
        score(green) > score(five),
        "green adds a known-trash card while rank 5 only gives the play: {candidates:#?}"
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(green)
    );

    let after_green = position(replay_fixture, 44);
    let james = BOB;
    let james_deductions = deductions_for(&after_green, james);
    let james_inferred = infer_h_group(&james_deductions, HGroupProfile::Max);
    assert!(james_inferred.playable_now.contains(&CardId::new(44)));
    let green_one = james_inferred
        .cards
        .iter()
        .find(|note| note.card == CardId::new(40))
        .expect("the other green card has a convention note");
    assert!(green_one.identities.iter().all(|identity| {
        is_convention_trash(
            james_deductions.view(),
            identity,
            &james_inferred.clued_or_promised(),
            &james_inferred.cards,
        )
    }));
}

#[test]
fn rejects_no_value_five_fill_in_before_move_32() {
    let state = position(p4v0s415_reviewed_branch(), 32);
    let actor = state.current_player();
    let view = state.view_for(actor).expect("current player has a view");
    let deductions = LogicalDeductions::new(view.clone()).expect("valid deductions");
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    assert!(
        candidates.iter().all(|candidate| {
            candidate.action
                != (Action::Clue {
                    target: ALICE,
                    clue: Clue::Rank(Rank::Five),
                })
        }),
        "an already-playing blue 5 plus a non-playable purple 5 has no clue value: {candidates:#?}"
    );

    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig {
            objective: crate::PlanningObjective::PerfectScore,
            ..crate::PlannerConfig::default()
        },
    )
    .expect("fixture position is analyzable");
    assert_eq!(
        analysis.planner.best_action,
        Action::Discard(CardId::new(21))
    );
}

#[test]
fn recognizes_expert_replay_opening_playable_chop() {
    let state = position(p4v0s415_reviewed_branch(), 1);
    let deductions = actor_deductions(&state);
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Clue {
            target: CATHY,
            clue: Clue::Suit(Suit::Green),
        })
    );
}

#[test]
fn recognizes_expert_replay_layered_reverse_finesse() {
    let state = position(p4v0s415_reviewed_branch(), 2);
    let view = state
        .view_for(state.current_player())
        .expect("current player exists");
    let hazard = prospective_clue_hazard(
        &view,
        HGroupProfile::Max,
        ALICE,
        CardId::new(2),
        Clue::Suit(Suit::Yellow),
        &[CardId::new(2)],
        true,
    );
    assert_eq!(hazard, None);

    let deductions = LogicalDeductions::new(view).expect("valid deductions");
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Clue {
            target: ALICE,
            clue: Clue::Suit(Suit::Yellow),
        })
    );
}

#[test]
fn recognizes_expert_replay_queued_yellow_three() {
    let state = position(p4v0s415_reviewed_branch(), 5);
    let view = state
        .view_for(state.current_player())
        .expect("current player exists");
    let hazard = prospective_clue_hazard(
        &view,
        HGroupProfile::Max,
        CATHY,
        CardId::new(16),
        Clue::Suit(Suit::Yellow),
        &[CardId::new(10), CardId::new(16)],
        true,
    );
    let after = prospective_clue_view(
        &view,
        CATHY,
        Clue::Suit(Suit::Yellow),
        &[CardId::new(10), CardId::new(16)],
    );
    let (recipient, recipient_replay) = projected_h_group_replay(&after, HGroupProfile::Max, CATHY)
        .expect("recipient projection succeeds");
    let recipient_inferred =
        infer_h_group_from_replay(&recipient, recipient_replay.clone(), HGroupProfile::Max);
    assert_eq!(
        hazard,
        None,
        "signals={:?}; inferred={recipient_inferred:#?}; replay={recipient_replay:#?}",
        prospective_clue_signal_kinds(
            &view,
            HGroupProfile::Max,
            CATHY,
            Clue::Suit(Suit::Yellow),
            &[CardId::new(10), CardId::new(16)],
        )
    );

    let deductions = LogicalDeductions::new(view).expect("valid deductions");
    let convention = crate::SupportedConvention::HGroup(HGroupProfile::Max).analyze(&deductions);
    let expected = Action::Clue {
        target: CATHY,
        clue: Clue::Suit(Suit::Yellow),
    };
    assert!(
        convention
            .actions
            .iter()
            .any(|candidate| candidate.action == expected),
        "the queued yellow-3 clue must be admitted; rejected={:#?}",
        convention.rejected_actions,
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(expected)
    );
}

#[test]
fn out_of_order_fix_accepts_both_clues_and_prefers_color() {
    let state = position(p4v0s415_reviewed_branch(), 7);
    let deductions = actor_deductions(&state);
    let green = Action::Clue {
        target: ALICE,
        clue: Clue::Suit(Suit::Green),
    };
    let four = Action::Clue {
        target: ALICE,
        clue: Clue::Rank(Rank::Four),
    };
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    assert!(
        candidates.iter().any(|candidate| candidate.action == green),
        "green must be a valid Fix: {candidates:#?}"
    );
    assert!(
        candidates.iter().any(|candidate| candidate.action == four),
        "rank 4 must remain a valid Fix: {candidates:#?}"
    );
    let replay = replay_h_group_inner(
        &deductions,
        HGroupProfile::Max,
        PerspectiveDepth::ObserverOnly,
        false,
    );
    let green_information = convention_information_value(
        deductions.view(),
        HGroupProfile::Max,
        &replay,
        ALICE,
        Clue::Suit(Suit::Green),
        &[CardId::new(3)],
    );
    let four_information = convention_information_value(
        deductions.view(),
        HGroupProfile::Max,
        &replay,
        ALICE,
        Clue::Rank(Rank::Four),
        &[CardId::new(3)],
    );
    assert_eq!(green_information.promised_action_certainty, 1);
    assert_eq!(
        green_information.promised_action_certainty,
        four_information.promised_action_certainty
    );
    assert!(green_information.future_clue_savings > 0);
    assert_eq!(
        green_information.future_clue_savings,
        four_information.future_clue_savings
    );
    assert!(
        green_information.weighted_eliminations > four_information.weighted_eliminations,
        "green's negative information must be more relevant to likely future play: green={green_information:?}, four={four_information:?}"
    );
    assert!(
        green_information > four_information,
        "green must win on convention-aware negative information, not only the color tie-break: green={green_information:?}, four={four_information:?}"
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(green)
    );
}

#[test]
fn recognizes_expert_replay_play_after_out_of_order_fix() {
    let before_fix = position(p4v0s415_reviewed_branch(), 7);
    let before_fix = deductions_for(&before_fix, ALICE);
    let before_fix = replay_h_group_inner(
        &before_fix,
        HGroupProfile::Max,
        PerspectiveDepth::ObserverOnly,
        false,
    );
    assert!(
        before_fix.pending_connections.iter().any(|connection| {
            connection.actor == ALICE
                && connection.cards == [CardId::new(3)]
                && connection.expected == Card::new(Suit::Red, Rank::One)
        }),
        "{before_fix:#?}"
    );

    let state = position(p4v0s415_reviewed_branch(), 9);
    let deductions = actor_deductions(&state);
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(1)))
    );
}

#[test]
fn recognizes_expert_replay_priority_blue_three_line() {
    let replay = p4v0s415_reviewed_branch();
    let turn_nine = position(replay, 10);
    let deductions = actor_deductions(&turn_nine);
    let after = prospective_clue_view(
        deductions.view(),
        DONALD,
        Clue::Rank(Rank::Three),
        &[CardId::new(18)],
    );
    let (projected, replay_state) =
        projected_h_group_replay(&after, HGroupProfile::Max, DONALD).unwrap();
    let recipient = infer_h_group_from_replay(&projected, replay_state, HGroupProfile::Max);
    assert!(
        recipient.playable_now.contains(&CardId::new(18)),
        "{recipient:#?}"
    );
    assert_eq!(
        prospective_clue_hazard(
            deductions.view(),
            HGroupProfile::Max,
            DONALD,
            CardId::new(18),
            Clue::Rank(Rank::Three),
            &[CardId::new(18)],
            true,
        ),
        None,
        "{recipient:#?}"
    );
    assert!(
        h_group_clue_candidates(&deductions, HGroupProfile::Max)
            .iter()
            .any(|candidate| candidate.action
                == Action::Clue {
                    target: DONALD,
                    clue: Clue::Rank(Rank::Three),
                }),
        "the expert Priority clue must remain a valid candidate: {:#?}",
        h_group_clue_candidates(&deductions, HGroupProfile::Max),
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Clue {
            target: DONALD,
            clue: Clue::Rank(Rank::Three),
        }),
        "the nearer unoccupied teammate should be loaded before a later play clue: {:#?}",
        h_group_clue_candidates(&deductions, HGroupProfile::Max),
    );

    let turn_eleven = position(replay, 12);
    let deductions = actor_deductions(&turn_eleven);
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(18)))
    );

    let turn_thirteen = position(replay, 14);
    let deductions = actor_deductions(&turn_thirteen);
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(4))),
        "a Load Clue must cancel the provisional Priority Finesse: {:#?}",
        infer_h_group(&deductions, HGroupProfile::Max),
    );
}

#[test]
fn recognizes_expert_replay_red_three_continuation() {
    let state = position(p4v0s415_reviewed_branch(), 15);
    let deductions = actor_deductions(&state);
    let replay = replay_h_group_inner(
        &deductions,
        HGroupProfile::Max,
        PerspectiveDepth::ObserverOnly,
        false,
    );
    assert!(
        replay.pending_connections.iter().any(|connection| {
            connection.actor == CATHY
                && connection.cards.contains(&CardId::new(9))
                && connection.expected == Card::new(Suit::Red, Rank::Three)
        }),
        "{replay:#?}"
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(9)))
    );
}

#[test]
fn optimal_replay_move_26_compares_clarity_and_team_tempo() {
    let state = position(p4v0s415_reviewed_branch(), 26);
    let deductions = actor_deductions(&state);
    let yellow = Action::Clue {
        target: ALICE,
        clue: Clue::Suit(Suit::Yellow),
    };
    let blue = Action::Clue {
        target: ALICE,
        clue: Clue::Suit(Suit::Blue),
    };
    let five = Action::Clue {
        target: CATHY,
        clue: Clue::Rank(Rank::Five),
    };
    // Cathy's Priority r5 has already left her hand. It cannot turn this
    // later 5 clue into a Load Clue repairing that completed promise.
    let compiled = compiled_prospective_clue(
        deductions.view(),
        HGroupProfile::Max,
        CATHY,
        Clue::Rank(Rank::Five),
        &[CardId::new(10)],
    )
    .unwrap();
    let recipient = compiled.projection(CATHY).unwrap();
    assert!(!recipient.inferred.signals.iter().any(|signal| {
        signal.turn == 25
            && signal.kind == HGroupMoveKind::Retraction
            && signal.cards.contains(&CardId::new(23))
    }));
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    for action in [yellow, blue, five] {
        assert!(
            candidates
                .iter()
                .any(|candidate| candidate.action == action),
            "expected move-26 candidate {action:?}: {candidates:#?}"
        );
    }
    let score = |action| {
        candidates
            .iter()
            .find(|candidate| candidate.action == action)
            .expect("candidate exists")
            .score()
    };
    assert!(
        score(yellow) > score(five),
        "Clarity must prefer the direct route to the same Y4/Y5 outcome: {candidates:#?}"
    );
    assert!(
        score(yellow) > score(blue),
        "team action coverage must beat an unneeded clue refund: {candidates:#?}"
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(yellow),
        "the direct yellow line should cover the team's next useful actions: {candidates:#?}"
    );
}

#[test]
fn optimal_replay_move_29_plays_into_the_visible_yellow_five() {
    let state = position(p4v0s415_reviewed_branch(), 29);
    let deductions = actor_deductions(&state);

    assert_eq!(
        ordered_playable_cards(
            deductions.view(),
            &infer_h_group(&deductions, HGroupProfile::Max),
            HGroupProfile::Max,
        )
        .first()
        .copied(),
        Some(CardId::new(31)),
        "yellow 4 has Priority because it leads into the visible yellow 5",
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(31))),
    );
}

#[test]
fn recognizes_expert_replay_rank_four_fill_in_after_green_fix() {
    let state = position(p4v0s415_reviewed_branch(), 16);
    let recipient_baseline = deductions_for(&state, ALICE);
    let recipient_baseline = replay_h_group_inner(
        &recipient_baseline,
        HGroupProfile::Max,
        PerspectiveDepth::ObserverOnly,
        false,
    );
    assert!(
        recipient_baseline
            .pending_connections
            .iter()
            .any(|connection| {
                connection.actor == DONALD
                    && connection.expected == Card::new(Suit::Yellow, Rank::One)
                    && connection.focus == CardId::new(2)
            }),
        "{recipient_baseline:#?}"
    );
    let deductions = actor_deductions(&state);
    let expected = Action::Clue {
        target: ALICE,
        clue: Clue::Rank(Rank::Four),
    };
    let after = prospective_clue_view(
        deductions.view(),
        ALICE,
        Clue::Rank(Rank::Four),
        &[CardId::new(3)],
    );
    let (projected, projected_replay) =
        projected_h_group_replay(&after, HGroupProfile::Max, ALICE).unwrap();
    let recipient =
        infer_h_group_from_replay(&projected, projected_replay.clone(), HGroupProfile::Max);
    assert!(recipient.cards.iter().any(|card| {
        card.card == CardId::new(3)
            && card.identities == IdentitySet::singleton(Card::new(Suit::Green, Rank::Four))
    }));
    assert_eq!(
        prospective_clue_hazard(
            deductions.view(),
            HGroupProfile::Max,
            ALICE,
            CardId::new(3),
            Clue::Rank(Rank::Four),
            &[CardId::new(3)],
            false,
        ),
        None,
        "recipient={recipient:#?}; replay={projected_replay:#?}"
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(expected),
        "candidates={:#?}; inferred={:#?}",
        h_group_clue_candidates(&deductions, HGroupProfile::Max),
        infer_h_group(&deductions, HGroupProfile::Max),
    );
}

#[test]
fn recognizes_expert_replay_releases_unused_layer_candidate() {
    let state = position(p4v0s415_reviewed_branch(), 17);
    let deductions = actor_deductions(&state);
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    assert!(
        !inferred.gotten().contains(&CardId::new(0)),
        "{inferred:#?}"
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Discard(CardId::new(0)))
    );
}

#[test]
fn recognizes_expert_replay_green_layer_receiver() {
    let state = position(p4v0s415_reviewed_branch(), 18);
    let deductions = actor_deductions(&state);
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(22))),
        "ordered={:#?}; inferred={:#?}",
        ordered_h_group_actions(&deductions, HGroupProfile::Max),
        infer_h_group(&deductions, HGroupProfile::Max),
    );
}

#[test]
fn recognizes_expert_replay_delayed_focus_after_connectors() {
    let state = position(p4v0s415_reviewed_branch(), 20);
    let deductions = actor_deductions(&state);
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(17))),
        "{:#?}",
        infer_h_group(&deductions, HGroupProfile::Max),
    );
}

#[test]
fn recognizes_expert_replay_second_green_layer_card() {
    let state = position(p4v0s415_reviewed_branch(), 22);
    let deductions = actor_deductions(&state);
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(7))),
        "{:#?}",
        infer_h_group(&deductions, HGroupProfile::Max),
    );
}

#[test]
fn recognizes_expert_replay_priority_finesse_on_later_player() {
    let state = position(p4v0s415_reviewed_branch(), 23);
    let deductions = actor_deductions(&state);
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(23))),
        "{:#?}",
        infer_h_group(&deductions, HGroupProfile::Max),
    );
}

#[test]
fn recognizes_expert_replay_yellow_two_priority() {
    let state = position(p4v0s415_reviewed_branch(), 25);
    let deductions = actor_deductions(&state);
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    assert_eq!(
        ordered_playable_cards(deductions.view(), &inferred, HGroupProfile::Max),
        vec![CardId::new(2), CardId::new(3)],
        "yellow 2 leads into the clued yellow 3: {inferred:#?}",
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(2))),
    );
}

#[test]
fn fixer_understands_expert_red_four_lie() {
    let state = position(p4v0s415_reviewed_branch(), 7);
    let deductions = deductions_for(&state, CATHY);
    let replay = replay_h_group_inner(
        &deductions,
        HGroupProfile::Max,
        PerspectiveDepth::ObserverOnly,
        false,
    );
    let clue = replay
        .clues
        .iter()
        .find(|clue| clue.turn == 5)
        .expect("red clue interpreted");
    assert!(
        clue.play_identities
            .contains(Card::new(Suit::Red, Rank::Four)),
        "{clue:#?}"
    );
    assert_eq!(
        replay.required_fixes.iter().collect::<Vec<_>>(),
        vec![FixObligation {
            condition: FixCondition::Unconditional,
            required: RequiredFix {
                actor: CATHY,
                target: ALICE,
                focus: CardId::new(3),
                identity: Card::new(Suit::Green, Rank::Four),
            },
        }],
        "{replay:#?}",
    );
}

#[test]
fn recipient_keeps_the_red_four_repair_branch_conditional() {
    let state = position(p4v0s415_reviewed_branch(), 7);
    let deductions = deductions_for(&state, DONALD);
    let replay = replay_h_group_inner(
        &deductions,
        HGroupProfile::Max,
        PerspectiveDepth::ObserverOnly,
        false,
    );

    assert!(
        replay.required_fixes.iter().any(|obligation| {
            obligation.required
                == RequiredFix {
                    actor: CATHY,
                    target: ALICE,
                    focus: CardId::new(3),
                    identity: Card::new(Suit::Green, Rank::Four),
                }
                && obligation.condition
                    == FixCondition::FocusIdentity {
                        clue_turn: 5,
                        focus: CardId::new(17),
                        identity: Card::new(Suit::Red, Rank::Four),
                    }
        }),
        "{replay:#?}"
    );
}

#[test]
fn reviewed_paused_priority_play_into_a_loadable_successor_is_safe() {
    // Reviewed p4v0s415 branch, Donald at #12: blue 3 pauses his demonstrated
    // yellow 1 layer. Bob would read a Priority Finesse, but blue 4 sits in
    // Bob's non-Finesse Position and Alice acts first, so the team is
    // committed to a Load Clue rather than a misplay.
    // https://hanabi.github.io/level-25/#the-load-clue
    let replay = p4v0s415_reviewed_branch();
    let state = position(replay, 12);
    let view = state.view_for(DONALD).unwrap();
    let deductions = LogicalDeductions::new(view.clone()).unwrap();
    assert!(
        !crate::h_group::prospective::prospective_play_has_unsafe_inference(
            &deductions,
            HGroupProfile::Max,
            CardId::new(18)
        )
    );
    // Negative control: without a clue token nobody can give the Load Clue.
    let mut no_tokens = view;
    no_tokens.clue_tokens = 0;
    let no_tokens = LogicalDeductions::new(no_tokens).unwrap();
    assert!(
        crate::h_group::prospective::prospective_play_has_unsafe_inference(
            &no_tokens,
            HGroupProfile::Max,
            CardId::new(18)
        )
    );
}

#[test]
fn reviewed_trash_chop_move_of_duplicate_purple_twos_has_no_value() {
    // User ruling at p4v0s415 (reviewed branch) #32: yellow to Bob touches his
    // already-played yellow 3 and yellow 2, so it would Trash Chop Move his two
    // purple 2s. A TCM pseudo-saves cards that cannot be clued directly; here
    // one purple 2 can be discarded and the other clued directly.
    let state = position(p4v0s415_reviewed_branch(), 32);
    let view = state.view_for(state.current_player()).expect("view");
    let yellow = Action::Clue {
        target: BOB,
        clue: Clue::Suit(Suit::Yellow),
    };
    let admitted = |view: &PlayerView| {
        let deductions = LogicalDeductions::new(view.clone()).expect("valid deductions");
        h_group_clue_candidates(&deductions, HGroupProfile::Max)
            .iter()
            .any(|candidate| candidate.action == yellow)
    };
    assert!(!admitted(&view));
    let with_moved = |chop: Card, slot_three: Card| {
        let mut control = view.clone();
        for card in &mut control.hands[1] {
            if card.id == CardId::new(5) {
                card.identity = Some(chop);
            } else if card.id == CardId::new(6) {
                card.identity = Some(slot_three);
            }
        }
        control
    };
    let trash = Card::new(Suit::Red, Rank::One);
    // A lone playable purple 2 can still be clued directly: no TCM.
    assert!(!admitted(&with_moved(
        Card::new(Suit::Purple, Rank::Two),
        trash
    )));
    // A one-away purple 3 cannot be clued directly: the TCM pseudo-saves it.
    assert!(admitted(&with_moved(
        Card::new(Suit::Purple, Rank::Three),
        trash
    )));
    // A lone green 5 can be saved directly with a 5 Save: no TCM.
    assert!(!admitted(&with_moved(
        Card::new(Suit::Green, Rank::Five),
        trash
    )));
}
