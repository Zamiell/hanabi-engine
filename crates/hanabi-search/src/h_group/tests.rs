use std::collections::HashMap;

use hanabi_core::{
    Action, CardId, Clue, FullState, GameEvent, PlayerView, Rank, Suit, standard_deck,
};
use hanabi_protocol::HanabiLiveReplay;

use super::{model::FixObligation, *};
use crate::{
    HGroupProfile,
    h_group::{decision::analyze_h_group_convention, interpretation::h_group_clue_candidates},
};

const MAX_TEST_CONTINUATION_TURNS: usize = 512;

mod architecture;
mod learning_rules;
mod regressions;
mod replay;
mod replay_memo;
mod snapshots;
mod strategy;

// Convention expectations come from reviewed replay positions. The support
// module provides only algorithmic self-play completion checks, not invented
// convention scenarios. See docs/testing.md for the provenance policy.
mod support;

use crate::test_fixtures::*;

fn replay_action_at_turn(replay: &HanabiLiveReplay, turn: u32) -> Action {
    replay
        .state_at_turn(turn + 1)
        .expect("fixture action is legal")
        .history()
        .iter()
        .find_map(|entry| {
            (entry.turn == turn).then_some(match entry.event {
                GameEvent::Clued { target, clue, .. } => Some(Action::Clue { target, clue }),
                GameEvent::Played { card, .. } => Some(Action::Play(card)),
                GameEvent::Discarded { card, .. } => Some(Action::Discard(card)),
                GameEvent::Drew { .. } => None,
            })?
        })
        .expect("turn contains one player action")
}

/// The pre-revision line's original continuation from #40 (Donald clues
/// green to Bob, then the green cleanup), after `actions` of its moves. The
/// user later replaced it with a discard first (2026-12-10); these positions
/// remain hypothetical branches for the inference tests written on them.
fn p4v0s2_green_line_branch(actions: usize) -> FullState {
    let mut state = position(p4v0s2_before_turn39(), 40);
    let line = [
        Action::Clue {
            target: BOB,
            clue: Clue::Suit(Suit::Green),
        },
        Action::Discard(CardId::new(3)),
        Action::Play(CardId::new(40)),
        Action::Discard(CardId::new(20)),
        Action::Clue {
            target: CATHY,
            clue: Clue::Suit(Suit::Yellow),
        },
        Action::Play(CardId::new(39)),
        Action::Play(CardId::new(23)),
        Action::Play(CardId::new(38)),
    ];
    for action in &line[..actions] {
        state.apply(*action).expect("legal branch action");
    }
    state
}

#[test]
fn final_play_clues_advance_the_plan_before_surplus_known_trash_discards() {
    let cases = [
        (
            p4v0s415_reviewed_branch(),
            42,
            Action::Clue {
                target: BOB,
                clue: Clue::Suit(Suit::Green),
            },
        ),
        (
            p4v0s9(),
            45,
            Action::Clue {
                target: ALICE,
                clue: Clue::Rank(Rank::Five),
            },
        ),
    ];

    for (replay, turn, expected) in cases {
        let state = replay.state_at_turn(turn).expect("fixture prefix is legal");
        let actor = state.current_player();
        let deductions = deductions_for(&state, actor);
        let decision = analyze_h_group_convention(&deductions, HGroupProfile::Max);
        let expected_priority = decision
            .actions
            .iter()
            .find_map(|candidate| (candidate.action == expected).then_some(candidate.preference))
            .expect("the final Play Clue is admitted");
        let trash_priority = decision
            .actions
            .iter()
            .filter_map(|candidate| {
                matches!(candidate.action, Action::Discard(_)).then_some(candidate.preference)
            })
            .max()
            .expect("the actor has a known-trash discard");

        assert!(
            expected_priority > trash_priority,
            "move {} should advance an outstanding final play ({expected_priority:?}) instead of creating a surplus clue token ({trash_priority:?})",
            turn + 1,
        );
        assert_eq!(decision.preferred_action, Some(expected));
    }
}

#[test]
fn third_replay_final_play_clues_advance_before_surplus_known_trash() {
    let state = p4v0s2_green_line_branch(4);
    let actor = state.current_player();
    let deductions = deductions_for(&state, actor);
    let decision = analyze_h_group_convention(&deductions, HGroupProfile::Max);
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let trash_priority = decision
        .actions
        .iter()
        .filter_map(|candidate| {
            matches!(candidate.action, Action::Discard(_)).then_some(candidate.preference)
        })
        .max()
        .expect("Donald has known trash");

    let actions = [
        Action::Clue {
            target: CATHY,
            clue: Clue::Suit(Suit::Yellow),
        },
        Action::Clue {
            target: CATHY,
            clue: Clue::Rank(Rank::Five),
        },
    ];
    let mut clue_priorities = Vec::new();
    for action in actions {
        let clue_priority = decision
            .actions
            .iter()
            .find_map(|candidate| (candidate.action == action).then_some(candidate.preference))
            .expect("both direct yellow-5 clues are admitted");
        assert!(
            clue_priority > trash_priority,
            "the final play clue must advance the committed cleanup line"
        );
        clue_priorities.push(clue_priority);
    }
    assert!(
        clue_priorities[0] > clue_priorities[1],
        "the suit clue's known-trash collateral remains useful after both clues clear the discard threshold"
    );
    let candidate = |action| {
        candidates
            .iter()
            .find(|candidate| candidate.action == action)
            .expect("both direct yellow-5 clues are candidates")
    };
    assert_eq!(
        candidate(actions[0]).purpose(),
        candidate(actions[1]).purpose()
    );
    assert_eq!(
        candidate(actions[0]).action_coverage(),
        candidate(actions[1]).action_coverage()
    );
    assert!(
        candidate(actions[0]).score() > candidate(actions[1]).score(),
        "the suit clue also creates a known-trash discard, so it must remain strictly preferable to the rank clue"
    );
}
