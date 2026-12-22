use hanabi_core::{Card, CardId, Clue, PlayerId, Rank, Suit};

use super::*;
use crate::{
    HGroupProfile, LogicalDeductions,
    h_group::{
        decision::infer_h_group,
        hand::{chop, focus},
        interpretation::h_group_clue_candidates,
        levels::H_GROUP_LEVELS,
        model::CardSet,
        move_kind::HGroupMoveKind,
    },
};

#[test]
fn learning_path_metadata_covers_every_cumulative_level() {
    assert_eq!(H_GROUP_LEVELS.len(), 26);
    for (index, descriptor) in H_GROUP_LEVELS.iter().enumerate() {
        assert_eq!(usize::from(descriptor.profile.effective_level()), index + 1);
        assert_ne!(descriptor.title, "");
        assert_ne!(descriptor.effects, []);
    }
    assert!(H_GROUP_LEVELS[5].effects.contains(&HGroupMoveKind::Clarity));
    assert_eq!(HGroupProfile::Max.effective_level(), 26);
}

#[test]
fn focus_rules_cover_retouched_single_and_leftmost_new_cards() {
    let hand = (0..5).map(CardId::new).collect::<Vec<_>>();
    let gotten = [CardId::new(0), CardId::new(1)]
        .into_iter()
        .collect::<CardSet>();
    let current_chop = chop(&hand, &gotten);
    assert_eq!(current_chop, Some(CardId::new(2)));
    assert_eq!(
        focus(
            &hand,
            &[CardId::new(0), CardId::new(1)],
            current_chop,
            &gotten,
        ),
        Some(CardId::new(1))
    );
    assert_eq!(
        focus(
            &hand,
            &[CardId::new(0), CardId::new(3)],
            current_chop,
            &gotten,
        ),
        Some(CardId::new(3))
    );
    assert_eq!(
        focus(
            &hand,
            &[CardId::new(3), CardId::new(4)],
            current_chop,
            &gotten,
        ),
        Some(CardId::new(4))
    );
    assert_eq!(
        focus(
            &hand,
            &[CardId::new(2), CardId::new(3)],
            current_chop,
            &gotten,
        ),
        Some(CardId::new(2))
    );
}

#[test]
fn turn_forty_six_play_clue_does_not_duplicate_a_clued_card() {
    // p4v0s1 #46 (Bob): 3 to Donald and green to Donald both get his green 3,
    // and both lines finish at 25 on the same turn. Green also touches his
    // green 4, a duplicate of Cathy's clued green 4, which Good Touch forbids.
    // The clean clue must rank above it. Candidate scores only.
    // https://hanabi.github.io/level-1/#good-touch-principle
    let replay = p4v0s1();
    let state = position(replay, 46);
    let deductions = actor_deductions(&state);
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let score = |clue| {
        candidates
            .iter()
            .find(|candidate| {
                candidate.action
                    == Action::Clue {
                        target: DONALD,
                        clue,
                    }
            })
            .map(|candidate| candidate.score())
            .unwrap()
    };
    assert!(score(Clue::Rank(Rank::Three)) > score(Clue::Suit(Suit::Green)));
}

#[test]
fn turn_fifty_burn_re_clues_a_known_playable_card() {
    // p4v0s1 #50 (Bob): every remaining card is clued, so each clue is a
    // Burn and every line is the same. "The best way to give a useless clue
    // is to re-clue cards which are already known to be playable": yellow to
    // Donald fills in his clued, playable yellow 5. Green to Donald newly
    // touches his green 4, a duplicate of Cathy's clued green 4.
    // https://hanabi.github.io/level-8/#burning-end-game-stalling
    let replay = p4v0s1();
    let state = position(replay, 50);
    let deductions = actor_deductions(&state);
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    assert!(
        candidates
            .iter()
            .all(|candidate| candidate.move_kind() == Some(HGroupMoveKind::Burn))
    );
    let best = candidates
        .iter()
        .max_by_key(|candidate| candidate.score())
        .unwrap();
    let to_donald = |clue| Action::Clue {
        target: DONALD,
        clue,
    };
    assert_eq!(best.action, to_donald(Clue::Suit(Suit::Yellow)));
    let green = candidates
        .iter()
        .find(|candidate| candidate.action == to_donald(Clue::Suit(Suit::Green)))
        .unwrap();
    assert!(green.score() < best.score());
}

