use super::*;
#[test]
fn a_finessed_player_still_has_an_unclued_chop() {
    let state = reviewed_rank_three_branch_p4v0s415()
        .state_at_turn(2)
        .expect("the position after the opening rank-2 clue exists");
    let donald = PlayerId::new(3);
    let deductions = LogicalDeductions::new(state.view_for(donald).expect("Donald has a view"))
        .expect("Donald's deductions are valid");
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    let inferred = infer_h_group_from_replay(&deductions, replay.clone(), HGroupProfile::Max);

    assert_eq!(
        inferred.chops[donald.index()],
        Some(CardId::new(12)),
        "a blind-play obligation does not remove the next unclued discard: promptable={:?}; invisible={:?}; chop_moved={:?}; replay={replay:#?}",
        replay.promptable(),
        inferred.invisibly_clued,
        inferred.chop_moved,
    );
}

/// Hypothetical continuations of reviewed p4v0s1 #19 (Cathy to act). They
/// assert only documented rules, not which clue is best.
fn p4v0s1_turn_nineteen_branch(actions: &[Action]) -> hanabi_core::FullState {
    let mut state = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn8-revision.json"
    ))
    .expect("p4v0s1 fixture is valid")
    .state_at_turn(18)
    .expect("p4v0s1 #19 exists");
    for action in actions {
        state.apply(*action).expect("legal hypothetical action");
    }
    state
}

fn alice_replay(state: &hanabi_core::FullState) -> (LogicalDeductions, HGroupState) {
    let deductions = LogicalDeductions::new(state.view_for(PlayerId::new(0)).expect("Alice"))
        .expect("valid deductions");
    let replay = replay_h_group_inner(
        &deductions,
        HGroupProfile::Max,
        PerspectiveDepth::ObserverOnly,
        false,
    );
    (deductions, replay)
}

#[test]
fn a_bluff_target_who_clues_instead_of_blind_playing_refutes_the_bluff() {
    // Lie Principle: a Bluff must be revealed by the target's immediate
    // blind-play. https://hanabi.github.io/level-11/#lie-principle
    // From Alice's view, Cathy's purple clue to Bob could Bluff Donald's
    // slot 1 (red 1). Donald clues red to Alice instead, so that claim must
    // not survive to make Alice's red card "not red 1".
    let purple_to_bob = Action::Clue {
        target: PlayerId::new(1),
        clue: Clue::Suit(Suit::Purple),
    };
    let red_to_alice = Action::Clue {
        target: PlayerId::new(0),
        clue: Clue::Suit(Suit::Red),
    };
    let donald_slot_one = CardId::new(23);
    let alice_red = CardId::new(21);

    let (_, after_clue) = alice_replay(&p4v0s1_turn_nineteen_branch(&[purple_to_bob]));
    assert!(
        after_clue
            .cards
            .facts
            .identity_claims()
            .iter()
            .any(|claim| {
                claim.source == HGroupMoveKind::Bluff && claim.cards == [donald_slot_one]
            }),
        "the Bluff reading exists before Donald acts"
    );

    let (deductions, refuted) =
        alice_replay(&p4v0s1_turn_nineteen_branch(&[purple_to_bob, red_to_alice]));
    assert!(refuted.signals.iter().any(|signal| {
        signal.kind == HGroupMoveKind::UnrevealedBluff && signal.cards == [donald_slot_one]
    }));
    assert!(!refuted.cards.facts.identity_claims().iter().any(|claim| {
        claim.source == HGroupMoveKind::Bluff && claim.cards.contains(&donald_slot_one)
    }));
    let inferred = infer_h_group_from_replay(&deductions, refuted, HGroupProfile::Max);
    let red = inferred
        .cards
        .iter()
        .find(|card| card.card == alice_red)
        .expect("Alice's red card is inferred");
    assert!(
        red.identities.contains(Card::new(Suit::Red, Rank::One)),
        "red 1 is not gotten elsewhere: {red:?}"
    );

    // Negative control: when Donald does blind-play, the Bluff is revealed.
    let (_, revealed) = alice_replay(&p4v0s1_turn_nineteen_branch(&[
        purple_to_bob,
        Action::Play(donald_slot_one),
    ]));
    assert!(!revealed.signals.iter().any(|signal| {
        signal.kind == HGroupMoveKind::UnrevealedBluff && signal.cards.contains(&donald_slot_one)
    }));
}

#[test]
fn a_prompt_does_not_start_a_surreptitious_finesse() {
    // The Surreptitious Finesse concerns later cards caught up in a
    // blind-play; Donald's clued purple 3 is a Prompt, so his unclued red 1
    // is not forced to play, and his later red 1 blind-play after Cathy's 4
    // to Alice reveals a Bluff instead of fulfilling an old obligation.
    // https://hanabi.github.io/extras/special-finesses/#the-surreptitious-finesse
    // https://hanabi.github.io/level-11/#the-bluff
    let four = Clue::Rank(Rank::Four);
    let line = [
        Action::Clue {
            target: PlayerId::new(1),
            clue: four,
        },
        Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Suit(Suit::Red),
        },
        Action::Play(CardId::new(24)),
        Action::Discard(CardId::new(16)),
        Action::Clue {
            target: PlayerId::new(0),
            clue: four,
        },
        Action::Play(CardId::new(23)),
    ];
    let (_, after_four) = alice_replay(&p4v0s1_turn_nineteen_branch(&line[..1]));
    assert!(
        !after_four
            .signals
            .iter()
            .any(|signal| signal.kind == HGroupMoveKind::SurreptitiousFinesse)
    );

    let (deductions, replay) = alice_replay(&p4v0s1_turn_nineteen_branch(&line));
    assert!(replay.signals.iter().any(|signal| {
        signal.turn == 23
            && signal.kind == HGroupMoveKind::Bluff
            && signal.cards == [CardId::new(23), CardId::new(2)]
    }));
    let inferred = infer_h_group_from_replay(&deductions, replay, HGroupProfile::Max);
    let slot_one = inferred
        .cards
        .iter()
        .find(|card| card.card == CardId::new(26))
        .expect("Alice's new card is inferred");
    assert_eq!(
        slot_one.promised_identity, None,
        "after the Bluff, Alice's 4 is one-away; her new card is not a self-finessed yellow 3"
    );
}

/// p4v0s3 #11, branching from the fixture's 3 clue to Donald along the
/// engine's own forecast until Alice discards red 4 at #17, with Bob modeled
/// from Cathy's view as in that forecast. Bob's chop could
/// be the other red 4, so he is in a Double Discard situation and must stall
/// rather than discard chop (user review, 2026-12-10).
/// <https://hanabi.github.io/level-9/#double-discard-situations--double-discard-avoidance-dda-severity-2-stalling>
#[test]
fn a_double_discard_situation_stalls_instead_of_discarding_chop() {
    use hanabi_core::{Card, Clue, FullState, Rank, Suit};
    let bob = PlayerId::new(1);
    // Card in `player`'s Hanab Live slot, read from the next player's view.
    let slot = |state: &FullState, player: u8, slot: usize| {
        let view = state
            .view_for(PlayerId::new((player + 1) % 4))
            .expect("view");
        let hand = &view.hands[usize::from(player)];
        hand[hand.len() - slot].id
    };
    // Bob as Cathy's forecast models him: Cathy's own cards stay unseen.
    let bob_at = |state: &FullState| {
        let cathy = state.view_for(PlayerId::new(2)).expect("Cathy's view");
        let (deductions, _) = super::PerspectiveProjector::new(&cathy, HGroupProfile::Max)
            .project(bob, super::PerspectiveDepth::NestedRecipients)
            .expect("Cathy can model Bob");
        let chop = infer_h_group(&deductions, HGroupProfile::Max).chops[bob.index()];
        let selected = select_h_group_action(&deductions, HGroupProfile::Max);
        (
            super::double_discard_identity(deductions.view(), chop),
            chop,
            selected,
        )
    };
    let mut state = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s3-before-turn1-purple-revision.json"
    ))
    .expect("p4v0s3 fixture is valid")
    .state_at_turn(10)
    .expect("p4v0s3 #11 exists");
    let three = Action::Clue {
        target: PlayerId::new(3),
        clue: Clue::Rank(Rank::Three),
    };

    // Cathy's own forecast of the 3 clue: Bob's #18 turn follows Alice's
    // red 4 discard, and Bob must not discard his chop there.
    let cathy = state.view_for(PlayerId::new(2)).expect("Cathy's view");
    let (_, evidence) = super::symbolic_line::project_h_group_projection(
        &cathy,
        HGroupProfile::Max,
        three,
        8,
        &crate::AnalysisControl::default(),
    )
    .expect("projection completes");
    let at_eighteen = evidence
        .steps
        .iter()
        .find(|step| step.turn == 17)
        .expect("the forecast reaches #18");
    assert_eq!(at_eighteen.projected.actor, bob);
    assert!(
        !matches!(at_eighteen.projected.action, Action::Discard(_)),
        "Bob stalls instead: {:?}",
        at_eighteen.projected.action
    );

    state.apply(three).expect("the fixture's 3 clue is legal");
    // #12 Donald plays green 1; #13 Alice plays purple 1.
    for (player, position) in [(3, 1), (0, 1)] {
        let card = slot(&state, player, position);
        state.apply(Action::Play(card)).expect("legal play");
    }

    // Control at #14: Alice just played, so no Double Discard situation.
    assert_eq!(bob_at(&state).0, None);

    // #14 Bob discards; #15 Cathy plays; #16 Donald plays purple 2;
    // #17 Alice discards red 4.
    for (player, action, position) in [
        (1, Action::Discard as fn(CardId) -> Action, 4),
        (2, Action::Play, 4),
        (3, Action::Play, 4),
        (0, Action::Discard, 2),
    ] {
        let card = slot(&state, player, position);
        state
            .apply(action(card))
            .expect("legal hypothetical action");
    }
    let (double_discard, chop, selected) = bob_at(&state);
    assert_eq!(double_discard, Some(Card::new(Suit::Red, Rank::Four)));
    assert!(
        chop.is_some() && selected.is_some() && selected != chop.map(Action::Discard),
        "Bob must stall, not discard chop {chop:?}: {selected:?}"
    );
}

