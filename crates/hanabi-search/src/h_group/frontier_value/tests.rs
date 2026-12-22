use super::*;

#[test]
fn reviewed_delayed_five_clue_commits_play_and_identifies_purple_five() {
    // p4v0s415 T28, user review: 5s obtains b5 after established g4,
    // while filling in p5. No unseen replacement draw is assumed.
    let replay = crate::test_fixtures::p4v0s415();
    let state = replay.state_at_turn(27).unwrap();
    let source = state.view_for(state.current_player()).unwrap();
    let target = PlayerId::new(0);
    let action = Action::Clue {
        target,
        clue: Clue::Rank(Rank::Five),
    };
    let d = LogicalDeductions::new(source.clone()).unwrap();
    let proposals = h_group_clue_candidates(&d, HGroupProfile::Max);
    let candidate = proposals
        .iter()
        .find(|candidate| candidate.action == action)
        .unwrap();
    let outcome =
        super::super::clue_outcome::scheduled_clue_outcome(&source, HGroupProfile::Max, candidate)
            .unwrap();
    assert!(establishes_queued_play(&source, HGroupProfile::Max, target, &outcome).unwrap());
    let g4 = IdentitySet::singleton(Card::new(Suit::Green, Rank::Four));
    assert!(queued_play_from_knowledge(&source, target, &outcome, g4));
    assert!(
        !queued_play_from_knowledge(&source, target, &outcome, IdentitySet::default()),
        "merely seeing the g4 cannot establish the delayed play"
    );
    let mut value = ProjectedPositionValue::default();
    add_root_opportunities(&source, HGroupProfile::Max, action, &mut value).unwrap();
    assert_eq!(value.save_pressure, 0);
    assert_eq!(value.foregone_touch_opportunities, 0);
    assert!(
        source.hands[source.observer.index()]
            .iter()
            .all(|card| card.identity.is_none())
    );
}

#[test]
fn reviewed_red_line_save_credits_negative_information_play() {
    // Hypothetical continuation of the user's p4v0s1 turn-24 red clue,
    // not a preferred-move oracle: a 5 Save also disambiguates r4/r5.
    let replay = crate::test_fixtures::p4v0s1_before_turn19();
    let mut state = replay.state_at_turn(25).unwrap();
    state
        .apply(Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Suit(Suit::Purple),
        })
        .unwrap();
    state
        .apply(Action::Play(hanabi_core::CardId::new(18)))
        .unwrap();
    for play_predecessor in [false, true] {
        // Negative control: discarding instead leaves r3 in hand and r4 unplayable.
        let mut branch = state.clone();
        let r3 = hanabi_core::CardId::new(13);
        branch
            .apply(if play_predecessor {
                Action::Play(r3)
            } else {
                Action::Discard(hanabi_core::CardId::new(26))
            })
            .unwrap();
        branch
            .apply(Action::Discard(hanabi_core::CardId::new(21)))
            .unwrap();
        let mut view = branch.view_for(PlayerId::new(1)).unwrap();
        for hand in &mut view.hands {
            for card in hand {
                if card.id.index() >= 29 {
                    card.identity = None;
                }
            }
        }
        for entry in &mut view.history {
            if let hanabi_core::ObservedEvent::Drew { card, identity, .. } = &mut entry.event
                && card.index() >= 29
            {
                *identity = None;
            }
        }
        let target = PlayerId::new(2);
        let r4 = hanabi_core::CardId::new(28);
        let touched = [hanabi_core::CardId::new(22)];
        let before = PerspectiveProjector::new(&view, HGroupProfile::Max)
            .project(target, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let before = infer_h_group_from_replay(&before.0, before.1, HGroupProfile::Max);
        assert!(!before.playable_now.contains(&r4));
        let after = super::super::prospective::ProspectiveClue::new(
            &view,
            HGroupProfile::Max,
            target,
            Clue::Rank(Rank::Five),
            &touched,
        )
        .compile()
        .unwrap()
        .projection(target)
        .unwrap();
        assert_eq!(after.inferred.playable_now.contains(&r4), play_predecessor);
        let mut value = ProjectedPositionValue::default();
        add_root_opportunities(
            &view,
            HGroupProfile::Max,
            Action::Clue {
                target: PlayerId::new(2),
                clue: Clue::Rank(Rank::Five),
            },
            &mut value,
        )
        .unwrap();
        if play_predecessor {
            assert_eq!(
                value.save_pressure, 0,
                "negative 5 information releases Cathy's red 4"
            );
        } else {
            assert!(
                value.save_pressure > 0,
                "clarifying an unplayable card does not remove Save pressure"
            );
        }
    }
}