#[test]
fn locked_hand_fill_in_is_a_stall_not_a_finesse() {
    // p4v0s3 #11 of the line before the #10 play revision (Cathy): every
    // card in her hand is clued, so she is Locked
    // (Severity 3). Nobody shows a playable card, a chop needing a Save or an
    // unclued 5, so her green to Bob, which only touches his Chop Moved
    // green 4, is a Fill-In Clue. "Players in stalling situations are not
    // able to give tricky-looking Finesses, because everyone else will think
    // that they are just giving a stall clue."
    // - https://hanabi.github.io/level-9/#stalling-situations
    // - https://hanabi.github.io/level-9/#the-fill-in-clue
    let replay = p4v0s3_before_turn10_play();
    let after_clue = position(replay, 12);
    for player in 0..4 {
        let view = after_clue.view_for(PlayerId::new(player)).unwrap();
        let deductions = LogicalDeductions::new(view).unwrap();
        let reading = crate::h_group::replay_h_group(&deductions, HGroupProfile::Max);
        let kinds = reading
            .signals
            .iter()
            .filter(|signal| signal.turn == 10)
            .map(|signal| signal.kind)
            .collect::<Vec<_>>();
        assert!(
            kinds.contains(&HGroupMoveKind::FillInClue),
            "{player}: {kinds:?}"
        );
        assert!(
            !kinds.iter().any(|kind| matches!(
                kind,
                HGroupMoveKind::PlayClue
                    | HGroupMoveKind::Finesse
                    | HGroupMoveKind::LayeredFinesse
                    | HGroupMoveKind::Bluff
            )),
            "{player}: {kinds:?}"
        );
        assert!(
            reading.pending_connections.iter().next().is_none(),
            "{player}"
        );
    }
    // Cathy herself proposes the Fill-In rather than a Hard Burn, which has
    // lower precedence in the stall table.
    let before_clue = position(replay, 11);
    let deductions = actor_deductions(&before_clue);
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let best = candidates
        .iter()
        .max_by_key(|candidate| candidate.score())
        .unwrap();
    assert_eq!(
        best.action,
        Action::Clue {
            target: BOB,
            clue: Clue::Suit(Suit::Green),
        }
    );
    assert_eq!(best.move_kind(), Some(HGroupMoveKind::FillInClue));
}

#[test]
fn double_discard_fill_in_is_a_stall_to_the_player_who_sees_no_better_clue() {
    // p4v0s3 #13 of the line before the #10 play revision (Alice): Donald
    // just discarded a purple 3 and Alice's chop
    // could be the other one, so she is in a Double Discard situation. The
    // user asked whether her green to Cathy, which only touches Cathy's clued
    // green 2, would be a stall (2026-12-13). This branches from the fixture
    // with that clue. Donald sees no better clue for Alice, so he reads a
    // Fill-In and does not blind-play. Bob and Cathy see Donald's playable
    // green 1, a Play Clue Alice could have given, so they read a Finesse.
    // <https://hanabi.github.io/level-9/#double-discard-avoidance-dda>
    let replay = p4v0s3_before_turn10_play();
    let mut state = position(replay, 13);
    assert_eq!(state.current_player(), ALICE);
    state
        .apply(Action::Clue {
            target: CATHY,
            clue: Clue::Suit(Suit::Green),
        })
        .unwrap();
    let kinds = |player| {
        let deductions = deductions_for(&state, PlayerId::new(player));
        crate::h_group::replay_h_group(&deductions, HGroupProfile::Max)
            .signals
            .iter()
            .filter(|signal| signal.turn == 12)
            .map(|signal| signal.kind)
            .collect::<Vec<_>>()
    };
    let donald = kinds(3);
    assert!(donald.contains(&HGroupMoveKind::FillInClue), "{donald:?}");
    assert!(
        !donald.iter().any(|kind| matches!(
            kind,
            HGroupMoveKind::PlayClue | HGroupMoveKind::Finesse | HGroupMoveKind::ReverseFinesse
        )),
        "{donald:?}"
    );
    // Negative control: a visible better clue means it is not a stall.
    for player in [1, 2] {
        let seen = kinds(player);
        assert!(
            seen.contains(&HGroupMoveKind::Finesse),
            "{player}: {seen:?}"
        );
    }
}