/// p4v0s1 #19 hypothetical branch (the engine's purple-to-Bob line): Donald
/// clues red to Alice while she is loaded with her Reverse Finesse purple 2.
/// The only other red 1 is Donald's own unclued card, which he cannot see, so
/// Occam's Razor reads a direct red 1. The loaded-player check used to borrow
/// the giver's red 1 and kept red 2 and red 4 alive, so Alice discarded at #25
/// instead of playing it.
/// <https://hanabi.github.io/level-11/#clue-interpretation--occams-razor>
#[test]
fn a_loaded_play_clue_does_not_connect_through_the_givers_unseen_card() {
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn8-revision.json"
    ))
    .unwrap();
    let mut state = replay.state_at_turn(18).unwrap();
    let red_one = CardId::new(21);
    for action in [
        Action::Clue {
            target: PlayerId::new(1),
            clue: Clue::Suit(Suit::Purple),
        },
        Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Suit(Suit::Red),
        },
        Action::Play(CardId::new(24)),
        Action::Discard(CardId::new(16)),
        Action::Clue {
            target: PlayerId::new(1),
            clue: Clue::Suit(Suit::Green),
        },
        Action::Play(CardId::new(14)),
    ] {
        state.apply(action).unwrap();
    }
    assert_eq!(state.card(red_one), Some(Card::new(Suit::Red, Rank::One)));
    let view = state.view_for(PlayerId::new(0)).unwrap();
    let deductions = LogicalDeductions::new(view).unwrap();
    let replayed = replay_h_group(&deductions, HGroupProfile::Max);
    let red = replayed
        .clues
        .iter()
        .find(|clue| clue.turn == 19)
        .expect("Donald's red clue is interpreted");
    assert_eq!(red.focus, red_one);
    assert_eq!(
        red.focus_identities,
        IdentitySet::singleton(Card::new(Suit::Red, Rank::One))
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(red_one))
    );
}

/// User review (p4v0s1 #19, 2026-12-11): Bob's #11 play in the Early Game
/// gave Cathy Permission to Discard, so at #19 she knows the only useful
/// non-trash card her chop (slot 4, actually purple 1) can be is green 3.
/// An obvious clue still waiting elsewhere, such as a 5 Save on the chop of
/// the player after the observer, blocks the inference.
/// <https://hanabi.github.io/level-9/#permission-to-discard-ptd>
#[test]
fn permission_to_discard_clears_the_chop_unless_an_obvious_clue_waits() {
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn8-revision.json"
    ))
    .unwrap();
    let card = |suit, rank| Card::new(suit, rank);
    let chop = CardId::new(9);
    let state = replay.state_at_turn(18).unwrap();
    let cathy = state.view_for(PlayerId::new(2)).unwrap();
    let deductions = LogicalDeductions::new(cathy).unwrap();
    let replayed = replay_h_group(&deductions, HGroupProfile::Max);
    let excluded = replayed.cards.facts.excluded_identities(chop);
    for saved in [
        card(Suit::Red, Rank::One),
        card(Suit::Red, Rank::Two),
        card(Suit::Red, Rank::Five),
        card(Suit::Purple, Rank::Two),
        card(Suit::Purple, Rank::Five),
    ] {
        assert!(excluded.contains(saved), "{saved:?} excluded={excluded:?}");
    }
    assert!(!excluded.contains(card(Suit::Green, Rank::Three)));

    // p4v0s3 #19: Bob plays while Donald's chop is blue 5. That obvious
    // 5 Save may have been left for Cathy, so she learns nothing.
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s3-before-turn1-purple-revision.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(18).unwrap();
    let cathy = state.view_for(PlayerId::new(2)).unwrap();
    let deductions = LogicalDeductions::new(cathy).unwrap();
    let replayed = replay_h_group(&deductions, HGroupProfile::Max);
    assert!(
        !replayed.signals.iter().any(|signal| {
            signal.kind == HGroupMoveKind::PermissionToDiscard && signal.turn == 17
        }),
        "Donald's blue 5 Save was still available at #19"
    );

    // p4v0s9 #5 (user ruling): Donald plays, but he sees clean Play Clues for
    // Alice to give (Bob's green 1, Cathy's purple 1 or red 1), so Alice
    // learns nothing about her chop.
    let state = expert_replay_p4v0s9().state_at_turn(6).unwrap();
    let alice = state.view_for(PlayerId::new(0)).unwrap();
    let deductions = LogicalDeductions::new(alice).unwrap();
    let replayed = replay_h_group(&deductions, HGroupProfile::Max);
    assert!(
        !replayed.signals.iter().any(|signal| {
            signal.kind == HGroupMoveKind::PermissionToDiscard && signal.turn == 3
        }),
        "Donald saw Play Clues for Alice at #5"
    );
}

#[test]
fn a_chop_move_ignition_blind_play_tells_the_chop_moved_player_to_play() {
    // User-supplied p4v0s1 branch, #24: Donald clues 5 to Cathy, touching
    // her purple 5 one-away-from-chop. That Chop Moves her playable red 2,
    // which Donald could have Play Clued directly, so it is a Chop Move
    // Ignition: Alice blind-plays purple 2, then Cathy plays the Chop Moved
    // card. <https://hanabi.github.io/level-21/#the-chop-move-ignition-cmi-with-1-card-chop-moved>
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-chop-move-ignition-branch.json"
    ))
    .unwrap();
    let mut state = replay.state_at_turn(23).unwrap();
    let five = Action::Clue {
        target: PlayerId::new(2),
        clue: Clue::Rank(Rank::Five),
    };
    state.apply(five).unwrap();
    let red_two = CardId::new(18);
    let purple_two = CardId::new(24);
    let playable = |state: &hanabi_core::FullState, observer: u8| {
        let view = state.view_for(PlayerId::new(observer)).unwrap();
        infer_h_group(&LogicalDeductions::new(view).unwrap(), HGroupProfile::Max).playable_now
    };
    assert_eq!(playable(&state, 0), vec![purple_two], "Alice is ignited");
    // Control: before the blind-play, Cathy cannot tell a 5's Chop Move from
    // an Ignition, so her Chop Moved card is not yet playable.
    assert!(!playable(&state, 2).contains(&red_two));
    state.apply(Action::Play(purple_two)).unwrap();
    state.apply(Action::Discard(CardId::new(5))).unwrap();
    assert!(playable(&state, 2).contains(&red_two));

    // Negative control, p4v0s9 #16: Donald's blind-play completes the
    // Finesse from #10, so it is not a Chop Move Ignition of the #15 clue.
    let state = expert_replay_p4v0s9().state_at_turn(19).unwrap();
    let view = state.view_for(PlayerId::new(0)).unwrap();
    let replayed = replay_h_group(&LogicalDeductions::new(view).unwrap(), HGroupProfile::Max);
    assert!(
        !replayed
            .signals
            .iter()
            .any(|signal| signal.kind == HGroupMoveKind::ChopMoveIgnition)
    );
}

/// p4v0s1 #20 (user-authored line): Donald clues red to Cathy's red 2.
/// - Alice's slot 1 is already finessed as purple 2 (#19), so red 1 queues
///   on her slot 2 instead of Prompting slot 1 (Queued Finesse).
/// - Donald's slot 2 3 got a 3 Bluff at #1 (Bob blind-played purple 1), so
///   no one knows it as purple 3 from that clue.
/// - At #19 no other hand shows purple 3, so Donald knows his clued 3 is
///   the Reverse Prompt for Bob's purple 4.
///
/// Sources: <https://hanabi.github.io/level-5/#the-queued-finesse>,
/// <https://hanabi.github.io/level-13/#the-3-bluff>,
/// <https://hanabi.github.io/level-2/#the-reverse-finesse>
#[test]
fn red_to_cathy_queues_a_finesse_behind_alices_purple_two() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn8-revision.json"
    ))
    .expect("p4v0s1 fixture is valid");
    let state = replay.state_at_turn(19).expect("p4v0s1 #20 exists");
    let replay_for = |view: hanabi_core::PlayerView| {
        replay_h_group(&LogicalDeductions::new(view).unwrap(), HGroupProfile::Max)
    };
    let donalds_three = CardId::new(14);
    let purple_three = Card::new(Suit::Purple, Rank::Three);

    // The #1 3 Bluff leaves no purple 3 claim from that clue, even for
    // Cathy, who sees the card.
    let cathy = replay_for(state.view_for(PlayerId::new(2)).unwrap());
    assert_eq!(
        cathy.cards.facts.known_identity_before(donalds_three, 18),
        None
    );
    // Negative control: before the #19 purple clue Donald has no such play.
    let before = replay.state_at_turn(18).expect("p4v0s1 #19 exists");
    assert!(
        !replay_for(before.view_for(PlayerId::new(3)).unwrap())
            .pending_connections
            .iter()
            .any(|connection| connection.expected == purple_three),
    );
    for observer in [2, 3] {
        let replay = replay_for(state.view_for(PlayerId::new(observer)).unwrap());
        assert!(
            replay.pending_connections.iter().any(|connection| {
                connection.actor == PlayerId::new(3)
                    && connection.cards.first() == Some(&donalds_three)
                    && connection.expected == purple_three
            }),
            "observer {observer} must hold Donald's Reverse Prompt: {:#?}",
            replay.pending_connections,
        );
    }

    let red_to_cathy = Action::Clue {
        target: PlayerId::new(2),
        clue: Clue::Suit(Suit::Red),
    };
    let donald = LogicalDeductions::new(state.view_for(PlayerId::new(3)).unwrap()).unwrap();
    assert!(
        h_group_clue_candidates(&donald, HGroupProfile::Max)
            .iter()
            .any(|candidate| candidate.action == red_to_cathy),
        "red to Cathy is a legal Queued Finesse for Donald",
    );

    let mut after = state.clone();
    after.apply(red_to_cathy).unwrap();
    let alice = replay_for(after.view_for(PlayerId::new(0)).unwrap());
    let red_one = Card::new(Suit::Red, Rank::One);
    assert!(
        alice.pending_connections.iter().any(|connection| {
            connection.expected == red_one && connection.cards.first() == Some(&CardId::new(21))
        }),
        "red 1 queues on Alice's slot 2: {:#?}",
        alice.pending_connections,
    );
    assert!(
        !alice.pending_connections.iter().any(|connection| {
            connection.expected == red_one && connection.cards.contains(&CardId::new(24))
        }),
        "Alice's finessed slot 1 is not Prompted as red 1",
    );
}

/// p4v0s1 #1: Alice's 3 to Donald is a 3 Bluff on Bob's purple 1. The 3 Bluff
/// signal names the blind-played purple 1, never Donald's 3 (actually purple
/// 3). Once the 3 Bluff supersedes that clue's purple 3 reading, nothing may
/// leave the 3 "known" as purple 1, which made Bob's #18 purple to Donald
/// meaningless.
/// <https://hanabi.github.io/level-13/#the-3-bluff>
#[test]
fn three_bluff_names_only_the_blind_played_card() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn8-revision.json"
    ))
    .expect("p4v0s1 fixture is valid");
    let donalds_three = CardId::new(14);
    let bobs_purple_one = CardId::new(7);
    let purple_one = Card::new(Suit::Purple, Rank::One);
    let replay_for = |state: &hanabi_core::FullState, observer: u8| {
        replay_h_group(
            &LogicalDeductions::new(state.view_for(PlayerId::new(observer)).unwrap()).unwrap(),
            HGroupProfile::Max,
        )
    };
    // Negative control: the Bluff does promise Bob's blind-played card.
    let after_clue = replay.state_at_turn(1).expect("p4v0s1 #2 exists");
    assert_eq!(
        replay_for(&after_clue, 1)
            .cards
            .facts
            .known_identity(bobs_purple_one),
        Some(purple_one)
    );
    let bob_turn = replay.state_at_turn(17).expect("p4v0s1 #18 exists");
    for observer in 0..4 {
        assert_ne!(
            replay_for(&bob_turn, observer)
                .cards
                .facts
                .known_identity(donalds_three),
            Some(purple_one),
            "observer {observer}"
        );
    }
}