#[test]
fn reviewed_two_bluffs_secure_both_fours() {
    // User-reviewed p4v0s1 turn 19: 4s to Alice and purple to Donald
    // are both 2-for-1s. Releasing already-clued p3 is not a new card.
    let replay = crate::test_fixtures::p4v0s1_before_turn19();
    let source = replay
        .state_at_turn(18)
        .unwrap()
        .view_for(PlayerId::new(2))
        .unwrap();
    let mut frontier = replay
        .state_at_turn(22)
        .unwrap()
        .view_for(PlayerId::new(2))
        .unwrap();
    for hand in &mut frontier.hands {
        for card in hand {
            if card.id.index() >= 26 {
                card.identity = None;
            }
        }
    }
    for entry in &mut frontier.history {
        if let hanabi_core::ObservedEvent::Drew { card, identity, .. } = &mut entry.event
            && card.index() >= 26
        {
            *identity = None;
        }
    }
    let (d, r) = PerspectiveProjector::new(&frontier, HGroupProfile::Max)
        .project(PlayerId::new(3), PerspectiveDepth::NestedRecipients)
        .unwrap();
    let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
    // Donald learns the intermediate's suit from this very clue. An
    // earlier cutoff must not borrow that information from the future.
    let p3 = hanabi_core::CardId::new(14);
    assert_eq!(
        super::super::bluff::literal_identity_through(d.view(), p3, 19),
        None
    );
    assert_eq!(
        super::super::bluff::literal_identity_through(d.view(), p3, 20),
        Some(Card::new(Suit::Purple, Rank::Three))
    );
    let p4 = inferred
        .cards
        .iter()
        .find(|c| c.card == hanabi_core::CardId::new(12))
        .unwrap();
    assert_eq!(
        p4.identities,
        IdentitySet::singleton(Card::new(Suit::Purple, Rank::Four))
    );
    let value = evaluate(
        &source,
        &frontier,
        HGroupProfile::Max,
        Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Rank(Rank::Four),
        },
    )
    .unwrap();
    assert_eq!(value.secured_future_plays, 5);
}

#[test]
fn reviewed_opening_distinguishes_the_saved_threes_and_fours() {
    let replay = crate::test_fixtures::p4v0s1_before_turn18();
    let root = replay.state_at_turn(0).unwrap();
    let bluff = replay.state_at_turn(2).unwrap();
    let mut charm = root.clone();
    charm
        .apply(Action::Clue {
            target: PlayerId::new(2),
            clue: Clue::Rank(Rank::Four),
        })
        .unwrap();
    charm
        .apply(Action::Play(hanabi_core::CardId::new(4)))
        .unwrap();
    let identities = |a, b| IdentitySet::singleton(a).union(IdentitySet::singleton(b));
    let threes = secured_card_quality(
        &bluff.view_for(PlayerId::new(0)).unwrap(),
        identities(
            Card::new(Suit::Purple, Rank::Three),
            Card::new(Suit::Red, Rank::Three),
        ),
    );
    let fours = secured_card_quality(
        &charm.view_for(PlayerId::new(0)).unwrap(),
        identities(
            Card::new(Suit::Blue, Rank::Four),
            Card::new(Suit::Green, Rank::Four),
        ),
    );
    let quality = |rank, missing_predecessors, visible_successor| {
        crate::future_card_quality::FutureCardQuality {
            rank,
            missing_predecessors,
            visible_successor,
        }
    };
    assert_eq!(
        threes,
        crate::SecuredCardQuality::from_cards([
            quality(Rank::Three, 1, true),
            quality(Rank::Three, 2, false),
        ])
    );
    assert_eq!(
        fours,
        crate::SecuredCardQuality::from_cards([
            quality(Rank::Four, 1, false),
            quality(Rank::Four, 3, false),
        ])
    );
    assert!(threes.no_worse_than(fours));
    assert!(!fours.no_worse_than(threes));
}
use hanabi_core::Clue;

