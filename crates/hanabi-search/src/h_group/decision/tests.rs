//! Reviewed-position checks of the decision helpers.

use hanabi_core::{Action, CardId, Clue, PlayerId, Rank, Suit};

use super::{
    action_priority::early_game_clue_handoff_priority, constraints::clue_protects_chop, *,
};
use crate::{HGroupProfile, LogicalDeductions, h_group::replay_h_group};

#[test]
fn reviewed_safe_discard_handoff_requires_early_game_and_safe_trash() {
    // User-reviewed p4v0s3 turn 9: Alice can pass green to Bob without
    // ending Early Game; Bob's ordinary chop discard would end it.
    let fixture = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../tests/fixtures/game-p4v0s3-before-turn1-purple-revision.json"
    ))
    .expect("reviewed replay");
    let state = fixture.state_at_turn(8).expect("legal prefix");
    let deductions =
        LogicalDeductions::new(state.view_for(state.current_player()).expect("actor view"))
            .expect("valid deductions");
    let mut analysis = build_h_group_analysis(&deductions, HGroupProfile::Max);
    let priority = early_game_clue_handoff_priority(
        &deductions,
        HGroupProfile::Max,
        &analysis,
        CardId::new(2),
    )
    .expect("same clue remains available to Bob");
    let best = analysis_clue_candidates(&deductions, HGroupProfile::Max, &analysis)
        .iter()
        .map(|candidate| 100 + i32::from(candidate.score()))
        .max()
        .unwrap();
    assert_eq!(priority, best + 1);
    let chop = analysis.inferences.chops[0].expect("Alice has an ordinary chop");
    assert_eq!(
        early_game_clue_handoff_priority(&deductions, HGroupProfile::Max, &analysis, chop,),
        None,
        "unknown chop must not receive the safe-discard preference"
    );
    analysis.replay.early_game = false;
    assert_eq!(
        early_game_clue_handoff_priority(
            &deductions,
            HGroupProfile::Max,
            &analysis,
            CardId::new(2),
        ),
        None,
        "preserving an already-ended phase has no value"
    );
}

#[test]
fn reviewed_purple_play_clue_protects_the_endangered_five() {
    // Prior reviewed p4v0s1 turn 30: purple to Cathy protects p5 while
    // Donald holds its clued p3/p4 connectors. Test admission, not optimality.
    let fixture = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../tests/fixtures/game-p4v0s1-before-turn27-revision.json"
    ))
    .unwrap();
    let state = fixture.state_at_turn(29).unwrap();
    let deductions = LogicalDeductions::new(state.view_for(PlayerId::new(1)).unwrap()).unwrap();
    let analysis = build_h_group_analysis(&deductions, HGroupProfile::Max);
    let decisions =
        analyze_h_group_actions_from_analysis(&deductions, HGroupProfile::Max, &analysis);
    let purple = Action::Clue {
        target: PlayerId::new(2),
        clue: Clue::Suit(Suit::Purple),
    };
    assert!(
        decisions
            .actions
            .iter()
            .any(|candidate| candidate.action == purple),
        "a delayed Play Clue protects the same critical chop as the 5 Save"
    );
    assert!(
        !decisions
            .actions
            .iter()
            .any(|candidate| candidate.action == Action::Discard(CardId::new(16))),
        "discarding still leaves p5 exposed"
    );
    let mut candidate = **analysis_clue_candidates(&deductions, HGroupProfile::Max, &analysis)
        .iter()
        .find(|candidate| candidate.action == purple)
        .unwrap();
    assert!(clue_protects_chop(
        deductions.view(),
        HGroupProfile::Max,
        &analysis.inferences,
        &candidate
    ));
    // Same target and delayed Play purpose alone are insufficient: a 4
    // clue does not touch the endangered p5.
    candidate.action = Action::Clue {
        target: PlayerId::new(2),
        clue: Clue::Rank(Rank::Four),
    };
    assert!(!clue_protects_chop(
        deductions.view(),
        HGroupProfile::Max,
        &analysis.inferences,
        &candidate
    ));
    let compiled = super::super::prospective::compiled_prospective_clue(
        deductions.view(),
        HGroupProfile::Max,
        PlayerId::new(2),
        Clue::Suit(Suit::Purple),
        &[CardId::new(22)],
    )
    .unwrap();
    let recipient = compiled.projection(PlayerId::new(2)).unwrap();
    assert!(recipient.inferred.gotten().contains(&CardId::new(22)));
    assert!(!recipient.inferred.playable_now.contains(&CardId::new(22)));
}

#[test]
fn reviewed_burn_certificate_requires_public_cards_funding_and_time() {
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(43).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let deductions = LogicalDeductions::new(view.clone()).unwrap();
    let notes = replay_h_group(&deductions, HGroupProfile::Max);
    assert!(secured_finish_without_discard(&view, &notes));
    // Removing visible faces leaves the same public proof.
    let mut hidden = view.clone();
    for card in hidden.hands.iter_mut().flatten() {
        card.identity = None;
    }
    assert!(secured_finish_without_discard(&hidden, &notes));
    for id in [24, 44] {
        let mut missing = view.clone();
        missing
            .hands
            .iter_mut()
            .flatten()
            .find(|card| card.id == CardId::new(id))
            .unwrap()
            .clues = hanabi_core::ClueFacts::default();
        let mut missing_notes = notes.clone();
        missing_notes
            .clues
            .retain(|clue| clue.focus != CardId::new(id));
        assert!(!secured_finish_without_discard(&missing, &missing_notes));
    }
    let mut unfunded = view.clone();
    unfunded.clue_tokens = 0;
    assert!(!secured_finish_without_discard(&unfunded, &notes));
    let mut late = view;
    late.deck_size = 0;
    late.final_turns_remaining = Some(2);
    assert!(!secured_finish_without_discard(&late, &notes));
}