/// p4v0s1 #20, engine line green to Bob. The user's review: Alice
/// blind-plays purple 2 at #21 because of #19's purple to Bob.
/// - Donald cannot see his own two clued 3s, but his replay holds the #19
///   Prompt on his slot 2 3 (actually purple 3). Alice sees that card, so
///   Donald's model of her shows it as purple 3 under that hypothesis.
/// - His other cards, including the other 3 (actually red 3), stay unknown.
/// - The projected Alice therefore reads #19 and blind-plays purple 2
///   instead of discarding.
///
/// Source: <https://hanabi.github.io/level-2/#the-reverse-finesse>
#[test]
fn donalds_model_of_alice_keeps_her_purple_two_finesse() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn8-revision.json"
    ))
    .expect("p4v0s1 fixture is valid");
    let mut state = replay.state_at_turn(19).expect("p4v0s1 #20 exists");
    state
        .apply(Action::Clue {
            target: PlayerId::new(1),
            clue: Clue::Suit(Suit::Green),
        })
        .unwrap();
    let source = state.view_for(PlayerId::new(3)).unwrap();
    let alice_slot_one = CardId::new(24);
    let donalds_prompted_three = CardId::new(14);
    let (deductions, replay) =
        crate::h_group::PerspectiveProjector::new(&source, HGroupProfile::Max)
            .project(
                PlayerId::new(0),
                crate::h_group::PerspectiveDepth::NestedRecipients,
            )
            .unwrap();
    for card in &deductions.view().hands[3] {
        let expected =
            (card.id == donalds_prompted_three).then(|| Card::new(Suit::Purple, Rank::Three));
        assert_eq!(card.identity, expected, "Donald's {:?}", card.id);
    }
    let inferred = infer_h_group_from_replay(&deductions, replay, HGroupProfile::Max);
    assert_eq!(inferred.playable_now, vec![alice_slot_one]);
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(alice_slot_one))
    );
}

/// p4v0s1 #20, user review of red to Cathy versus 2 to Cathy. Both touch only
/// Cathy's red 2:
/// - red puts it in the superposition red 1 / red 2 (if Alice's red 1 is
///   finessed);
/// - 2 puts it in green 2 / red 2 (if red 1 is finessed).
///
/// Alice's #21 blind-play of purple 2 does not collapse either one, because
/// the red 1 Finesse could be queued behind it, so Cathy waits another round.
/// The recorded line collapses red to red 2 when Alice blind-plays red 1 at
/// #25. The 2 branch is hypothetical and replays the recorded #21 and #22.
/// <https://hanabi.github.io/level-5/#the-queued-finesse>
#[test]
fn cathys_red_two_superposition_waits_for_the_queued_finesse() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn8-revision.json"
    ))
    .expect("p4v0s1 fixture is valid");
    let cathy = PlayerId::new(2);
    let red_two = CardId::new(18);
    let card = |suit, rank| Card::new(suit, rank);
    let cathys_note = |state: &hanabi_core::FullState| {
        let deductions = LogicalDeductions::new(state.view_for(cathy).unwrap()).unwrap();
        let inferred = infer_h_group(&deductions, HGroupProfile::Max);
        let note = inferred
            .cards
            .iter()
            .find(|note| note.card == red_two)
            .expect("Cathy has a note on her red 2")
            .identities
            .iter()
            .collect::<Vec<_>>();
        (note, inferred.playable_now.contains(&red_two))
    };

    let red_superposition = vec![card(Suit::Red, Rank::One), card(Suit::Red, Rank::Two)];
    for turn in 20..=24 {
        let state = replay
            .state_at_turn(turn)
            .expect("recorded position exists");
        assert_eq!(
            cathys_note(&state),
            (red_superposition.clone(), false),
            "#{}",
            turn + 1
        );
    }
    let after_red_one = replay.state_at_turn(25).expect("p4v0s1 #26 exists");
    assert_eq!(
        cathys_note(&after_red_one),
        (vec![card(Suit::Red, Rank::Two)], true)
    );

    let mut two_branch = replay.state_at_turn(19).expect("p4v0s1 #20 exists");
    two_branch
        .apply(Action::Clue {
            target: cathy,
            clue: Clue::Rank(Rank::Two),
        })
        .unwrap();
    let two_superposition = vec![card(Suit::Red, Rank::Two), card(Suit::Green, Rank::Two)];
    for recorded in [
        Action::Play(CardId::new(24)),
        Action::Discard(CardId::new(16)),
    ] {
        assert_eq!(cathys_note(&two_branch), (two_superposition.clone(), false));
        two_branch.apply(recorded).unwrap();
    }
    assert_eq!(cathys_note(&two_branch), (two_superposition, false));
}

/// p4v0s1 #20: red to Cathy and 2 to Cathy are the same move (same touched
/// red 2, same Queued Finesse on Alice's red 1). Red also tells Cathy's green
/// 4 it is not red, so it outranks 2. Green to Bob is a different move and is
/// not paired with either.
#[test]
fn red_to_cathy_outranks_the_same_move_two_to_cathy() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn8-revision.json"
    ))
    .expect("p4v0s1 fixture is valid");
    let state = replay.state_at_turn(19).expect("p4v0s1 #20 exists");
    let deductions = LogicalDeductions::new(state.view_for(PlayerId::new(3)).unwrap()).unwrap();
    let decision =
        crate::h_group::decision::analyze_h_group_convention(&deductions, HGroupProfile::Max);
    let clue = |target, clue| Action::Clue {
        target: PlayerId::new(target),
        clue,
    };
    assert_eq!(
        decision.same_move_preferences,
        vec![(
            clue(2, Clue::Suit(Suit::Red)),
            clue(2, Clue::Rank(Rank::Two))
        )]
    );
}

/// p4v0s1 #17 (user-supplied line), engine-projected branch: Alice plays her
/// red 2 (#18, as recorded), Bob plays blue 5, and Cathy clues purple to Bob
/// on his purple 4. Donald holds unclued purple 2 in slot 1 and the
/// 3-clued purple 3 in slot 2.
///
/// The real Donald reads a Finesse on his purple 2 and a Prompt on his clued
/// 3, so he must blind-play. Alice's model of Donald must read the same,
/// even though Alice's own cards are blank in that model:
/// - Alice's unseen card cannot outrank Donald's clued Prompt candidate;
/// - Donald's clued 3s rule out a Double Bluff through Alice's blank card.
///
/// Before the fix, the model passed back (AFPB) and Donald discarded.
/// Consistency invariant; the projected branch is not a reviewed line.
/// <https://hanabi.github.io/level-2/#the-prompt>
#[test]
fn alices_model_of_donald_keeps_his_finesse_and_prompt() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"
    ))
    .expect("p4v0s1 fixture is valid");
    let mut state = replay.state_at_turn(16).expect("p4v0s1 #17 exists");
    let purple = |rank| Card::new(Suit::Purple, rank);
    let (alice, bob, donald) = (PlayerId::new(0), PlayerId::new(1), PlayerId::new(3));
    let (purple_two, clued_three) = (CardId::new(24), CardId::new(14));
    assert_eq!(state.card(purple_two), Some(purple(Rank::Two)));
    assert_eq!(state.card(clued_three), Some(purple(Rank::Three)));
    for action in [
        Action::Play(CardId::new(18)),
        Action::Play(CardId::new(17)),
        Action::Clue {
            target: bob,
            clue: Clue::Suit(Suit::Purple),
        },
    ] {
        state.apply(action).unwrap();
    }
    let reading = |deductions: &LogicalDeductions| {
        let replay = crate::h_group::replay_h_group(deductions, HGroupProfile::Max);
        let connections = replay
            .pending_connections
            .iter()
            .filter(|connection| connection.actor == donald)
            .map(|connection| (connection.cards[0], connection.expected))
            .collect::<Vec<_>>();
        let double_bluff = replay
            .signals
            .iter()
            .any(|signal| signal.kind == HGroupMoveKind::DoubleBluff);
        let decision =
            crate::h_group::decision::analyze_h_group_convention(deductions, HGroupProfile::Max);
        (connections, double_bluff, decision.forced_action)
    };
    let expected = (
        vec![
            (purple_two, purple(Rank::Two)),
            (clued_three, purple(Rank::Three)),
        ],
        false,
        Some(Action::Play(purple_two)),
    );

    // Negative control: the real Donald sees Alice's hand.
    let real = LogicalDeductions::new(state.view_for(donald).unwrap()).unwrap();
    assert_eq!(reading(&real), expected);

    let alice_view = state.view_for(alice).unwrap();
    let (model, _) = PerspectiveProjector::new(&alice_view, HGroupProfile::Max)
        .project(donald, PerspectiveDepth::NestedRecipients)
        .expect("Alice can model Donald");
    assert!(
        model.view().hands[alice.index()]
            .iter()
            .all(|card| card.identity.is_none())
    );
    assert_eq!(reading(&model), expected);

    // Donald plays before Bob, so Cathy's clue is no Reverse Finesse.
    // https://hanabi.github.io/level-2/#the-reverse-finesse
    let alice_reading = crate::h_group::replay_h_group(
        &LogicalDeductions::new(alice_view).unwrap(),
        HGroupProfile::Max,
    );
    assert!(
        !alice_reading
            .signals
            .iter()
            .any(|signal| signal.turn == 16 && signal.kind == HGroupMoveKind::ReverseFinesse)
    );
}

