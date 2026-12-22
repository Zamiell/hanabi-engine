use super::*;

#[test]
fn projected_ejection_cannot_force_a_green_five_misplay() {
    // p4v0s9 turn 15 after Bob's reviewed blue clue. Bob's projection of
    // Cathy must not authorize green as a Stacked Ejection when Donald
    // instead reads his green 5 as an immediately playable green 3.
    let mut state = position(p4v0s9(), 14);
    state
        .apply(Action::Clue {
            target: DONALD,
            clue: Clue::Suit(Suit::Blue),
        })
        .unwrap();
    let public = state.view_for(BOB).unwrap();
    let projected = PerspectiveProjector::new(&public, HGroupProfile::Max)
        .project_with_evidence(CATHY, PerspectiveDepth::NestedRecipients)
        .unwrap();
    let a = analyze_h_group_convention(&projected.deductions, HGroupProfile::Max);
    assert!(!a.actions.iter().any(|candidate| candidate.action
        == Action::Clue {
            target: DONALD,
            clue: Clue::Suit(Suit::Green)
        }));
}

#[test]
fn finesse_establishes_one_more_play_than_rank_two() {
    // Human-reviewed p4v0s9 turn 10: p2 -> p3 -> p4 plus the b1 follow-up
    // yields one more play than p2 + b2 plus that same b1. Protection of an
    // unthreatened b2 must not erase the extra established play.
    let state = position(p4v0s9(), 10);
    let view = state.view_for(state.current_player()).unwrap();
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    let four = Action::Clue {
        target: CATHY,
        clue: Clue::Rank(Rank::Four),
    };
    let two = Action::Clue {
        target: DONALD,
        clue: Clue::Rank(Rank::Two),
    };
    // The two forecasts now run to different lengths (the finesse line goes on
    // to play p4 and b2), so compare them after the same number of actions.
    let projection = |action| {
        &analysis
            .planner
            .root_actions
            .iter()
            .find(|candidate| candidate.action == action)
            .unwrap()
            .projection
    };
    let horizon = projection(four)
        .common_horizon()
        .min(projection(two).common_horizon());
    let value = |action| {
        let checkpoints = projection(action).checkpoints_at(horizon);
        assert_eq!(checkpoints.len(), 1, "{checkpoints:?}");
        checkpoints[0].value
    };
    let (a, b) = (value(four), value(two));
    assert_eq!(a.score, b.score);
    assert_eq!(a.clues, b.clues);
    assert!(
        a.committed_future_plays > b.committed_future_plays,
        "{a:?} vs {b:?}"
    );
    assert_eq!(analysis.planner.best_action, four);
}

#[test]
fn move_fourteen_admits_blue_to_donald() {
    let fixture = p4v0s9();
    let state = position(fixture, 14);
    let view = state
        .view_for(state.current_player())
        .expect("Bob has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let action = Action::Clue {
        target: DONALD,
        clue: Clue::Suit(Suit::Blue),
    };
    let touched = deductions.view().hands[3]
        .iter()
        .filter(|card| {
            card.identity
                .is_some_and(|identity| Clue::Suit(Suit::Blue).matches(identity))
        })
        .map(|card| card.id)
        .collect::<Vec<_>>();
    let focus = *touched.last().expect("blue clue touches Donald");
    let hazard = prospective_clue_hazard(
        deductions.view(),
        HGroupProfile::Max,
        DONALD,
        focus,
        Clue::Suit(Suit::Blue),
        &touched,
        false,
    );
    let signals = prospective_team_clue_signal_kinds(
        deductions.view(),
        HGroupProfile::Max,
        DONALD,
        Clue::Suit(Suit::Blue),
        &touched,
    );
    let recipient_signals = prospective_clue_signal_kinds(
        deductions.view(),
        HGroupProfile::Max,
        DONALD,
        Clue::Suit(Suit::Blue),
        &touched,
    );
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);

    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.action == action),
        "blue to Donald remains convention-valid; touched={touched:?}; hazard={hazard:?}; signals={signals:?}; recipient={recipient_signals:?}; candidates={candidates:#?}",
    );
}

#[test]
fn move_seventeen_excludes_the_promised_purple_two() {
    let fixture = p4v0s9();
    let state = position(fixture, 17);
    let deductions = actor_deductions(&state);
    let inferences = infer_h_group(&deductions, HGroupProfile::Max);
    let card = inferences
        .cards
        .iter()
        .find(|card| card.card == CardId::new(0))
        .expect("Alice still holds her rank-2 card");

    assert!(
        !card.identities.contains(Card::new(Suit::Purple, Rank::Two)),
        "Donald already demonstrated the promised purple 2, so Good Touch permanently excludes purple 2 from Alice's previously clued card: {card:#?}",
    );
    assert!(
        inferences.playable_now.contains(&CardId::new(0)),
        "every remaining convention identity is playable, so Alice must play card #0: {inferences:#?}",
    );
}

