use super::*;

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
        crate::h_group::preferred_due_play_card(d.view(), &inferred, HGroupProfile::Max),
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