/// p4v0s1 #19 (user-supplied line): Bob clues purple to Alice on her purple 5.
/// Donald holds unclued purple 2 (slot 1), the 3-clued purple 3 (slot 2), and
/// unclued purple 4 (slot 4): a Double Finesse on Donald around a Prompt.
/// Cathy, the very next player, has no blind play, so this is no 5 Color
/// Ejection; Donald cannot see his hand but must keep the Double Finesse,
/// and after Cathy's discard (#20) he blind-plays purple 2 (#21, as recorded).
/// - <https://hanabi.github.io/level-2/#the-double-finesse--triple-finesse--quadruple-finesse>
/// - <https://hanabi.github.io/level-16/#the-5-color-ejection-5ce>
#[test]
fn donald_reads_the_double_finesse_on_his_own_hand() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn19-blue-five-revision.json"
    ))
    .expect("p4v0s1 fixture is valid");
    let purple = |rank| Card::new(Suit::Purple, rank);
    let (bob, cathy, donald) = (PlayerId::new(1), PlayerId::new(2), PlayerId::new(3));
    let (purple_two, purple_four) = (CardId::new(24), CardId::new(12));
    let expected = vec![
        (purple_two, purple(Rank::Two)),
        (CardId::new(14), purple(Rank::Three)),
        (purple_four, purple(Rank::Four)),
    ];
    // After Bob's clue every non-target player, including Donald, reads the
    // same three connections; nobody reads a 5 Color Ejection.
    let after_clue = replay.state_at_turn(18).expect("p4v0s1 #19 exists");
    for player in [bob, cathy, donald] {
        let deductions = LogicalDeductions::new(after_clue.view_for(player).unwrap()).unwrap();
        let reading = crate::h_group::replay_h_group(&deductions, HGroupProfile::Max);
        assert_eq!(
            reading
                .pending_connections
                .iter()
                .filter(|connection| connection.actor == donald)
                .map(|connection| (connection.cards[0], connection.expected))
                .collect::<Vec<_>>(),
            expected,
            "{player:?}"
        );
        assert!(
            !reading
                .signals
                .iter()
                .any(|signal| signal.turn == 17 && signal.kind == HGroupMoveKind::FiveColorEjection),
            "{player:?}"
        );
        // Donald acts before Alice, and his Prompted 3 really is purple 3:
        // a Prompt + Finesse, neither a Reverse nor a Hidden Finesse.
        // - https://hanabi.github.io/level-2/#the-reverse-finesse
        // - https://hanabi.github.io/level-5/#the-hidden-finesse
        assert!(
            !reading.signals.iter().any(|signal| signal.turn == 17
                && matches!(
                    signal.kind,
                    HGroupMoveKind::ReverseFinesse | HGroupMoveKind::HiddenFinesse
                )),
            "{player:?}"
        );
    }
    // Cathy discards purple 1 (#20); Donald then blind-plays purple 2.
    let donald_turn = replay.state_at_turn(19).expect("p4v0s1 #21 exists");
    assert_eq!(donald_turn.current_player(), donald);
    let deductions = LogicalDeductions::new(donald_turn.view_for(donald).unwrap()).unwrap();
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(purple_two))
    );
}

/// p4v0s1 #18 (user ruling): Bob may clue purple to Alice on her purple 5
/// even though Cathy's 4 (actually green 4) still allows purple 4. Cathy sees
/// the purple 4 in Donald's Finesse Position behind his purple 2, so she does
/// not assume a Prompt on her own 4. "cathy sees p4 on finesse position, so
/// cathy wouldn't assume a prompt."
/// - <https://hanabi.github.io/beginner/finesse>
/// - <https://hanabi.github.io/level-2/#the-double-finesse--triple-finesse--quadruple-finesse>
#[test]
fn giver_admits_a_double_finesse_past_a_clued_card_that_sees_the_connector() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"
    ))
    .expect("p4v0s1 fixture is valid");
    let state = replay.state_at_turn(17).expect("p4v0s1 #18 exists");
    let bob = PlayerId::new(1);
    assert_eq!(state.current_player(), bob);
    let deductions = LogicalDeductions::new(state.view_for(bob).unwrap()).unwrap();
    let reading = crate::h_group::replay_h_group(&deductions, HGroupProfile::Max);
    let purple = Action::Clue {
        target: PlayerId::new(0),
        clue: Clue::Suit(Suit::Purple),
    };
    let batch =
        crate::h_group::candidate_pipeline::compile(&deductions, HGroupProfile::Max, &reading);
    assert!(
        batch
            .admitted
            .iter()
            .any(|candidate| candidate.action == purple),
        "{:?}",
        batch
            .rejected
            .iter()
            .filter(|rejected| rejected.action == purple)
            .map(|rejected| rejected.reason)
            .collect::<Vec<_>>()
    );
}

/// p4v0s1 #20, Cathy's view: red to Donald is a Tempo Clue on his red 3 whose
/// Chop Move spills over to Alice's chop (user ruling). Cathy sees that card
/// is yellow 1, already played, so the clue's only extra meaning protects
/// trash. A TCCM is not a valuable Tempo Clue, and chop moving trash gets no
/// new useful play or save, so Cathy may not give it (user: "what is the
/// point of chop moving yellow 1? yellow 1 is trash, that is nonsensical").
/// - <https://hanabi.github.io/level-6/#the-tempo-clue-chop-move-tccm>
/// - <https://hanabi.github.io/level-1/#minimum-clue-value-principle>
#[test]
fn giver_rejects_a_tempo_clue_whose_spillover_chop_moves_trash() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn19-blue-five-revision.json"
    ))
    .expect("p4v0s1 fixture is valid");
    let state = replay.state_at_turn(18).expect("p4v0s1 #20 exists");
    let cathy = PlayerId::new(2);
    assert_eq!(state.current_player(), cathy);
    let view = state.view_for(cathy).unwrap();
    let alice_chop = view.hands[0][0].identity.expect("Cathy sees Alice's chop");
    assert_eq!(alice_chop, Card::new(Suit::Yellow, Rank::One));
    assert_eq!(view.play_stacks[Suit::Yellow.index()].len(), 2);
    let deductions = LogicalDeductions::new(view).unwrap();
    let reading = crate::h_group::replay_h_group(&deductions, HGroupProfile::Max);
    let red = Action::Clue {
        target: PlayerId::new(3),
        clue: Clue::Suit(Suit::Red),
    };
    let batch =
        crate::h_group::candidate_pipeline::compile(&deductions, HGroupProfile::Max, &reading);
    assert!(
        !batch
            .admitted
            .iter()
            .any(|candidate| candidate.action == red),
        "red to Donald was admitted"
    );
}

/// Hypothetical branch from p4v0s1 #20 (after the user's #19 purple to
/// Alice): Cathy clues red to Donald instead of discarding. Donald's purple 3
/// Prompt still allows his clued 3; the red clue only excludes his slot 3
/// fallback alternative. Donald keeps the Double Finesse and, by Finesse
/// urgency, blind-plays purple 2 before his newly clued red 3.
/// - <https://hanabi.github.io/level-2/#the-prompt--finesse>
/// - <https://hanabi.github.io/beginner/finesse>
#[test]
fn clue_excluding_a_fallback_alternative_keeps_the_double_finesse() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn19-blue-five-revision.json"
    ))
    .expect("p4v0s1 fixture is valid");
    let donald = PlayerId::new(3);
    let purple = |rank| Card::new(Suit::Purple, rank);
    let mut state = replay.state_at_turn(18).expect("p4v0s1 #20 exists");
    assert_eq!(state.current_player(), PlayerId::new(2));
    state
        .apply(Action::Clue {
            target: donald,
            clue: Clue::Suit(Suit::Red),
        })
        .unwrap();
    let deductions = LogicalDeductions::new(state.view_for(donald).unwrap()).unwrap();
    let reading = crate::h_group::replay_h_group(&deductions, HGroupProfile::Max);
    assert_eq!(
        reading
            .pending_connections
            .iter()
            .map(|connection| (connection.cards.clone(), connection.expected))
            .collect::<Vec<_>>(),
        vec![
            (vec![CardId::new(24)], purple(Rank::Two)),
            (vec![CardId::new(14)], purple(Rank::Three)),
            (vec![CardId::new(12)], purple(Rank::Four)),
        ]
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(24)))
    );
}

/// Hypothetical branch from p4v0s1 #20 (after the user's #19 purple to
/// Alice): Cathy clues red to Donald, filling in his 3-clued red 3. User
/// rulings: his slot-2 3 does not block a red Prompt because it is already
/// known to be exactly purple 3, so this Tempo Clue is not valuable and, in a
/// normal situation, is a TCCM. Every Donald card is gotten (Double Finesse
/// plus the 3 clue), so the Chop Move spills over to Alice's chop.
/// - <https://hanabi.github.io/level-6/#the-tempo-clue-chop-move-tccm>
/// - <https://hanabi.github.io/extras/chop-moves/#spillover-chop-move>
#[test]
fn tempo_clue_to_a_fully_gotten_hand_spills_the_chop_move_over() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn19-blue-five-revision.json"
    ))
    .expect("p4v0s1 fixture is valid");
    let mut state = replay.state_at_turn(18).expect("p4v0s1 #20 exists");
    assert_eq!(state.current_player(), PlayerId::new(2));
    state
        .apply(Action::Clue {
            target: PlayerId::new(3),
            clue: Clue::Suit(Suit::Red),
        })
        .unwrap();
    let alice_chop = CardId::new(1);
    for player in [1, 2, 3].map(PlayerId::new) {
        let deductions = LogicalDeductions::new(state.view_for(player).unwrap()).unwrap();
        let reading = crate::h_group::replay_h_group(&deductions, HGroupProfile::Max);
        let kinds = reading
            .signals
            .iter()
            .filter(|signal| signal.turn == 18)
            .map(|signal| signal.kind)
            .collect::<Vec<_>>();
        assert!(
            reading.signals.iter().any(|signal| signal.turn == 18
                && signal.kind == HGroupMoveKind::SpilloverChopMove
                && signal.target == Some(PlayerId::new(0))
                && signal.cards == [alice_chop]),
            "{player:?}: {kinds:?}"
        );
        assert!(
            !kinds.contains(&HGroupMoveKind::Stall),
            "{player:?}: {kinds:?}"
        );
        assert!(reading.cards.chop_moved.contains(&alice_chop), "{player:?}");
    }
}

/// Recognition is the single source of a clue's meaning. At each position,
/// some player's prospective reading must name every admitted clue's kind,
/// and a Tempo kind must agree with the giver's own reading: a clue read as a Tempo Clue is admitted as the Tempo
/// kind that reading names (or a kind the reading also records), and a Tempo
/// kind needs that reading.
/// - p4v0s415 #30 and #31: blue to Alice on her clued blue 5 reads as a TCCM
///   on her purple 3; generation also proposed it as a Play Clue.
/// - p4v0s1 #20: Cathy's red to Donald reads as a Spillover TCCM onto trash
///   (user rulings), so no Tempo kind may be admitted for it.
/// - <https://hanabi.github.io/level-6/#the-tempo-clue>
#[test]
fn admitted_clue_kinds_agree_with_the_readings() {
    let positions = [
        (
            include_str!("../../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"),
            29,
        ),
        (
            include_str!("../../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"),
            30,
        ),
        (
            include_str!("fixtures/game-p4v0s1-before-turn19-blue-five-revision.json"),
            18,
        ),
    ];
    let tempo_kinds = [HGroupMoveKind::TempoClue, HGroupMoveKind::TempoClueChopMove];
    let mut checked_tempo = 0;
    for (json, turn) in positions {
        let replay = HanabiLiveReplay::from_json(json).unwrap();
        let state = replay.state_at_turn(turn).unwrap();
        let player = state.current_player();
        let deductions = LogicalDeductions::new(state.view_for(player).unwrap()).unwrap();
        let reading = crate::h_group::replay_h_group(&deductions, HGroupProfile::Max);
        let batch =
            crate::h_group::candidate_pipeline::compile(&deductions, HGroupProfile::Max, &reading);
        let view = deductions.view();
        for candidate in &batch.admitted {
            let Action::Clue { target, clue } = candidate.action else {
                continue;
            };
            let Some(kind) = candidate.move_kind() else {
                continue;
            };
            let touched = view.hands[target.index()]
                .iter()
                .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
                .map(|card| card.id)
                .collect::<Vec<_>>();
            let tempo = crate::h_group::prospective::prospective_tempo_reading(
                view,
                HGroupProfile::Max,
                target,
                clue,
                &touched,
            );
            let signals = crate::h_group::prospective::compiled_prospective_clue(
                view,
                HGroupProfile::Max,
                target,
                clue,
                &touched,
            )
            .and_then(|compiled| compiled.signal_kinds(player))
            .unwrap_or_default();
            let context = format!(
                "#{} {:?}: {kind:?}, reading {tempo:?}",
                turn + 1,
                candidate.action
            );
            // Every kind, not only Tempo: some player's reading must name it.
            assert!(
                crate::h_group::candidate_pipeline::reading_names(
                    view,
                    HGroupProfile::Max,
                    target,
                    clue,
                    &touched,
                    kind,
                ),
                "{context}: no player reads {kind:?}"
            );
            match tempo.map(|record| record.reading) {
                None => assert!(!tempo_kinds.contains(&kind), "{context}"),
                Some(reading) => {
                    checked_tempo += 1;
                    let named = if matches!(
                        reading,
                        crate::h_group::facts::TempoReading::ChopMove { .. }
                    ) {
                        HGroupMoveKind::TempoClueChopMove
                    } else {
                        HGroupMoveKind::TempoClue
                    };
                    assert!(
                        kind == named || (!tempo_kinds.contains(&kind) && signals.contains(&kind)),
                        "{context}"
                    );
                }
            }
        }
    }
    assert!(checked_tempo > 0, "no admitted Tempo Clue was checked");
}

