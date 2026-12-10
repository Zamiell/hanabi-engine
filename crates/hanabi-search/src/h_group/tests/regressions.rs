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
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"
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
        after_clue.cards.facts.identity_claims().iter().any(|claim| {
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
