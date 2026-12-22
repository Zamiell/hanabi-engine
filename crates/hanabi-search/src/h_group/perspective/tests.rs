use hanabi_core::{Action, EndReason, FullState, MAX_CLUE_TOKENS, PlayerId, Rank, standard_deck};

use super::*;
use crate::{HGroupLevel, HGroupProfile};

#[test]
fn reviewed_bluff_does_not_export_its_alternative_finesse_as_a_visible_card() {
    let fixture = crate::test_fixtures::p4v0s1_before_turn8();
    let state = fixture.state_at_turn(18).unwrap();
    let source = state.view_for(PlayerId::new(2)).unwrap();
    let source = ProspectiveTransition::clue_by(
        &source,
        PlayerId::new(2),
        PlayerId::new(0),
        Clue::Rank(Rank::Four),
        &[CardId::new(2)],
    );
    let source = ProspectiveTransition::successful_play(
        &source,
        PlayerId::new(3),
        CardId::new(23),
        Card::new(hanabi_core::Suit::Red, Rank::One),
    );
    let source = ProspectiveTransition::clue_by(
        &source,
        PlayerId::new(0),
        PlayerId::new(3),
        Clue::Suit(hanabi_core::Suit::Purple),
        &[CardId::new(12), CardId::new(14)],
    );
    // Prime the other-observer cache first; it must not contaminate Bob.
    let projector = PerspectiveProjector::new(&source, HGroupProfile::Max);
    projector
        .project_with_evidence(PlayerId::new(3), PerspectiveDepth::NestedRecipients)
        .unwrap();
    let projected = projector
        .project_with_evidence(PlayerId::new(1), PerspectiveDepth::NestedRecipients)
        .unwrap();
    assert_eq!(projected.deductions.view().identity(CardId::new(22)), None);
    assert!(
        !projected
            .assumptions
            .iter()
            .any(|a| a.card == CardId::new(22)),
        "{:?}",
        projected.assumptions
    );
    let inferred = super::super::decision::infer_h_group_from_replay(
        &projected.deductions,
        projected.replay,
        HGroupProfile::Max,
    );
    assert!(inferred.playable_now.contains(&CardId::new(25)));
    assert_eq!(
        super::super::decision::select_h_group_action(&projected.deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(25)))
    );
    // A genuinely visible p2 still supplies a truthful connection.
    let mut visible = source.clone();
    visible.hands[2]
        .iter_mut()
        .find(|c| c.id == CardId::new(22))
        .unwrap()
        .identity = Some(Card::new(hanabi_core::Suit::Purple, Rank::Two));
    let projected = PerspectiveProjector::new(&visible, HGroupProfile::Max)
        .project_with_evidence(PlayerId::new(1), PerspectiveDepth::NestedRecipients)
        .unwrap();
    assert_eq!(
        projected.deductions.view().identity(CardId::new(22)),
        Some(Card::new(hanabi_core::Suit::Purple, Rank::Two))
    );
    assert_ne!(
        super::super::decision::select_h_group_action(&projected.deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(25)))
    );
}

#[test]
fn reviewed_false_promise_is_labeled_as_a_projection_assumption() {
    // p4v0s415, after move 6: Alice's g4 is promised as r1 until fixed.
    // Bob may model that promise, but Alice has never observed its face.
    let fixture = crate::test_fixtures::p4v0s415();
    let state = fixture.state_at_turn(6).unwrap();
    let source = state.view_for(PlayerId::new(0)).unwrap();
    let snapshot = source.clone();
    let projected = PerspectiveProjector::new(&source, HGroupProfile::Max)
        .project_with_evidence(PlayerId::new(1), PerspectiveDepth::NestedRecipients)
        .unwrap();
    let assumed = projected
        .assumptions
        .iter()
        .find(|assumption| assumption.card == CardId::new(3))
        .expect("the promised red 1 is a conditional identity");
    assert_eq!(
        assumed.identity,
        Card::new(hanabi_core::Suit::Red, Rank::One)
    );
    assert_eq!(source.identity(assumed.card), None);
    assert_eq!(
        projected.deductions.view().identity(assumed.card),
        Some(assumed.identity)
    );
    assert_eq!(
        source, snapshot,
        "projection cannot modify the legal source observation"
    );
}

#[test]
fn prospective_transitions_match_the_simulator_through_the_final_round() {
    let mut state = FullState::new_standard(4, standard_deck()).unwrap();
    while !state.is_terminal() {
        let actor = state.current_player();
        let source = state.view_for(actor).unwrap();
        let legal = state.legal_actions();
        let action = legal
            .iter()
            .find(|action| matches!(action, Action::Discard(_)))
            .or_else(|| {
                legal
                    .iter()
                    .find(|action| matches!(action, Action::Clue { .. }))
            })
            .copied()
            .unwrap();
        let projected = match action {
            Action::Discard(card) => {
                ProspectiveTransition::discard(&source, actor, card, state.card(card).unwrap())
            }
            Action::Clue { target, clue } => {
                let touched = source.hands[target.index()]
                    .iter()
                    .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
                    .map(|card| card.id)
                    .collect::<Vec<_>>();
                ProspectiveTransition::clue_by(&source, actor, target, clue, &touched)
            }
            Action::Play(_) => unreachable!(),
        };
        state.apply(action).unwrap();
        assert_eq!(projected, state.view_for(actor).unwrap());
    }
    assert_eq!(state.final_turns_remaining(), Some(0));
    assert_eq!(
        state.status(),
        GameStatus::Finished(EndReason::FinalRoundComplete)
    );
}