#[test]
fn discard_ending_the_early_game_shows_a_two_needs_no_save() {
    // p4v0s3, branching from the fixture after Donald's yellow to Alice (#9):
    // Alice discards her chop instead of cluing, ending the Early Game with
    // Donald's purple 2 unsaved on his chop. User ruling (2026-12-13): Alice
    // is not obliged to save the player directly before her, and normally
    // that takes precedence. But Bob has a known playable yellow 3, and
    // making him stop to save would lose too much tempo, so her discard
    // shows the Visible Rule applies: she sees the other purple 2.
    let replay = p4v0s3();
    let purple_two = Card::new(Suit::Purple, Rank::Two);
    let unneeded = |state: &hanabi_core::FullState, player| {
        let deductions = deductions_for(state, PlayerId::new(player));
        infer_h_group(&deductions, HGroupProfile::Max).unneeded_two_saves
    };
    let mut state = position(replay, 9);
    assert_eq!(state.current_player(), ALICE);
    let chop = state.hands()[0][0];
    state.apply(Action::Discard(chop)).unwrap();
    for player in 0..3 {
        assert_eq!(unneeded(&state, player), vec![purple_two], "{player}");
    }
    // Donald cannot see his own chop and learns nothing.
    assert_eq!(unneeded(&state, 3), Vec::new());
    // Bob therefore has no 2 Save to give Donald.
    let deductions = deductions_for(&state, BOB);
    let two_to_donald = Action::Clue {
        target: DONALD,
        clue: Clue::Rank(Rank::Two),
    };
    assert!(
        !h_group_clue_candidates(&deductions, HGroupProfile::Max)
            .iter()
            .any(|candidate| candidate.action == two_to_donald
                && candidate.move_kind() == Some(HGroupMoveKind::SaveClue))
    );

    // Negative control: the same discard when Bob has no known playable
    // card. Cathy and Donald clue 4s instead (#8, #9), so Alice may simply be
    // leaving the 2 Save to the others and nobody may assume anything.
    let mut state = position(replay, 7);
    for target in [1, 2] {
        state
            .apply(Action::Clue {
                target: PlayerId::new(target),
                clue: Clue::Rank(Rank::Four),
            })
            .unwrap();
    }
    let chop = state.hands()[0][0];
    state.apply(Action::Discard(chop)).unwrap();
    for player in 0..4 {
        assert_eq!(unneeded(&state, player), Vec::new(), "{player}");
    }
    // Negative control: the fixture itself, where Alice clues at #10 and no
    // discard ends the Early Game next to an unsaved 2.
    let state = position(replay, 21);
    for player in 0..4 {
        assert_eq!(unneeded(&state, player), Vec::new(), "{player}");
    }
}

#[test]
fn an_eight_clue_save_is_admitted_under_its_own_kind() {
    // A branch from p4v0s3 #7 (Cathy), following the engine's forecast of
    // yellow to Alice until the team is back at 8 clue tokens. Cathy's 2 to
    // Bob then touches his purple 2, which is not on chop: an 8 Clue Save.
    // Generation proposed it as a generic Save Clue and it was admitted and
    // explained as one (the user asked why, 2026-12-13). Only the naming is
    // asserted; the branch is not a reviewed line.
    // <https://hanabi.github.io/level-9/#the-8-clue-save-8cs>
    let replay = p4v0s3();
    let mut state = position(replay, 7);
    for action in [
        Action::Clue {
            target: ALICE,
            clue: Clue::Suit(Suit::Yellow),
        },
        Action::Discard(CardId::new(12)),
        Action::Discard(CardId::new(0)),
        Action::Play(CardId::new(6)),
        Action::Clue {
            target: DONALD,
            clue: Clue::Rank(Rank::Three),
        },
        Action::Discard(CardId::new(15)),
        Action::Play(CardId::new(2)),
        Action::Discard(CardId::new(7)),
    ] {
        state.apply(action).unwrap();
    }
    assert_eq!(state.current_player(), CATHY);
    assert_eq!(state.clue_tokens(), 8);
    let deductions = deductions_for(&state, CATHY);
    let two_to_bob = h_group_clue_candidates(&deductions, HGroupProfile::Max)
        .into_iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: BOB,
                    clue: Clue::Rank(Rank::Two),
                }
        })
        .expect("2 to Bob is a candidate");
    assert_eq!(two_to_bob.move_kind(), Some(HGroupMoveKind::EightClueSave));
}