#[test]
fn reviewed_blue_two_opportunity_beats_a_surplus_five_token() {
    // User-reviewed p4v0s3 turn 36, before the 2026-09-17 turn-10 revision: Cathy can clue b3 if Donald has it;
    // otherwise she discards. His actual b3 is never supplied to planning.
    let replay = crate::test_fixtures::p4v0s3_before_turn10();
    let state = replay.state_at_turn(35).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    assert!(view.hands[3].iter().all(|card| card.identity.is_none()));
    let result = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    let blue = Action::Clue {
        target: PlayerId::new(1),
        clue: Clue::Suit(Suit::Blue),
    };
    let purple = Action::Clue {
        target: PlayerId::new(2),
        clue: Clue::Suit(Suit::Purple),
    };
    assert_eq!(result.planner.best_action, blue);
    let value = |action| {
        result
            .planner
            .root_actions
            .iter()
            .find(|c| c.action == action)
            .unwrap()
            .symbolic_line
            .position_value
            .unwrap()
    };
    // The two forecasts no longer differ the way this test first
    // recorded (blue ahead on a conditional blue 3, purple ahead by a
    // clue token). In the purple line Alice now gets blue 2 played with
    // a Trash Ejection, and in the blue line she clues Cathy's purple 5
    // before playing red 3, which spends the token the blue 3 clue
    // needed. Both end at the same score with the same tokens; blue to
    // Bob is still chosen. The reviewed prefix below is built by hand
    // and still checks the conditional blue 3.
    assert_eq!(value(blue).score, value(purple).score);
    assert_eq!(value(blue).clues, value(purple).clues);

    let b2 = Card::new(Suit::Blue, Rank::Two);
    // Build the reviewed prefix with blank draws, exactly as Donald
    // projects it. Later actual draws can change Cathy's available turn.
    let after = super::super::perspective::ProspectiveTransition::clue(
        &view,
        PlayerId::new(1),
        Clue::Suit(Suit::Blue),
        &[hanabi_core::CardId::new(30)],
    );
    let after = super::super::perspective::ProspectiveTransition::play(
        &after,
        PlayerId::new(0),
        hanabi_core::CardId::new(1),
        Card::new(Suit::Red, Rank::Three),
        true,
    );
    let mut after = super::super::perspective::ProspectiveTransition::play(
        &after,
        PlayerId::new(1),
        hanabi_core::CardId::new(30),
        b2,
        true,
    );
    let original = after.clone();
    let branch = conditional_successor(&view, &after, HGroupProfile::Max, b2).unwrap();
    assert_eq!(
        branch.condition.identity,
        Card::new(Suit::Blue, Rank::Three)
    );
    assert_eq!(
        after, original,
        "a conditional assumption must not mutate the ordinary line"
    );
    assert_eq!(branch.condition.observer, view.observer);
    assert_eq!(branch.condition.owner, view.observer);
    assert_eq!(branch.follow_up.projected.actor, after.current_player);
    assert_eq!(branch.latest_turn, after.turn);
    assert_eq!(branch.resources.tokens, after.clue_tokens - 1);
    assert!(
        matches!(branch.follow_up.projected.action, Action::Clue { target, .. } if target == view.observer)
    );
    for card in &mut after.hands[3] {
        card.clues.add_negative_clue(Clue::Rank(Rank::Three));
    }
    assert_eq!(
        conditional_successor(&view, &after, HGroupProfile::Max, b2),
        None,
        "the opportunity requires an owner-compatible hidden identity"
    );
    after = original;
    after.clue_tokens = 0;
    assert_eq!(
        conditional_successor(&view, &after, HGroupProfile::Max, b2),
        None,
        "a teammate cannot give the conditional clue without a token"
    );
    assert_eq!(
        conditional_successor(
            &view,
            &after,
            HGroupProfile::Max,
            Card::new(Suit::Purple, Rank::Five)
        ),
        None
    );
}