#[test]
fn successful_play_projects_the_public_draw_shape() {
    let state = FullState::new_standard(3, standard_deck()).unwrap();
    let source = state.view_for(PlayerId::new(0)).unwrap();
    let played = source.hands[0][0].id;
    let identity = state.card(played).unwrap();

    let after = ProspectiveTransition::successful_play(&source, PlayerId::new(0), played, identity);

    assert_eq!(after.deck_size, source.deck_size - 1);
    assert_eq!(after.hands[0].len(), source.hands[0].len());
    assert_eq!(after.hands[0].last().unwrap().id, CardId::new(15));
    assert_eq!(after.hands[0].last().unwrap().identity, None);
    assert!(matches!(
        after.history.last().map(|entry| &entry.event),
        Some(ObservedEvent::Drew {
            player,
            card,
            identity: None,
        }) if *player == PlayerId::new(0) && *card == CardId::new(15)
    ));
}

#[test]
fn discard_projects_the_public_pile_token_and_blank_draw() {
    let state = FullState::new_standard(3, standard_deck()).unwrap();
    let source = state.view_for(PlayerId::new(0)).unwrap();
    let discarded = source.hands[0][0].id;
    let identity = state.card(discarded).unwrap();

    let after = ProspectiveTransition::discard(&source, PlayerId::new(0), discarded, identity);

    assert!(after.discard_pile.contains(&(discarded, identity)));
    assert_eq!(after.clue_tokens, MAX_CLUE_TOKENS);
    assert_eq!(after.deck_size, source.deck_size - 1);
    assert_eq!(after.hands[0].last().unwrap().identity, None);
}

#[test]
fn resolved_projection_rejects_a_symbolic_blank_draw() {
    let state = FullState::new_standard(3, standard_deck()).unwrap();
    let mut source = state.view_for(PlayerId::new(0)).unwrap();
    for card in source.hands.iter_mut().flatten() {
        card.identity = state.card(card.id);
    }
    let played = source.hands[0][0].id;
    let identity = state.card(played).unwrap();
    let after = ProspectiveTransition::successful_play(&source, PlayerId::new(0), played, identity);

    assert!(
        PerspectiveProjector::project_resolved_owned(after, HGroupProfile::Max, PlayerId::new(1),)
            .is_none()
    );
}

#[test]
fn hypothetical_clue_matches_the_recipients_actual_projection() {
    let mut state = FullState::new_standard(3, standard_deck()).unwrap();
    let giver = PlayerId::new(0);
    let target = PlayerId::new(1);
    let source = state.view_for(giver).unwrap();
    let rank = source.hands[target.index()]
        .iter()
        .filter_map(|card| card.identity)
        .map(|card| card.rank)
        .find(|rank| *rank == Rank::One)
        .unwrap_or_else(|| source.hands[target.index()][0].identity.unwrap().rank);
    let clue = Clue::Rank(rank);
    let touched = source.hands[target.index()]
        .iter()
        .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
        .map(|card| card.id)
        .collect::<Vec<_>>();
    let profile = HGroupProfile::Level(HGroupLevel::Level1);

    let hypothetical = ProspectiveTransition::clue(&source, target, clue, &touched);
    let (hypothetical_deductions, hypothetical_replay) =
        PerspectiveProjector::new(&hypothetical, profile)
            .project(target, PerspectiveDepth::NestedRecipients)
            .expect("hypothetical recipient projection succeeds");
    let hypothetical_inferences = super::super::decision::infer_h_group_from_replay(
        &hypothetical_deductions,
        hypothetical_replay,
        profile,
    );

    state.apply(Action::Clue { target, clue }).unwrap();
    let actual_deductions = LogicalDeductions::new(state.view_for(target).unwrap()).unwrap();
    let actual_replay = replay_h_group_inner(
        &actual_deductions,
        profile,
        PerspectiveDepth::ObserverOnly,
        false,
    );
    let actual_inferences = super::super::decision::infer_h_group_from_replay(
        &actual_deductions,
        actual_replay,
        profile,
    );

    assert_eq!(hypothetical_inferences.clues, actual_inferences.clues);
    assert_eq!(
        hypothetical_inferences.playable_now,
        actual_inferences.playable_now
    );
    assert_eq!(
        hypothetical_inferences.saved_cards().collect::<Vec<_>>(),
        actual_inferences.saved_cards().collect::<Vec<_>>()
    );
    assert_eq!(
        hypothetical_inferences.connection,
        actual_inferences.connection
    );
}