/// p4v0s415 #30: blue to Alice on her clued blue 5 is a TCCM on her purple 3
/// (positive control for `giver_rejects_a_tempo_clue_whose_spillover_chop_moves_trash`).
/// Its Chop Move protects a useful card, so Minimum Clue Value passes through
/// the same Chop Move credit every Chop Move uses.
/// <https://hanabi.github.io/level-6/#the-tempo-clue-chop-move-tccm>
#[test]
fn a_tempo_clue_chop_move_onto_a_useful_card_has_value() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(29).unwrap();
    let deductions =
        LogicalDeductions::new(state.view_for(state.current_player()).unwrap()).unwrap();
    let reading = crate::h_group::replay_h_group(&deductions, HGroupProfile::Max);
    let blue = Action::Clue {
        target: PlayerId::new(0),
        clue: Clue::Suit(Suit::Blue),
    };
    let batch =
        crate::h_group::candidate_pipeline::compile(&deductions, HGroupProfile::Max, &reading);
    let admitted = batch
        .admitted
        .into_iter()
        .find(|candidate| candidate.action == blue)
        .expect("blue to Alice is admitted");
    assert_eq!(
        admitted.move_kind(),
        Some(HGroupMoveKind::TempoClueChopMove)
    );
    let explanation = admitted.explanation();
    let value = explanation.validation.unwrap().minimum_clue_value;
    assert_eq!(value.verdict, crate::PrincipleVerdict::Pass);
    assert_eq!(value.new_cards, 1);
}

/// A Bluff signal lists `[blind-played card, focus]` and names the blind
/// card's identity. Every Bluff variant (Self, Hard, Critical Color, Good
/// Touch, 3) must claim only the blind card, never its focus: a Bluff's focus
/// is one-away, not the blind-played identity. 0de072b fixed this for the 3
/// Bluff only; the generic claim path still claimed the focus for the others.
/// <https://hanabi.github.io/level-2/#the-bluff>
#[test]
fn bluff_variants_never_claim_their_focus_is_the_blind_identity() {
    let fixtures = [
        include_str!("../../../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"),
        include_str!("../../../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"),
        include_str!("fixtures/game-p4v0s3-before-turn1-purple-revision.json"),
        include_str!("../../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"),
        include_str!("../../../../hanabi-protocol/tests/fixtures/game-p4v0s9.json"),
    ];
    let bluff_kinds = [
        HGroupMoveKind::Bluff,
        HGroupMoveKind::ThreeBluff,
        HGroupMoveKind::SelfBluff,
        HGroupMoveKind::HardBluff,
        HGroupMoveKind::CriticalColorBluff,
        HGroupMoveKind::GoodTouchBluff,
    ];
    let mut checked = 0;
    for json in fixtures {
        let replay = HanabiLiveReplay::from_json(json).unwrap();
        let last = u32::try_from(replay.actions.len()).unwrap();
        for turn in [last / 2, last] {
            let state = replay.state_at_turn(turn).unwrap();
            for player in 0..4u8 {
                let deductions =
                    LogicalDeductions::new(state.view_for(PlayerId::new(player)).unwrap()).unwrap();
                let reading = crate::h_group::replay_h_group(&deductions, HGroupProfile::Max);
                for signal in reading.signals.iter().filter(|signal| {
                    bluff_kinds.contains(&signal.kind)
                        && signal.cards.len() >= 2
                        && signal.identity.is_some()
                }) {
                    checked += 1;
                    let focus = *signal.cards.last().unwrap();
                    assert!(
                        !reading.cards.facts.identity_claims().iter().any(|claim| {
                            claim.turn == signal.turn
                                && claim.source == signal.kind
                                && claim.cards.contains(&focus)
                        }),
                        "{:?} at turn {} claims its focus is {:?}",
                        signal.kind,
                        signal.turn,
                        signal.identity
                    );
                }
            }
        }
    }
    assert!(checked > 50, "{checked}");
}

/// p4v0s1 #18, branching from the reviewed position along the engine's own
/// forecast of the fixture move: Bob clues purple to Alice (#19), Cathy
/// discards (#20), Donald blind-plays purple 2 (#21), Alice clues green to
/// Cathy (#22), Bob plays blue 5 (#23), Cathy plays green 1 (#24), Donald
/// plays his Prompted purple 3 (#25). Alice sees both purple 4s (Donald's
/// and Bob's), so her purple card cannot be purple 4: it is purple 5,
/// through Donald's purple 4 on his Finesse Position. She must neither
/// discard it as the already-played purple 2 nor play it before Donald's
/// purple 4. Before the fix the reading never considered purple 5 for the
/// receiver and fell back to purple 2, and she discarded it.
/// <https://hanabi.github.io/level-2/#the-double-finesse--triple-finesse--quadruple-finesse>
#[test]
fn alice_reads_purple_five_when_she_sees_both_purple_fours() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-turn18-purple-double-finesse-branch.json"
    ))
    .unwrap();
    let purple = CardId::new(22);
    let alice = PlayerId::new(0);
    let state = replay.state_at_turn(24).unwrap();
    let deductions = LogicalDeductions::new(state.view_for(alice).unwrap()).unwrap();
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    let identities = inferred
        .cards
        .iter()
        .find(|card| card.card == purple)
        .unwrap()
        .identities;
    assert_eq!(
        identities,
        IdentitySet::singleton(Card::new(Suit::Purple, Rank::Five))
    );
    let action = select_h_group_action(&deductions, HGroupProfile::Max).unwrap();
    assert_ne!(action, Action::Discard(purple));
    assert_ne!(action, Action::Play(purple));
    // She still expects Donald's purple 4 Finesse: that card is reserved,
    // not Donald's chop.
    let reading = crate::h_group::replay_h_group(&deductions, HGroupProfile::Max);
    assert!(reading.pending_connections.iter().any(|connection| {
        connection.actor == PlayerId::new(3)
            && connection.cards == [CardId::new(12)]
            && connection.expected == Card::new(Suit::Purple, Rank::Four)
            && connection.kind == HGroupConnectionKind::Finesse
    }));
    // Negative control: before Donald's blind play the direct purple 2 is
    // still a live reading, so the clue is not yet settled as purple 5.
    let state = replay.state_at_turn(18).unwrap();
    let deductions = LogicalDeductions::new(state.view_for(alice).unwrap()).unwrap();
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    assert_ne!(
        inferred
            .cards
            .iter()
            .find(|card| card.card == purple)
            .unwrap()
            .identities,
        IdentitySet::singleton(Card::new(Suit::Purple, Rank::Five))
    );
}

/// Continuing that branch: Alice clues red to Donald at #26 on his red 3,
/// which he knows only as a 3. It is a Tempo Clue, and its Chop Move lands
/// on his yellow 5, not on the purple 4 still reserved by the Double
/// Finesse. Nobody reads a Replay Double Ignition: that needs a re-clue of a
/// card already globally known to be playable.
/// <https://hanabi.github.io/level-6/#the-tempo-clue-chop-move-tccm>
/// <https://hanabi.github.io/level-21/#the-replay-double-ignition-rdi>
#[test]
fn red_to_donald_after_the_double_finesse_is_a_tccm_on_his_chop() {
    let mut fixture: serde_json::Value = serde_json::from_str(include_str!(
        "fixtures/game-p4v0s1-turn18-purple-double-finesse-branch.json"
    ))
    .unwrap();
    fixture["actions"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!(
            {"type": "clue", "receiverIndex": 3, "clue": {"type": "color", "color": 0}}
        ));
    let replay = HanabiLiveReplay::from_json(&fixture.to_string()).unwrap();
    let state = replay.state_at_turn(25).unwrap();
    for observer in 0..4 {
        let deductions =
            LogicalDeductions::new(state.view_for(PlayerId::new(observer)).unwrap()).unwrap();
        let reading = crate::h_group::replay_h_group(&deductions, HGroupProfile::Max);
        let at_clue = |kind| {
            reading
                .signals
                .iter()
                .find(|signal| signal.turn == 24 && signal.kind == kind)
                .map(|signal| signal.cards.clone())
        };
        assert_eq!(
            at_clue(HGroupMoveKind::TempoClueChopMove),
            Some(vec![CardId::new(27)]),
            "observer {observer}"
        );
        for kind in [
            HGroupMoveKind::ReplayDoubleIgnition,
            HGroupMoveKind::ChopMoveIgnition,
        ] {
            assert_eq!(at_clue(kind), None, "observer {observer} {kind:?}");
        }
    }
}