#[test]
fn reviewed_fours_bluff_requires_known_yellow_three_for_collateral() {
    // p4v0s9 turn20 hypothetical: Donald b2, Alice p1 discard, Bob 4s.
    // User review: Bob's unknown 3s cannot establish the y3 needed by y4.
    let state = position(p4v0s9(), 20);
    let root = state.view_for(DONALD).unwrap();
    let played = ProspectiveTransition::successful_play(
        &root,
        DONALD,
        CardId::new(15),
        Card::new(Suit::Blue, Rank::Two),
    );
    let discarded = ProspectiveTransition::discard(
        &played,
        ALICE,
        CardId::new(22),
        Card::new(Suit::Purple, Rank::One),
    );
    let (d, _) = PerspectiveProjector::new(&discarded, HGroupProfile::Max)
        .project(BOB, PerspectiveDepth::NestedRecipients)
        .unwrap();
    let action = Action::Clue {
        target: ALICE,
        clue: Clue::Rank(Rank::Four),
    };
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    for id in [CardId::new(4), CardId::new(5)] {
        assert!(crate::h_group::sight_of(d.view(), id).is_hidden());
        assert!(
            inferred
                .cards
                .iter()
                .find(|c| c.card == id)
                .unwrap()
                .identities
                .len()
                > 1
        );
    }
    assert!(
        !h_group_clue_candidates(&d, HGroupProfile::Max)
            .iter()
            .any(|c| c.action == action),
        "unsupported yellow4 collateral cannot borrow the giver's hidden y3"
    );
    let mut known = d.view().clone();
    known.hands[1]
        .iter_mut()
        .find(|c| c.id == CardId::new(4))
        .unwrap()
        .clues
        .add_positive_clue(Clue::Suit(Suit::Yellow));
    let known = LogicalDeductions::new(known).unwrap();
    assert!(crate::h_group::sight_of(known.view(), CardId::new(4)).is_hidden());
    assert!(
        h_group_clue_candidates(&known, HGroupProfile::Max)
            .iter()
            .any(|c| c.action == action),
        "a genuinely known y3 supports the intermediate"
    );
    let r = replay_h_group(&d, HGroupProfile::Max);
    let admitted = h_group_clue_candidates(&d, HGroupProfile::Max)
        .iter()
        .map(|c| c.action)
        .collect::<Vec<_>>();
    let rejected = h_group_rejected_clues_from_replay(&d, &r, &admitted);
    assert!(rejected.iter().any(|c| c.action == action));
    assert_ne!(select_h_group_action(&d, HGroupProfile::Max), Some(action));
    assert_ne!(
        crate::h_group::choose_follow_up(
            &root,
            &d,
            HGroupProfile::Max,
            &crate::AnalysisControl::default(),
            &[],
        )
        .unwrap(),
        Some(action)
    );
    // Seeing Donald's current cards does not reveal Bob's own 3s either.
    let mut actual = state;
    actual.apply(Action::Play(CardId::new(15))).unwrap();
    actual.apply(Action::Discard(CardId::new(22))).unwrap();
    let mut bob = actual.view_for(BOB).unwrap();
    for held in bob
        .hands
        .iter_mut()
        .flatten()
        .filter(|c| c.id.index() >= 27)
    {
        held.identity = None;
    }
    for entry in &mut bob.history {
        if let ObservedEvent::Drew { card, identity, .. } = &mut entry.event
            && card.index() >= 27
        {
            *identity = None;
        }
    }
    let bob = LogicalDeductions::new(bob).unwrap();
    assert!(
        !h_group_clue_candidates(&bob, HGroupProfile::Max)
            .iter()
            .any(|c| c.action == action)
    );
}

#[test]
fn reviewed_ejection_can_be_disrupted_by_donalds_draw() {
    // p4v0s9 T32, user-reviewed 2026-10-03. A possible b3 draw changes
    // Bob's reading of Alice's later blue clue; a blank draw is not proof
    // that the Ejection is robust. Branch from the reviewed position only.
    let state = position(p4v0s9(), 32);
    let root = state.view_for(DONALD).unwrap();
    let after = ProspectiveTransition::discard(
        &root,
        DONALD,
        CardId::new(14),
        Card::new(Suit::Red, Rank::Three),
    );
    let draw = after.hands[3].last().unwrap().id;
    let action = Action::Clue {
        target: CATHY,
        clue: Clue::Suit(Suit::Blue),
    };
    for (identity, ejection) in [
        (None, true),
        (Some(Card::new(Suit::Blue, Rank::Three)), false),
        (Some(Card::new(Suit::Red, Rank::One)), true),
    ] {
        let mut branch = after.clone();
        branch.hands[3].last_mut().unwrap().identity = identity;
        for entry in &mut branch.history {
            if let ObservedEvent::Drew {
                card,
                identity: face,
                ..
            } = &mut entry.event
                && *card == draw
            {
                *face = identity;
            }
        }
        let (d, _) = PerspectiveProjector::new(&branch, HGroupProfile::Max)
            .project(ALICE, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
        assert_eq!(
            candidates
                .iter()
                .any(|c| c.action == action && c.move_kind() == Some(HGroupMoveKind::Ejection)),
            ejection,
            "draw {identity:?}: {candidates:?}"
        );
        let clued = ProspectiveTransition::clue(
            d.view(),
            CATHY,
            Clue::Suit(Suit::Blue),
            &[CardId::new(11)],
        );
        let (bob, _) = PerspectiveProjector::new(&clued, HGroupProfile::Max)
            .project(BOB, PerspectiveDepth::NestedRecipients)
            .unwrap();
        assert_eq!(
            select_h_group_action(&bob, HGroupProfile::Max) == Some(Action::Play(CardId::new(30))),
            ejection,
            "Bob's ordinary response with draw {identity:?}"
        );
    }
}