#[test]
fn reviewed_turn_eight_compares_productivity_and_waiting_options() {
    // All strategic expectations below were supplied by the user for
    // p4v0s2 turn 8; draw opportunities are not deterministic draws.
    let replay = crate::test_fixtures::p4v0s2();
    let state = replay.state_at_turn(7).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let result = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    let value = |target, clue| {
        result
            .planner
            .root_actions
            .iter()
            .find(|candidate| {
                candidate.action
                    == Action::Clue {
                        target: PlayerId::new(target),
                        clue,
                    }
            })
            .unwrap()
            .symbolic_line
            .position_value
            .unwrap()
    };
    let save = value(2, Clue::Rank(Rank::Two));
    let blue = value(0, Clue::Suit(Suit::Blue));
    let purple = value(0, Clue::Suit(Suit::Purple));
    let _yellow = value(1, Clue::Suit(Suit::Yellow));
    assert_eq!(
        result.planner.best_action,
        Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Suit(Suit::Purple)
        }
    );
    assert!(purple.score > save.score && purple.clues >= save.clues);
    assert_eq!(save.exposed_critical_chops, 0);
    assert_eq!(save.save_pressure, 0);
    assert_eq!(
        save.foregone_touch_opportunities, 1,
        "y2 can add a useful touch after Cathy's draw"
    );
    assert_eq!(blue.visible_successors, 1);
    assert_eq!(purple.visible_successors, 1);
    assert_eq!(blue.finesse_opportunities, 0);
    assert_eq!(purple.finesse_opportunities, 1);
    assert!(can_play_soon(
        &view,
        IdentitySet::singleton(Card::new(Suit::Yellow, Rank::Two))
            .union(IdentitySet::singleton(Card::new(Suit::Blue, Rank::Two))),
        IdentitySet::default()
    ));
    // Algorithmic boundary: there is no extra-touch draw opportunity
    // once the deck is empty, even with the same visible cards.
    let mut no_draw = view.clone();
    no_draw.deck_size = 0;
    let mut opportunities = ProjectedPositionValue::default();
    add_root_opportunities(
        &no_draw,
        HGroupProfile::Max,
        Action::Clue {
            target: PlayerId::new(2),
            clue: Clue::Rank(Rank::Two),
        },
        &mut opportunities,
    )
    .unwrap();
    assert_eq!(opportunities.foregone_touch_opportunities, 0);
}

#[test]
fn promised_connector_in_own_hand_is_not_a_missing_predecessor() {
    let mut replay = crate::test_fixtures::p4v0s2().clone();
    // Put the other y3 back in the deck to isolate the known, hidden
    // connector. This changes no clue touch or action in this prefix.
    replay.deck.swap(25, 39);
    let view = replay
        .state_at_turn(33)
        .unwrap()
        .view_for(PlayerId::new(2))
        .unwrap();
    let y4 = IdentitySet::singleton(Card::new(Suit::Yellow, Rank::Four));
    let y3 = IdentitySet::singleton(Card::new(Suit::Yellow, Rank::Three));
    assert!(!can_play_soon(&view, y4, IdentitySet::default()));
    assert!(can_play_soon(&view, y4, y3));
    assert!(view.hands[2].iter().all(|card| card.identity.is_none()));
}

#[test]
fn contingent_second_save_accounts_for_token_shortfall() {
    assert_eq!(consecutive_save_pressure(2), 1);
    assert_eq!(consecutive_save_pressure(1), 2);
    assert_eq!(consecutive_save_pressure(0), 3);
}