/// p4v0s1 #31: Bob's red to Alice touches her red 5. Donald's clued red 3 is
/// Prompted, and Cathy sees no red 4 in any other hand, so the red 4 must be
/// on her own Finesse Position. She waits for Donald's red 3, but her reading
/// must not depend on whose turn it is: it holds through #32 and #33 and
/// becomes a blind-play obligation once red 3 is played.
/// <https://hanabi.github.io/level-2/#the-reverse-finesse>
#[test]
fn cathy_keeps_her_red_four_finesse_behind_donalds_prompt() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"
    ))
    .expect("p4v0s1 fixture is valid");
    let cathy = PlayerId::new(2);
    let red_four = CardId::new(28);
    for turn in [30_u32, 31, 32] {
        let state = replay.state_at_turn(turn).expect("position exists");
        let deductions = LogicalDeductions::new(state.view_for(cathy).unwrap()).unwrap();
        let replay_state = replay_h_group(&deductions, HGroupProfile::Max);
        assert!(
            replay_state.pending_connections.iter().any(|connection| {
                connection.actor == cathy
                    && connection.kind == HGroupConnectionKind::Finesse
                    && connection.expected == Card::new(Suit::Red, Rank::Four)
                    && connection.cards.first() == Some(&red_four)
            }),
            "after {turn} actions Cathy reads the Finesse on her slot-1 card: {:?}",
            replay_state.pending_connections
        );
        let note = infer_h_group_from_replay(&deductions, replay_state, HGroupProfile::Max)
            .cards
            .into_iter()
            .find(|note| note.card == red_four)
            .expect("Cathy has a note on her Finesse Position");
        assert_eq!(
            note.promised_identity,
            Some(Card::new(Suit::Red, Rank::Four))
        );
        assert_eq!(
            note.play_obligation.is_some(),
            turn == 32,
            "Cathy blind-plays only after Donald's red 3 (after {turn} actions)"
        );
    }
}

/// p4v0s1 #5: Donald's 4 to Cathy Prompts Bob's clued blue 2, then Finesses
/// Alice's blue 3. A Double Bluff starts with the first player's immediate
/// blind play, so it does not apply when Alice must wait for Bob's Prompt, even
/// in Bob's own model of Alice, where his Finesse Position is hidden.
/// Otherwise that model forces Alice to blind-play before Bob's blue 2.
/// <https://hanabi.github.io/level-15/#the-double-bluff>
#[test]
fn a_blind_play_behind_a_prompt_is_not_a_double_bluff() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"
    ))
    .expect("p4v0s1 fixture is valid");
    let state = replay
        .state_at_turn(6)
        .expect("position after Bob's blue 1");
    let alice = PlayerId::new(0);
    let bob_view = state.view_for(PlayerId::new(1)).unwrap();
    let (deductions, modelled) = PerspectiveProjector::new(&bob_view, HGroupProfile::Max)
        .project(alice, PerspectiveDepth::NestedRecipients)
        .expect("Bob can model Alice");
    assert!(
        !modelled
            .signals
            .iter()
            .any(|signal| signal.kind == HGroupMoveKind::DoubleBluff),
        "Donald's 4 to Cathy is a Prompt + Finesse, not a Double Bluff"
    );
    assert!(
        modelled.pending_connections.iter().any(|connection| {
            connection.actor == alice
                && connection.kind == HGroupConnectionKind::Finesse
                && connection.expected == Card::new(Suit::Blue, Rank::Three)
        }),
        "Alice still reads the Finesse on her blue 3"
    );
    let inferred = infer_h_group_from_replay(&deductions, modelled, HGroupProfile::Max);
    assert!(
        inferred.playable_now.is_empty(),
        "Alice waits for Bob's blue 2: {:?}",
        inferred.playable_now
    );
}

/// p4v0s3, branching from #1 (user review, 2026-12-12): Alice clues purple to
/// Cathy, Bob blind-plays yellow 1, Cathy clues yellow to Bob, Donald
/// blind-plays yellow 2, and Alice clues yellow to Donald, Prompting Bob's
/// yellow 3. Cathy's chop is yellow 5 and she has no play, so Bob must
/// protect it before playing. The user ruled that yellow to Cathy is at least
/// as good as 5 to Cathy there. Both clues get the card, so both satisfy the
/// obligation; a clue to another player does not.
/// The list of clues allowed ahead of Bob's due Prompt used a narrower test
/// than the protection requirement and dropped the yellow clue.
/// <https://hanabi.github.io/level-1/#save-principle>
#[test]
fn a_play_clue_on_the_endangered_chop_satisfies_the_save_before_a_due_play() {
    use hanabi_core::{Clue, Rank, Suit};
    let clue = |target: u8, clue: Clue| Action::Clue {
        target: PlayerId::new(target),
        clue,
    };
    let mut state = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s3-before-turn1-purple-revision.json"
    ))
    .expect("p4v0s3 fixture is valid")
    .state_at_turn(0)
    .expect("p4v0s3 #1 exists");
    for action in [
        clue(2, Clue::Suit(Suit::Purple)),
        Action::Play(CardId::new(4)),
        clue(1, Clue::Suit(Suit::Yellow)),
        Action::Play(CardId::new(13)),
        clue(3, Clue::Suit(Suit::Yellow)),
    ] {
        state.apply(action).expect("the branch is legal");
    }
    assert_eq!(state.score(), 2, "yellow 1 and yellow 2 were blind-played");
    let bob = state.view_for(PlayerId::new(1)).expect("Bob's view");
    let deductions = LogicalDeductions::new(bob).expect("Bob's view is consistent");
    let decision = super::analyze_h_group_convention(&deductions, HGroupProfile::Max);
    let allowed = |action: Action| decision.actions.iter().any(|a| a.action == action);
    assert!(
        allowed(clue(2, Clue::Rank(Rank::Five))),
        "the 5 Save protects Cathy's yellow 5"
    );
    assert!(
        allowed(clue(2, Clue::Suit(Suit::Yellow))),
        "a yellow Play Clue on the same card protects it too"
    );
    assert!(
        !allowed(clue(3, Clue::Rank(Rank::Two))),
        "a Save for Donald does not protect Cathy's chop"
    );
    // The yellow clue also tells Cathy the card's color, so the policy that
    // forecasts Bob's move must not rank it below the 5 Save.
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(clue(2, Clue::Suit(Suit::Yellow)))
    );
}

/// p4v0s2 #2, the reviewed 3 Bluff: Bob clues 3 to Alice's purple 3 while
/// Cathy, next to act, has purple 1 on Finesse Position. Cathy cannot see the
/// purple 2 behind it, so she blind-plays at once, and a 1 never connects to
/// a number 3: nobody is promised purple 2. The giver read it as a Finesse on
/// Donald's purple 1 with a Layered Finesse on Cathy, which would play
/// purple 1 twice.
/// <https://hanabi.github.io/level-13/#example-5---number-3-with-suit-connect-valid>
#[test]
fn a_three_bluff_through_the_reactors_own_blind_cards_promises_nothing_more() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
    ))
    .expect("p4v0s2 fixture is valid");
    let mut state = replay.state_at_turn(1).expect("p4v0s2 #2 exists");
    let (alice, bob, cathy, donald) = (
        PlayerId::new(0),
        PlayerId::new(1),
        PlayerId::new(2),
        PlayerId::new(3),
    );
    let reading_for = |state: &hanabi_core::FullState, player| {
        replay_h_group(
            &LogicalDeductions::new(state.view_for(player).unwrap()).unwrap(),
            HGroupProfile::Max,
        )
    };
    let (alices_three, cathys_one) = (CardId::new(0), CardId::new(11));
    // Negative control: before the clue nobody reads a Bluff.
    assert!(
        !reading_for(&state, bob)
            .signals
            .iter()
            .any(|signal| signal.kind == HGroupMoveKind::ThreeBluff)
    );
    state
        .apply(Action::Clue {
            target: alice,
            clue: Clue::Rank(Rank::Three),
        })
        .expect("Bob's 3 to Alice is legal");
    for player in [bob, cathy, donald] {
        let reading = reading_for(&state, player);
        assert!(
            reading.signals.iter().any(|signal| signal.turn == 1
                && signal.kind == HGroupMoveKind::ThreeBluff
                && signal.cards == [cathys_one, alices_three]),
            "{player:?}: {:#?}",
            reading.signals
        );
        assert!(
            reading.cards.forced_playable.contains(&cathys_one),
            "{player:?}"
        );
        assert!(
            !reading
                .pending_connections
                .iter()
                .any(|connection| connection.focus == alices_three),
            "{player:?} still promises a card for the 3"
        );
    }
}

/// p4v0s1 #14, a branch: Bob clues yellow to Alice, touching her yellow 4 and
/// the yellow 1 on her chop. The chop is the focus, and it is trash, so the
/// clue is no Bluff on Cathy. The Bluff rule used to take the leftmost
/// touched card (the one-away yellow 4) as the focus.
/// <https://hanabi.github.io/beginner/chop-focus/>
#[test]
fn a_bluff_is_judged_on_the_chop_focus_not_the_leftmost_touched_card() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"
    ))
    .expect("p4v0s1 fixture is valid");
    let mut state = replay.state_at_turn(13).expect("p4v0s1 #14 exists");
    let (alice, bob, cathy) = (PlayerId::new(0), PlayerId::new(1), PlayerId::new(2));
    assert_eq!(state.current_player(), bob);
    state
        .apply(Action::Clue {
            target: alice,
            clue: Clue::Suit(Suit::Yellow),
        })
        .expect("Bob's yellow to Alice is legal");
    let reading = replay_h_group(
        &LogicalDeductions::new(state.view_for(bob).unwrap()).unwrap(),
        HGroupProfile::Max,
    );
    let clue = reading
        .clues
        .iter()
        .rev()
        .find(|clue| clue.turn == 13)
        .expect("the clue is read");
    assert_eq!(clue.focus, CardId::new(1), "the chop is the focus");
    assert!(
        !reading
            .signals
            .iter()
            .any(|signal| signal.turn == 13 && signal.kind == HGroupMoveKind::Bluff),
        "{:#?}",
        reading.signals
    );
    assert!(
        !reading
            .pending_connections
            .iter()
            .any(|connection| connection.actor == cathy),
        "Cathy is promised nothing"
    );
}

/// p4v0s1 (the line before the #11 revision), #35: Cathy clues green to Bob's
/// green 5 with green at 2. Her own 4 has only a rank clue, but Good Touch and
/// the 4s she can see leave it green 4, so the clue is a Bluff on Donald
/// through that already-clued card. Her own reading used to miss the card (a
/// view hides its reader's hand) and recorded a 5 Color Ejection instead.
/// <https://hanabi.github.io/level-11/#bluffs-through-already-clued-cards>
#[test]
fn the_giver_bluffs_through_a_clued_card_they_have_settled_for_themselves() {
    let mut state = historical_replay_p4v0s1_before_turn11()
        .state_at_turn(34)
        .expect("the old p4v0s1 line reaches #35");
    let (bob, cathy) = (PlayerId::new(1), PlayerId::new(2));
    assert_eq!(state.current_player(), cathy);
    let before = state.view_for(cathy).unwrap();
    let settled =
        |card: usize| super::identity::settled_own_identity_before(&before, CardId::new(card), 34);
    assert_eq!(settled(10), Some(Card::new(Suit::Green, Rank::Four)));
    // Negative controls: her other cards keep several candidates, and
    // nothing is assumed about another player's card.
    for card in [23, 32, 35, 19] {
        assert_eq!(settled(card), None, "card {card}");
    }
    state
        .apply(Action::Clue {
            target: bob,
            clue: Clue::Suit(Suit::Green),
        })
        .expect("Cathy's green to Bob is legal");
    let reading = replay_h_group(
        &LogicalDeductions::new(state.view_for(cathy).unwrap()).unwrap(),
        HGroupProfile::Max,
    );
    let kinds = reading
        .signals
        .iter()
        .filter(|signal| signal.turn == 34)
        .map(|signal| signal.kind)
        .collect::<Vec<_>>();
    assert!(kinds.contains(&HGroupMoveKind::Bluff), "{kinds:?}");
    assert!(
        !kinds.contains(&HGroupMoveKind::FiveColorEjection),
        "{kinds:?}"
    );
}

/// p4v0s2 #8: Alice's red to Cathy's red 4 put a Finesse for red 3 on
/// Donald, who sees no red 3 in any other hand and so reads it on himself.
/// His model of Bob hides Donald's hand, and Bob there took the same Finesse
/// on his own hand and misplayed his chop as red 3. Bob really sees Donald's
/// card, so in the model he sees the promised red 3 there.
#[test]
fn a_modelled_teammate_leaves_the_forecasters_own_finesse_on_the_forecaster() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
    ))
    .expect("p4v0s2 fixture is valid");
    let state = replay.state_at_turn(7).expect("p4v0s2 #8 exists");
    let (bob, donald) = (PlayerId::new(1), PlayerId::new(3));
    assert_eq!(state.current_player(), donald);
    let view = state.view_for(donald).unwrap();
    let (deductions, model) = PerspectiveProjector::new(&view, HGroupProfile::Max)
        .project(bob, super::PerspectiveDepth::NestedRecipients)
        .expect("Donald can model Bob");
    let red_three = Card::new(Suit::Red, Rank::Three);
    let finesse = model
        .pending_connections
        .iter()
        .filter(|connection| connection.expected == red_three)
        .collect::<Vec<_>>();
    assert!(!finesse.is_empty(), "the red 3 Finesse is still pending");
    assert!(
        finesse.iter().all(|connection| connection.actor == donald),
        "{finesse:#?}"
    );
    // Negative control: only the promised card is shown. Donald's other
    // unclued cards stay hidden in his model of Bob.
    let shown = |card: usize| {
        deductions.view().hands[donald.index()]
            .iter()
            .find(|held| held.id == CardId::new(card))
            .and_then(|held| held.identity)
    };
    assert_eq!(shown(17), Some(red_three));
    assert_eq!(shown(14), None);
    // Cathy holds the red 4 the clue touched. She really sees Donald's red
    // 3 too, so his model of her shows it; without it she would take her
    // own red card for the red 3 and misplay it once red 2 is played.
    let cathy = PlayerId::new(2);
    let (deductions, _) = PerspectiveProjector::new(&view, HGroupProfile::Max)
        .project(cathy, super::PerspectiveDepth::NestedRecipients)
        .expect("Donald can model Cathy");
    let shown = deductions.view().hands[donald.index()]
        .iter()
        .find(|held| held.id == CardId::new(17))
        .and_then(|held| held.identity);
    assert_eq!(shown, Some(red_three));
}

/// p4v0s1 #11: Bob has just played his Prompted blue 2. That play makes the
/// card's identity public, and the basic clue label read it back into Cathy's
/// earlier blue clue as a "Reverse Finesse" on that card. The Prompt that
/// Donald's 4 to Cathy put on it then vanished from the replayed history, blue
/// 2 was no longer claimed, and Bob read his blue 5 as blue 2. A later reveal
/// must not change what an earlier clue meant.
#[test]
fn a_later_play_does_not_relabel_the_clue_that_touched_the_played_card() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"
    ))
    .expect("p4v0s1 fixture is valid");
    let bob = PlayerId::new(1);
    let blue = |rank| Card::new(Suit::Blue, rank);
    for turn in [9, 10] {
        let state = replay.state_at_turn(turn).expect("p4v0s1 #11 exists");
        let reading = replay_h_group(
            &LogicalDeductions::new(state.view_for(bob).unwrap()).unwrap(),
            HGroupProfile::Max,
        );
        let clue = reading
            .clues
            .iter()
            .find(|clue| clue.focus == CardId::new(17))
            .expect("Donald's blue clue focuses Bob's new blue card");
        assert_eq!(
            clue.play_identities.iter().collect::<Vec<_>>(),
            vec![blue(Rank::Five)],
            "after {turn} actions"
        );
        // The Prompt on the blue 2 is read the same before and after it plays.
        assert!(
            reading.signals.iter().any(|signal| signal.turn == 3
                && signal.kind == HGroupMoveKind::Prompt
                && signal.cards == vec![CardId::new(6)]),
            "after {turn} actions"
        );
        assert!(
            !reading
                .signals
                .iter()
                .any(|signal| signal.turn == 2 && signal.kind == HGroupMoveKind::ReverseFinesse),
            "after {turn} actions"
        );
    }
}

/// p4v0s2 #12, two bugs in Donald's forecasts from the reviewed position.
///
/// A 2 Save on Cathy's chop was also read as a Bluff on Bob by the players
/// who see his purple 4; a Save Clue is never a Bluff.
///
/// After Alice's blue Bluff, Bob's blind purple 4 was taken to "demonstrate"
/// a layer of Alice's much older red clue, putting Cathy's red 3 Finesse on
/// her own hand although she sees Donald's red 3. A blind play straight
/// after a clue answers that clue.
#[test]
fn a_save_is_not_a_bluff_and_a_bluffed_play_demonstrates_no_older_layer() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
    ))
    .expect("p4v0s2 fixture is valid");
    let (alice, bob, cathy, donald) = (
        PlayerId::new(0),
        PlayerId::new(1),
        PlayerId::new(2),
        PlayerId::new(3),
    );
    let read = |state: &hanabi_core::FullState, reader| {
        replay_h_group(
            &LogicalDeductions::new(state.view_for(reader).unwrap()).unwrap(),
            HGroupProfile::Max,
        )
    };

    // The fixture's Donald plays red 2; then Alice saves blue 2 with a 2.
    let mut state = replay.state_at_turn(12).expect("p4v0s2 #13 exists");
    assert_eq!(state.current_player(), alice);
    state
        .apply(Action::Clue {
            target: cathy,
            clue: Clue::Rank(Rank::Two),
        })
        .expect("2 to Cathy is legal");
    for reader in [alice, bob, cathy, donald] {
        let reading = read(&state, reader);
        let kinds = reading
            .signals
            .iter()
            .filter(|signal| signal.turn == 12)
            .map(|signal| signal.kind)
            .collect::<Vec<_>>();
        assert!(
            kinds.contains(&HGroupMoveKind::SaveClue),
            "{reader:?} {kinds:?}"
        );
        assert!(
            !kinds.contains(&HGroupMoveKind::Bluff),
            "{reader:?} {kinds:?}"
        );
    }

    // Donald clues yellow to Bob, Alice Bluffs with blue to Cathy, and Bob
    // blind-plays purple 4.
    let mut state = replay.state_at_turn(11).expect("p4v0s2 #12 exists");
    assert_eq!(state.current_player(), donald);
    for action in [
        Action::Clue {
            target: bob,
            clue: Clue::Suit(Suit::Yellow),
        },
        Action::Clue {
            target: cathy,
            clue: Clue::Suit(Suit::Blue),
        },
        Action::Play(CardId::new(6)),
    ] {
        state.apply(action).expect("the branch is legal");
    }
    let reading = read(&state, cathy);
    let red_three = Card::new(Suit::Red, Rank::Three);
    let holders = reading
        .pending_connections
        .iter()
        .filter(|connection| connection.expected == red_three)
        .map(|connection| connection.actor)
        .collect::<Vec<_>>();
    assert_eq!(holders, vec![donald]);
    // The play is still read as the Bluff it answered.
    assert!(
        reading
            .signals
            .iter()
            .any(|signal| signal.turn == 13 && signal.kind == HGroupMoveKind::Bluff)
    );
}

/// p4v0s2 #35, the fixture's line in Cathy's forecast: Alice's blue to Donald
/// touches two globally known trash cards, a Trash Ejection on Bob, who
/// blind-plays yellow 4 from his Second Finesse Position. Donald read his
/// own Trash Chop Move plus that blind-play as a Chop Move Ignition and
/// misplayed his Chop Moved card. An Ignition is answered from Finesse
/// Position; an Ejection promises nothing about the Chop Moved card.
#[test]
fn an_ejection_is_not_read_as_a_chop_move_ignition() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
    ))
    .expect("p4v0s2 fixture is valid");
    let (bob, donald) = (PlayerId::new(1), PlayerId::new(3));
    let mut state = replay.state_at_turn(34).expect("p4v0s2 #35 exists");
    for action in [
        Action::Play(CardId::new(29)),
        Action::Clue {
            target: bob,
            clue: Clue::Suit(Suit::Red),
        },
        Action::Clue {
            target: donald,
            clue: Clue::Suit(Suit::Blue),
        },
        Action::Play(CardId::new(28)),
    ] {
        state.apply(action).expect("the branch is legal");
    }
    let reading = replay_h_group(
        &LogicalDeductions::new(state.view_for(donald).unwrap()).unwrap(),
        HGroupProfile::Max,
    );
    assert!(
        !reading
            .signals
            .iter()
            .any(|signal| signal.kind == HGroupMoveKind::ChopMoveIgnition),
        "{:?}",
        reading
            .signals
            .iter()
            .filter(|signal| signal.turn >= 36)
            .map(|signal| signal.kind)
            .collect::<Vec<_>>()
    );
    assert!(reading.cards.forced_playable.is_empty());
}

/// p4v0s2 #41: Cathy's 4 touched both of Alice's green 4s as a Finesse on
/// Bob's green 3. When Alice discards the focused copy, the other copy
/// inherits the focus and Bob still owes the blind-play; discarding the
/// focus used to cancel the Finesse, so Bob discarded his green 5 instead.
#[test]
fn a_discarded_duplicate_focus_keeps_the_finesse_it_promised() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
    ))
    .expect("p4v0s2 fixture is valid");
    let bob = PlayerId::new(1);
    for (discarded, kept) in [(39, 36), (36, 39)] {
        let mut state = replay.state_at_turn(40).expect("p4v0s2 #41 exists");
        state
            .apply(Action::Discard(CardId::new(discarded)))
            .expect("Alice may discard either green 4");
        let reading = replay_h_group(
            &LogicalDeductions::new(state.view_for(bob).unwrap()).unwrap(),
            HGroupProfile::Max,
        );
        let finesse = reading
            .pending_connections
            .active()
            .find(|connection| connection.actor == bob)
            .unwrap_or_else(|| panic!("Bob keeps the Finesse after {discarded} is discarded"));
        assert_eq!(finesse.expected, Card::new(Suit::Green, Rank::Three));
        assert_eq!(finesse.cards.first(), Some(&CardId::new(40)));
        assert_eq!(finesse.focus, CardId::new(kept));
    }
}

/// p4v0s2 #37: Alice has proven that her clued 4 is yellow 4. A forecast's
/// unknown draw must not make her forget it: forgetting let her model of
/// Cathy clue Bob's yellow 4, a duplicate of her own. Her other cards stay
/// unresolved.
#[test]
fn a_blank_forecast_draw_keeps_what_the_observer_already_proved() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
    ))
    .expect("p4v0s2 fixture is valid");
    let alice = PlayerId::new(0);
    let bob = PlayerId::new(1);
    let yellow_four = Card::new(Suit::Yellow, Rank::Four);
    let reading_of = |view: PlayerView| {
        let deductions = LogicalDeductions::new(view).unwrap();
        let reading = replay_h_group(&deductions, HGroupProfile::Max);
        convention_card_inferences(&deductions, &reading)
    };
    let mut state = replay.state_at_turn(36).expect("p4v0s2 #37 exists");
    let before = reading_of(state.view_for(alice).unwrap());
    let proven = |notes: &[HGroupCardInference], card: usize| {
        notes
            .iter()
            .find(|note| note.card == CardId::new(card))
            .map(|note| note.identities.iter().collect::<Vec<_>>())
    };
    assert_eq!(proven(&before, 2), Some(vec![yellow_four]));

    state
        .apply(Action::Clue {
            target: bob,
            clue: Clue::Rank(Rank::Five),
        })
        .expect("Alice may clue 5 to Bob");
    state
        .apply(Action::Play(CardId::new(34)))
        .expect("Bob may play red 5");
    let mut view = state.view_for(alice).unwrap();
    let drawn = view.hands[bob.index()]
        .iter()
        .map(|card| card.id)
        .max()
        .expect("Bob holds cards");
    for card in &mut view.hands[bob.index()] {
        if card.id == drawn {
            card.identity = None;
        }
    }
    for entry in &mut view.history {
        if let ObservedEvent::Drew { card, identity, .. } = &mut entry.event
            && *card == drawn
        {
            *identity = None;
        }
    }
    let after = reading_of(view);
    assert_eq!(proven(&after, 2), Some(vec![yellow_four]));
    assert!(proven(&after, 25).is_some_and(|identities| identities.len() > 1));
}

/// p4v0s2 #33: Alice's clued 4 is yellow 4 or green 4. Cathy sees which;
/// Alice does not. Alice's forecast therefore cannot credit Cathy with a
/// clue on Bob's yellow 4, which Cathy gives only if Alice's 4 is green. The
/// forecast keeps the moves before that clue and stops there.
#[test]
fn a_forecast_does_not_credit_a_clue_that_may_duplicate_the_forecasters_card() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
    ))
    .expect("p4v0s2 fixture is valid");
    let alice = PlayerId::new(0);
    let bob = PlayerId::new(1);
    let cathy = PlayerId::new(2);
    let view = replay
        .state_at_turn(32)
        .expect("p4v0s2 #33 exists")
        .view_for(alice)
        .unwrap();
    let deductions = LogicalDeductions::new(view.clone()).unwrap();
    let reading = replay_h_group(&deductions, HGroupProfile::Max);
    let own_four = convention_card_inferences(&deductions, &reading)
        .into_iter()
        .find(|note| note.card == CardId::new(2))
        .expect("Alice has a note on her clued 4");
    assert_eq!(
        own_four.identities.iter().collect::<Vec<_>>(),
        vec![
            Card::new(Suit::Yellow, Rank::Four),
            Card::new(Suit::Green, Rank::Four)
        ]
    );
    let (outcome, projection) = super::symbolic_line::project_leaf_projection(
        &view,
        HGroupProfile::Max,
        Action::Clue {
            target: bob,
            clue: Clue::Suit(Suit::Red),
        },
        &crate::AnalysisControl::default(),
    )
    .unwrap();
    assert!(
        projection
            .steps
            .iter()
            .any(|step| step.projected.actor == bob
                && step.projected.action == Action::Play(CardId::new(34))),
        "Bob still plays red 5"
    );
    assert!(
        !projection
            .steps
            .iter()
            .any(|step| step.projected.actor == cathy
                && matches!(step.projected.action, Action::Clue { target, .. } if target == bob)),
        "Cathy's clue on Bob's yellow 4 depends on Alice's hidden 4"
    );
    assert_eq!(
        outcome.stop_reason,
        crate::SymbolicStopReason::UnknownInterpretation
    );
}

/// p4v0s3 #20 (the user's line plays purple 3 at #22): Cathy clues 3 to
/// Alice while holding green 2 under a bare 2 clue, which to Cathy is red 2,
/// green 2 or blue 2. A giver cannot promise a delayed play through a card
/// they do not know they hold, so Alice's focus is purple 3 and not
/// "green 3 or purple 3". Her other 3 is not the focus and stays unresolved.
#[test]
fn a_giver_cannot_promise_a_delayed_play_through_their_own_unknown_card() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s3.json"
    ))
    .expect("p4v0s3 fixture is valid");
    let state = replay.state_at_turn(20).expect("p4v0s3 #21 exists");
    let deductions = LogicalDeductions::new(state.view_for(PlayerId::new(0)).unwrap()).unwrap();
    let reading = replay_h_group(&deductions, HGroupProfile::Max);
    let notes = convention_card_inferences(&deductions, &reading);
    let note = |card: usize| {
        notes
            .iter()
            .find(|note| note.card == CardId::new(card))
            .map(|note| note.identities.iter().collect::<Vec<_>>())
            .expect("Alice has a note on the card")
    };
    assert_eq!(note(0), vec![Card::new(Suit::Purple, Rank::Three)]);
    assert!(
        note(1).len() > 1,
        "Alice's other 3 is not settled: {:?}",
        note(1)
    );
}

/// p4v0s3 #18, Bob's forecast of playing purple 2. Before #26 Alice's top
/// candidate is yellow to Donald: a Trash Push on blue 3, which is two away
/// from playable, so Bob himself would have to Eject through his own unclued
/// cards. Bob cannot see them, so his forecast can neither play that clue out
/// nor rule it out. Reviewed 2026-12-15: with those cards unknown Alice's
/// move is her chop discard (red 4); the forecast must not stop on the clue.
#[test]
fn a_forecast_discards_instead_of_a_clue_through_the_forecasters_unseen_cards() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s3.json"
    ))
    .expect("p4v0s3 fixture is valid");
    let (alice, bob, donald) = (PlayerId::new(0), PlayerId::new(1), PlayerId::new(3));
    let view = replay
        .state_at_turn(17)
        .expect("p4v0s3 #18 exists")
        .view_for(bob)
        .unwrap();
    let (_, projection) = super::symbolic_line::project_h_group_projection(
        &view,
        HGroupProfile::Max,
        Action::Play(CardId::new(18)),
        32,
        &crate::AnalysisControl::default(),
    )
    .unwrap();
    assert!(
        !projection.steps.iter().any(|step| step.projected.actor == alice
            && matches!(step.projected.action, Action::Clue { target, .. } if target == donald)),
        "Alice's clue to Donald needs Bob's unseen cards"
    );
    let discard = projection
        .steps
        .get(7)
        .expect("the line continues past Alice's move");
    assert_eq!(
        (discard.projected.actor, discard.projected.action),
        (alice, Action::Discard(CardId::new(3)))
    );
    // Alice sees Bob's hand and may have that clue: the red 4 is a possible
    // loss, neither charged to the line nor proof that it avoids one.
    assert!(discard.consequences.assumed);
    assert_eq!(discard.consequences.bottom_deck_risk, None);
    assert_eq!(
        discard.consequences.possible_bottom_deck_risk,
        Some(Card::new(Suit::Red, Rank::Four))
    );
    assert_eq!(projection.forecast_discard_risk(), None);
    // The dropped clue leaves no conditional requirement on the line.
    assert!(!projection.dependencies.iter().any(|dependency| {
        dependency.requirement.actor == alice
            && matches!(
                dependency.status,
                crate::h_group::DependencyStatus::Conditional { .. }
            )
    }));
}

/// p4v0s415 rank-3 branch #35, Cathy's forecast of 4 to Alice instead (a
/// Finesse on Bob's purple 2 and purple 3). Cathy cannot see her own hand, so
/// her model of Bob cannot either, but she gave the clue: neither connector
/// can be hers. Bob therefore plays purple 2. The forecast used to treat his
/// Finesse as a guess, assume Alice would misread it, and have him discard.
#[test]
fn a_forecast_finesse_is_settled_when_only_the_givers_hand_is_hidden() {
    let mut state = reviewed_rank_three_branch_p4v0s415()
        .state_at_turn(34)
        .expect("p4v0s415 branch #35 exists");
    let (alice, bob, cathy) = (PlayerId::new(0), PlayerId::new(1), PlayerId::new(2));
    for action in [
        Action::Clue {
            target: alice,
            clue: Clue::Rank(Rank::Four),
        },
        Action::Discard(CardId::new(26)),
        Action::Play(CardId::new(3)),
    ] {
        state.apply(action).expect("legal projected move");
    }
    let view = state.view_for(cathy).unwrap();
    let projected = PerspectiveProjector::new(&view, HGroupProfile::Max)
        .project_with_evidence(bob, PerspectiveDepth::NestedRecipients)
        .unwrap();
    assert_eq!(
        select_h_group_action(&projected.deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(6)))
    );
}

/// p4v0s2 #2, the fixture's own 2 to Donald, followed as projected until Bob
/// has played green 2. Cathy's red 1 is due and Donald's red 2 waits for it.
/// Donald's blue 5 is on chop, but once Cathy plays he plays too and does not
/// discard, so the 5 Save must not replace her promised blind-play.
/// <https://hanabi.github.io/level-1/#save-principle>
#[test]
fn a_due_play_that_gives_the_next_player_a_play_is_not_displaced_by_a_save() {
    let mut state = expert_replay_p4v0s2().state_at_turn(1).unwrap();
    let (cathy, donald) = (PlayerId::new(2), PlayerId::new(3));
    for action in [
        Action::Clue {
            target: donald,
            clue: Clue::Rank(Rank::Two),
        },
        Action::Play(CardId::new(11)),
        Action::Play(CardId::new(15)),
        Action::Clue {
            target: cathy,
            clue: Clue::Suit(Suit::Purple),
        },
        Action::Play(CardId::new(7)),
    ] {
        state.apply(action).expect("legal projected move");
    }
    let view = state.view_for(cathy).unwrap();
    // Donald sees red 1 in Cathy's hand and waits for it.
    let (donald_deductions, donald_replay) = PerspectiveProjector::new(&view, HGroupProfile::Max)
        .project(donald, PerspectiveDepth::NestedRecipients)
        .unwrap();
    let donald_inferences =
        infer_h_group_from_replay(&donald_deductions, donald_replay, HGroupProfile::Max);
    assert_eq!(donald_inferences.playable_now, []);
    assert_eq!(
        select_h_group_action(&LogicalDeductions::new(view).unwrap(), HGroupProfile::Max),
        Some(Action::Play(CardId::new(10)))
    );
}
