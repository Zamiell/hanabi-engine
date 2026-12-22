use hanabi_core::{Card, CardId, Clue, ObservedEvent, PlayerId, Rank, Suit};

use super::*;
use crate::{
    HGroupLevel, HGroupProfile, IdentitySet, LogicalDeductions,
    h_group::{
        candidate::CluePurpose,
        decision::{
            analyze_h_group_convention, infer_h_group, infer_h_group_from_replay,
            ordered_h_group_actions, select_h_group_action,
        },
        identity::is_eventually_useful,
        interpretation::{h_group_clue_candidates, h_group_clue_candidates_from_replay},
        model::{CardSet, HGroupConnectionKind, PerspectiveDepth},
        move_kind::HGroupMoveKind,
        perspective::{PerspectiveProjector, ProspectiveTransition},
        plan::SavePrincipleViolation,
        prospective::{
            prospective_clue_hazard, prospective_clue_primary_interpretation,
            prospective_clue_view, prospective_play_view, prospective_team_clue_signal_kinds,
        },
        replay_memo::replay_h_group_inner,
    },
};

#[test]
fn turn_nineteen_bluff_requires_the_reactors_response() {
    // Current user-reviewed p4v0s1 turn 19, branching only the proposed clue.
    // Bob's Truth Principle: Donald sees Alice's p2 and waits for the truthful
    // connection after 4s to Donald. A teammate's imagined Self-Bluff cannot
    // replace that reading. 4s to Alice really does get Donald's r1 immediately.
    let replay = p4v0s1_before_turn8();
    let state = position(replay, 19);
    let d = actor_deductions(&state);
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    for (target, reacts) in [(DONALD, false), (ALICE, true)] {
        let clue = Clue::Rank(Rank::Four);
        let action = Action::Clue { target, clue };
        let touched = d.view().hands[target.index()]
            .iter()
            .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
            .map(|card| card.id)
            .collect::<Vec<_>>();
        let compiled = crate::h_group::prospective::compiled_prospective_clue(
            d.view(),
            HGroupProfile::Max,
            target,
            clue,
            &touched,
        )
        .unwrap();
        let donald = compiled.projection(DONALD).unwrap();
        let blind = CardId::new(23);
        let response = donald.inferred.playable_now.contains(&blind)
            || donald
                .inferred
                .connection
                .is_some_and(|connection| connection.card == blind);
        assert_eq!(response, reacts, "{target:?}");
        let candidate = candidates
            .iter()
            .find(|candidate| candidate.action == action)
            .unwrap();
        assert_eq!(
            candidate.move_kind() == Some(HGroupMoveKind::Bluff),
            reacts,
            "{candidate:?}"
        );
    }
}

#[test]
fn purple_four_progress_precedes_premature_protection() {
    // User-reviewed 2026-09-20, p4v0s1 turn 28, Donald's perspective.
    // The unseen r4 in Donald's hand and future draws must not enter this line.
    let state = position(p4v0s1_before_turn18(), 28);
    let analysis = crate::analyze_position(
        &state.view_for(DONALD).unwrap(),
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig {
            objective: crate::PlanningObjective::PerfectScore,
            ..crate::PlannerConfig::default()
        },
    )
    .unwrap();
    let play = Action::Play(CardId::new(12));
    let forecast = analysis
        .planner
        .root_actions
        .iter()
        .find(|e| e.action == play)
        .unwrap();
    let expected = [
        play,
        Action::Play(CardId::new(26)),
        Action::Clue {
            target: CATHY,
            clue: Clue::Suit(Suit::Purple),
        },
        Action::Play(CardId::new(22)),
        Action::Play(CardId::new(13)),
        Action::Discard(CardId::new(1)),
        Action::Clue {
            target: ALICE,
            clue: Clue::Rank(Rank::Four),
        },
        Action::Discard(CardId::new(18)),
    ];
    assert_eq!(
        forecast
            .projection
            .steps
            .iter()
            .take(expected.len())
            .map(|s| s.projected.action)
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(
        forecast
            .projection
            .recorded_bottom_deck_risks_at(expected.len()),
        0
    );
    assert_eq!(forecast.projection.bottom_deck_risks_at(expected.len()), 0);
    assert_eq!(analysis.planner.best_action, play);
}

#[test]
fn safe_discharge_beats_surplus_discard() {
    // Human-reviewed turn 35: yellow obtains r4 + r5 for one clue with
    // no BDR; Cathy's face-unknown #18 is a safe discard, not a better plan.
    let state = position(p4v0s1_before_turn18(), 35);
    let view = state.view_for(state.current_player()).unwrap();
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig {
            objective: crate::PlanningObjective::PerfectScore,
            ..crate::PlannerConfig::default()
        },
    )
    .unwrap();
    let yellow = Action::Clue {
        target: ALICE,
        clue: Clue::Suit(Suit::Yellow),
    };
    let discard = Action::Discard(CardId::new(18));
    let comparison = analysis
        .planner
        .comparisons
        .iter()
        .find(|comparison| {
            (comparison.left == yellow && comparison.right == discard)
                || (comparison.left == discard && comparison.right == yellow)
        })
        .unwrap();
    // The reviewed ruling compares yellow with discard; it does not rank
    // every other clue that a longer forecast might consider.
    assert_eq!(comparison.preferred, yellow, "{comparison:?}");
}

#[test]
fn unknown_trash_discharge_and_unnecessary_push() {
    // User-reviewed p4v0s1 turns 35–37: yellow focuses trash #29,
    // Donald discharges #28, then Alice pushes #33 because r4 was directly
    // clueable. The older y4 already has a 4 clue; it is not a new benefit.
    let replay = p4v0s1_before_turn18();
    let state = position(replay, 35);
    let d = deductions_for(&state, CATHY);
    let action = Action::Clue {
        target: ALICE,
        clue: Clue::Suit(Suit::Yellow),
    };
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    assert!(
        candidates.iter().any(|c| c.action == action),
        "{candidates:?}"
    );
    let known_trash =
        prospective_clue_view(d.view(), ALICE, Clue::Suit(Suit::Blue), &[CardId::new(36)]);
    let known = LogicalDeductions::new(known_trash).unwrap();
    assert!(
        !infer_h_group(&known, HGroupProfile::Max)
            .signals
            .iter()
            .any(|s| s.turn == 34 && s.kind == HGroupMoveKind::UnknownTrashDischarge)
    );
    let state = position(replay, 36);
    let d = deductions_for(&state, DONALD);
    let notes = infer_h_group(&d, HGroupProfile::Max);
    assert!(
        notes
            .signals
            .iter()
            .any(|s| s.turn == 34 && s.kind == HGroupMoveKind::UnknownTrashDischarge)
    );
    assert!(notes.playable_now.contains(&CardId::new(28)), "{notes:?}");
    let lower = infer_h_group(&d, HGroupProfile::Level(HGroupLevel::Level15));
    assert!(
        !lower
            .signals
            .iter()
            .any(|s| s.turn == 34 && s.kind == HGroupMoveKind::UnknownTrashDischarge)
    );
    let state = position(replay, 37);
    let d = deductions_for(&state, ALICE);
    let notes = infer_h_group(&d, HGroupProfile::Max);
    assert!(
        notes
            .signals
            .iter()
            .any(|s| s.kind == HGroupMoveKind::UnnecessaryTrashPush
                && s.cards.contains(&CardId::new(33))),
        "{notes:?}"
    );
    assert!(notes.playable_now.contains(&CardId::new(33)), "{notes:?}");
    let trash_note = notes
        .cards
        .iter()
        .find(|note| note.card == CardId::new(29))
        .unwrap();
    assert!(!trash_note.identities.is_empty());
    assert!(
        trash_note
            .identities
            .iter()
            .all(|identity| !is_eventually_useful(d.view(), identity))
    );
    assert!(
        !notes.playable_now.contains(&CardId::new(29)),
        "a postponed discard must not restore the false play note"
    );

    assert_eq!(
        select_h_group_action(&d, HGroupProfile::Max),
        Some(Action::Play(CardId::new(33)))
    );
    let lower = infer_h_group(&d, HGroupProfile::Level(HGroupLevel::Level16));
    assert!(!lower.playable_now.contains(&CardId::new(33)));
}

#[test]
fn discharge_response_survives_bobs_projection() {
    // Same reviewed line, but Bob's hand is unavailable to the forecast.
    // Perspective changes must not lose the third-position demonstration.
    let state = position(p4v0s1_before_turn18(), 34);
    let view = state.view_for(BOB).unwrap();
    let after_four = prospective_clue_view(
        &view,
        ALICE,
        Clue::Rank(Rank::Four),
        &[CardId::new(2), CardId::new(36)],
    );
    let after_yellow = ProspectiveTransition::symbolic_clue_by(
        &after_four,
        CATHY,
        ALICE,
        Clue::Suit(Suit::Yellow),
        &[CardId::new(2), CardId::new(29)],
    );
    let (d, replay) = PerspectiveProjector::new(&after_yellow, HGroupProfile::Max)
        .project(DONALD, PerspectiveDepth::NestedRecipients)
        .unwrap();
    let notes = infer_h_group_from_replay(&d, replay, HGroupProfile::Max);
    assert!(notes.playable_now.contains(&CardId::new(28)), "{notes:?}");
    let after_play = prospective_play_view(
        &after_yellow,
        DONALD,
        CardId::new(28),
        Card::new(Suit::Red, Rank::Four),
    );
    let (d, replay) = PerspectiveProjector::new(&after_play, HGroupProfile::Max)
        .project(ALICE, PerspectiveDepth::NestedRecipients)
        .unwrap();
    assert!(
        infer_h_group_from_replay(&d, replay, HGroupProfile::Max)
            .playable_now
            .contains(&CardId::new(33))
    );
}

#[test]
fn known_own_copy_prevents_false_discard_elimination() {
    // Bug-reproduction branch from p4v0s1 turn 29, Alice's perspective.
    // Alice's exact r2 is hidden physically, but is already known. Cathy's
    // later duplicate r2 discard must not claim another r2 in Cathy's hand.
    let state = position(p4v0s1_before_turn18(), 29);
    let mut view = state.view_for(state.current_player()).unwrap();
    let actions = [
        Action::Clue {
            target: CATHY,
            clue: Clue::Suit(Suit::Purple),
        },
        Action::Discard(CardId::new(16)),
        Action::Play(CardId::new(22)),
        Action::Clue {
            target: BOB,
            clue: Clue::Rank(Rank::Five),
        },
        Action::Clue {
            target: DONALD,
            clue: Clue::Suit(Suit::Purple),
        },
        Action::Discard(CardId::new(30)),
        Action::Discard(CardId::new(18)),
        Action::Discard(CardId::new(32)),
    ];
    for action in actions {
        view = match action {
            Action::Clue { target, clue } => {
                let touched = view.hands[target.index()]
                    .iter()
                    .filter(|card| card.identity.is_some_and(|id| clue.matches(id)))
                    .map(|card| card.id)
                    .collect::<Vec<_>>();
                prospective_clue_view(&view, target, clue, &touched)
            }
            Action::Play(card) => prospective_play_view(
                &view,
                view.current_player,
                card,
                view.identity(card).unwrap(),
            ),
            Action::Discard(card) => ProspectiveTransition::discard(
                &view,
                view.current_player,
                card,
                view.identity(card).unwrap(),
            ),
        };
    }
    let deductions = LogicalDeductions::new(view).unwrap();
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    assert!(!inferred.signals.iter().any(|signal| signal.turn == 34
        && signal.kind == HGroupMoveKind::Elimination
        && signal.target == Some(CATHY)));
    assert!(inferred.playable_now.contains(&CardId::new(26)));
}

#[test]
fn trash_push_does_not_need_a_second_play_clue() {
    // Alternative branch from p4v0s1 turn 46: 2s to Alice pushes her g3
    // and ignites Cathy's y3. The pushed g3 remains due after Cathy plays.
    let state = position(p4v0s1_before_turn34(), 46);
    let view = state.view_for(state.current_player()).unwrap();
    let after = prospective_clue_view(&view, ALICE, Clue::Rank(Rank::Two), &[CardId::new(29)]);
    let after = prospective_play_view(
        &after,
        CATHY,
        CardId::new(42),
        Card::new(Suit::Yellow, Rank::Three),
    );
    let (deductions, replay) = PerspectiveProjector::new(&after, HGroupProfile::Max)
        .project(DONALD, PerspectiveDepth::NestedRecipients)
        .unwrap();
    assert!(replay.cards.forced_playable.contains(&CardId::new(44)));
    let candidates = h_group_clue_candidates_from_replay(&deductions, HGroupProfile::Max, &replay);
    assert!(!candidates.iter().any(|candidate| candidate.action
        == Action::Clue {
            target: ALICE,
            clue: Clue::Suit(Suit::Green),
        }
        && candidate.move_kind() == Some(HGroupMoveKind::PlayClue)));
}

#[test]
fn ignition_cannot_promise_both_copies_of_yellow_three() {
    // Derived from p4v0s1 turn 46; this asserts Good Touch, not an optimal move.
    // 1s pushes Donald's y3 and ignites Cathy's y3. Both cannot play.
    // 2s to Alice instead obtains different identities (g3 and y3).
    let state = position(p4v0s1_before_turn34(), 46);
    let deductions = actor_deductions(&state);
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    assert!(!candidates.iter().any(|candidate| candidate.action
        == Action::Clue {
            target: DONALD,
            clue: Clue::Rank(Rank::One),
        }));
    assert!(candidates.iter().any(|candidate| candidate.action
        == Action::Clue {
            target: ALICE,
            clue: Clue::Rank(Rank::Two),
        }));
}

#[test]
fn direct_clue_handoff_preserves_recipient_work() {
    // Derived p4v0s1 turn-44 regression: Alice already knows her y4.
    // It remains the same downstream play if she gives the y3 clue herself,
    // even when that retained commitment is absent from her *new* effects.
    let state = position(p4v0s1_before_turn34(), 44);
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view.clone()).unwrap();
    let notes = infer_h_group(&d, HGroupProfile::Max);
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let clue = candidates
        .iter()
        .find(|c| {
            c.action
                == Action::Clue {
                    target: CATHY,
                    clue: Clue::Suit(Suit::Yellow),
                }
        })
        .unwrap();
    assert!(crate::h_group::draw_distribution::unloaded_hand_handoff(
        &d,
        &notes,
        HGroupProfile::Max,
        clue,
        CardId::new(32)
    ));
}

#[test]
fn unloaded_donald_draws_and_hands_save_to_alice() {
    // User-reviewed p4v0s1 live turn 40: Donald has no known useful
    // cards, Alice has y4. Alice can give the same 5 Save before Bob acts.
    // Conditional y3 belongs in Donald's hand rather than behind Alice's y4.
    let state = position(p4v0s1_before_turn34(), 40);
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view.clone()).unwrap();
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let save = candidates
        .iter()
        .find(|c| {
            c.action
                == Action::Clue {
                    target: BOB,
                    clue: Clue::Rank(Rank::Five),
                }
        })
        .unwrap();
    let yellow = crate::h_group::draw_distribution::completion_times_after_clue(
        &d,
        HGroupProfile::Max,
        save,
        Card::new(Suit::Yellow, Rank::Three),
    );
    let yellow = yellow.expect("the y3/y4 prefix is funded even if the y5 tail is not");
    assert!(yellow.0 < yellow.1, "{yellow:?}");
    assert!(
        crate::h_group::draw_distribution::unloaded_hand_handoff(
            &d,
            &inferred,
            HGroupProfile::Max,
            save,
            CardId::new(23),
        ),
        "the useful-workload handoff independently supports Donald drawing"
    );
    assert!(
        crate::h_group::draw_distribution::discard_priority(
            &d,
            &inferred,
            HGroupProfile::Max,
            &candidates,
            CardId::new(23),
        )
        .is_some()
    );
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    assert_eq!(
        analysis.planner.best_action,
        Action::Discard(CardId::new(23))
    );
}

#[test]
fn reviewed_turn_twenty_six_discard_has_no_bottom_deck_risk() {
    // User-reviewed current p4v0s1 turn 26: y3/g3 would have been play
    // clued; all other useful possibilities have visible replacements. The
    // Save Principle exclusions themselves, and the uncertain domain without
    // the team's history, are the #26 row of
    // reviewed_save_principle_exclusions_apply_after_plays_and_clues.
    let fixture = p4v0s1_before_turn19();
    let state = position(fixture, 26);
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view.clone()).unwrap();
    let notes = infer_h_group(&d, HGroupProfile::Max);
    let card = CardId::new(5);
    let domain =
        crate::h_group::chop_safety::discard_domain(&d, &notes, HGroupProfile::Max, card).unwrap();
    assert!(domain.len() > 1, "safe to discard does not mean identified");
    assert!(domain.iter().all(|identity| {
        !is_eventually_useful(&view, identity)
            || view
                .hands
                .iter()
                .flatten()
                .any(|other| other.id != card && other.identity == Some(identity))
    }));
    let (_, projection) = crate::h_group::symbolic_line::project_leaf_projection(
        &view,
        HGroupProfile::Max,
        Action::Discard(card),
        &crate::AnalysisControl::default(),
    )
    .unwrap();
    assert_eq!(projection.maximum_bottom_deck_risks(), 0);
    assert!(projection.unresolved_discard.is_none());
    assert_ne!(projection.discard_branches, []);
    for branch in &projection.discard_branches {
        assert_eq!(branch.continuation.resources.tokens, view.clue_tokens + 1);
        assert_eq!(branch.continuation.steps[0].consequences.discards, 1);
        assert_eq!(
            branch.continuation.steps[0].consequences.bottom_deck_risk,
            None
        );
        assert_eq!(
            branch.continuation.steps[0]
                .consequences
                .save_principle_violation,
            None
        );
    }
}

#[test]
fn reviewed_save_principle_exclusions_apply_after_plays_and_clues() {
    // The user's p4v0s1 rulings at live turns 33, 38 and 40 establish
    // the same inference, not three independent strategic exceptions.
    // Turn 42 checks the same invariant when a Save exposes the next chop;
    // it is a derived regression, not a separate human optimal-move ruling.
    // Turn 44 covers a predecessor's voluntary trash discard with tokens.
    let current = p4v0s1_before_turn19();
    let historical = p4v0s1_before_turn34();
    for (fixture, turn, id) in [
        (&current, 26, 5),
        (&historical, 33, 1),
        (&historical, 38, 16),
        (&historical, 40, 23),
        (&historical, 42, 30),
        (&historical, 44, 32),
    ] {
        let state = fixture.state_at_turn(turn - 1).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let d = LogicalDeductions::new(view.clone()).unwrap();
        let notes = infer_h_group(&d, HGroupProfile::Max);
        let card = CardId::new(id);
        let literal = d.possible_identities(card).unwrap();
        let domain =
            crate::h_group::chop_safety::discard_domain(&d, &notes, HGroupProfile::Max, card)
                .unwrap();
        for suit in [Suit::Yellow, Suit::Green] {
            let identity = Card::new(suit, Rank::Three);
            assert!(literal.contains(identity));
            assert!(!domain.contains(identity), "turn {turn}: {identity:?}");
        }
        assert!(!domain.is_empty());
        assert_eq!(d.possible_identities(card), Some(literal));
        // This is historical convention evidence, not permission to assume
        // every unclued card is safe without a protection opportunity.
        let mut without_history = view;
        without_history.history.clear();
        let without_history = LogicalDeductions::new(without_history).unwrap();
        assert_eq!(
            crate::h_group::chop_safety::discard_domain(
                &without_history,
                &notes,
                HGroupProfile::Max,
                card,
            ),
            without_history.possible_identities(card)
        );
    }
}

#[test]
fn donald_discard_does_not_invent_playable_three_risk() {
    // User-reviewed live turn 40: an available 5 Save is not grounds to
    // reintroduce excluded y3/g3 possibilities into Donald's BDR estimate.
    let state = position(p4v0s1_before_turn18(), 40);
    let view = state.view_for(state.current_player()).unwrap();
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    let discard = analysis
        .planner
        .root_actions
        .iter()
        .find(|action| action.action == Action::Discard(CardId::new(23)))
        .unwrap();
    assert_eq!(discard.projection.forecast_discard_risk(), Some(0));
}

#[test]
fn save_principle_does_not_infer_safe_chop_for_an_occupied_player() {
    // Actual p4v0s1 positions with a queued response. A clue/play elsewhere
    // is not evidence that this player should abandon that response to draw.
    for turn in [6, 24, 36] {
        let state = p4v0s1_before_turn18().state_at_turn(turn - 1).unwrap();
        let d = actor_deductions(&state);
        let notes = infer_h_group(&d, HGroupProfile::Max);
        assert!(!notes.playable_now.is_empty() || notes.connection.is_some());
        let chop = notes.chops[d.view().observer.index()].unwrap();
        assert_eq!(
            crate::h_group::chop_safety::discard_domain(&d, &notes, HGroupProfile::Max, chop),
            d.possible_identities(chop),
            "turn {turn}"
        );
    }
}

#[test]
fn forecast_discharge_needs_giver_evidence() {
    // Bug-reproduction branch from reviewed turn 39, not an optimal line:
    // after yellow Save and trash discards, Bob cannot assume Cathy's
    // hidden chop is y3 simply because a Discharge would promise y3.
    let state = position(p4v0s1_before_turn18(), 39);
    let mut view = state.view_for(CATHY).unwrap();
    let actions = [
        Action::Clue {
            target: ALICE,
            clue: Clue::Suit(Suit::Yellow),
        },
        Action::Clue {
            target: BOB,
            clue: Clue::Rank(Rank::Five),
        },
        Action::Discard(CardId::new(36)),
        Action::Discard(CardId::new(30)),
        Action::Clue {
            target: DONALD,
            clue: Clue::Suit(Suit::Purple),
        },
        Action::Discard(CardId::new(35)),
        Action::Discard(CardId::new(38)),
    ];
    for action in actions {
        let actor = view.current_player;
        view = match action {
            Action::Clue { target, clue } => {
                let touched = view.hands[target.index()]
                    .iter()
                    .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
                    .map(|card| card.id)
                    .collect::<Vec<_>>();
                crate::h_group::perspective::ProspectiveTransition::symbolic_clue_by(
                    &view, actor, target, clue, &touched,
                )
            }
            Action::Discard(card) => crate::h_group::perspective::ProspectiveTransition::discard(
                &view,
                actor,
                card,
                view.identity(card).unwrap(),
            ),
            Action::Play(_) => unreachable!(),
        };
    }
    let (d, replay) =
        crate::h_group::perspective::PerspectiveProjector::new(&view, HGroupProfile::Max)
            .project(
                BOB,
                crate::h_group::model::PerspectiveDepth::NestedRecipients,
            )
            .unwrap();
    assert!(crate::h_group::identity::sight_of(d.view(), CardId::new(18)).is_hidden());
    let candidates = crate::h_group::interpretation::h_group_clue_candidates_from_replay(
        &d,
        HGroupProfile::Max,
        &replay,
    );
    assert!(!candidates.iter().any(|c| c.action
        == Action::Clue {
            target: DONALD,
            clue: Clue::Rank(Rank::One)
        }
        && c.move_kind() == Some(HGroupMoveKind::TrashPushDischarge)));
}

#[test]
fn four_save_accounts_for_collateral_trash() {
    // p4v0s1 turn 39: y4 is the exact critical focus, g4 is already clued
    // in Cathy, and the other suits are complete. Alice's other touched
    // 4s cannot be useful, even though literal rank information permits it.
    let mut state = position(p4v0s1_before_turn18(), 39);
    state
        .apply(Action::Clue {
            target: ALICE,
            clue: Clue::Rank(Rank::Four),
        })
        .unwrap();
    let d = deductions_for(&state, ALICE);
    let notes = infer_h_group(&d, HGroupProfile::Max);
    for id in [36, 38] {
        let note = notes
            .cards
            .iter()
            .find(|note| note.card == CardId::new(id))
            .unwrap();
        assert!(!note.identities.is_empty());
        // The visible clued g4 makes this possibility trash, not impossible.
        assert!(note.identities.contains(Card::new(Suit::Green, Rank::Four)));
        assert!(
            note.identities.iter().all(|identity| {
                !crate::h_group::identity::is_eventually_useful(d.view(), identity)
                    || (identity == Card::new(Suit::Green, Rank::Four)
                        && d.view().hands[2].iter().any(|card| {
                            card.identity == Some(identity)
                                && notes.clued_or_promised().contains(&card.id)
                        }))
            }),
            "{note:?}"
        );
    }
    assert_eq!(
        notes
            .cards
            .iter()
            .find(|note| note.card == CardId::new(2))
            .unwrap()
            .identities,
        crate::IdentitySet::singleton(Card::new(Suit::Yellow, Rank::Four))
    );
}

#[test]
fn missing_connectors_compare_both_drawers() {
    // Reviewed p4v0s1 turn 38: Bob's discard has zero BDR. Compare who
    // draws, conditional on each missing 3, with the same y4 Save funded.
    // Never use the actual r3 on Bob's chop or assign an unseen 5 to him.
    let state = position(p4v0s1_before_turn34(), 38);
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view.clone()).unwrap();
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let save = candidates
        .iter()
        .find(|c| {
            c.action
                == Action::Clue {
                    target: ALICE,
                    clue: Clue::Rank(Rank::Four),
                }
        })
        .unwrap();
    let yellow = crate::h_group::draw_distribution::completion_times_after_clue(
        &d,
        HGroupProfile::Max,
        save,
        Card::new(Suit::Yellow, Rank::Three),
    )
    .unwrap();
    let green = crate::h_group::draw_distribution::completion_times_after_clue(
        &d,
        HGroupProfile::Max,
        save,
        Card::new(Suit::Green, Rank::Three),
    )
    .unwrap();
    eprintln!("conditional y3 completion: {yellow:?}; g3: {green:?}");
    assert!(yellow.0 <= yellow.1);
    assert!(green.0 < green.1);
    let notes = infer_h_group(&d, HGroupProfile::Max);
    assert!(
        crate::h_group::draw_distribution::discard_priority(
            &d,
            &notes,
            HGroupProfile::Max,
            &candidates,
            CardId::new(16)
        )
        .is_some(),
        "handoff was rejected"
    );
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    assert_eq!(
        analysis.planner.best_action,
        Action::Discard(CardId::new(16)),
        "{:#?}",
        analysis.planner.comparisons
    );
}

#[test]
fn four_save_projects_the_reviewed_discharge() {
    // The user replaced the old turn-34 direct r4 clue with 4s to Alice.
    // That Save enables the reviewed yellow UTD and Unnecessary Trash Push:
    // it is no longer an inert Early Save while the direct line gets two plays.
    let state = position(p4v0s1_before_turn18(), 34);
    let view = state.view_for(state.current_player()).unwrap();
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    let play_clue = Action::Clue {
        target: DONALD,
        clue: Clue::Rank(Rank::Four),
    };
    let save = Action::Clue {
        target: ALICE,
        clue: Clue::Rank(Rank::Four),
    };
    let candidate = |action| {
        analysis
            .planner
            .root_actions
            .iter()
            .find(|value| value.action == action)
            .unwrap()
    };
    let play_rotation = candidate(play_clue).symbolic_line.first_rotation.unwrap();
    let save_rotation = candidate(save).symbolic_line.first_rotation.unwrap();
    assert_eq!(play_rotation.value.score, state.score() + 2);
    assert_eq!(save_rotation.value.score, play_rotation.value.score);
    assert!(play_rotation.value.clues >= play_rotation.value.clue_demand);
    assert!(save_rotation.value.clues >= save_rotation.value.clue_demand);
    assert!(save_rotation.value.secured_future_plays > play_rotation.value.secured_future_plays);
}

#[test]
fn chop_safety_survives_later_token_exhaustion() {
    // User-reviewed p4v0s1 turn 38: Alice's earlier declined protection
    // rules out y3/g3 on Bob's chop. Her turn-37 zero-token play does not
    // erase that evidence, nor does Bob's unplayable clued 5.
    let state = position(p4v0s1_before_turn18(), 38);
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view.clone()).unwrap();
    let notes = infer_h_group(&d, HGroupProfile::Max);
    let card = CardId::new(16);
    let domain =
        crate::h_group::chop_safety::discard_domain(&d, &notes, HGroupProfile::Max, card).unwrap();
    for suit in [Suit::Yellow, Suit::Green] {
        let identity = Card::new(suit, Rank::Three);
        assert!(d.possible_identities(card).unwrap().contains(identity));
        assert!(!domain.contains(identity), "{identity:?}: {domain:?}");
    }
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    let discard = analysis
        .planner
        .root_actions
        .iter()
        .find(|action| action.action == Action::Discard(card))
        .unwrap();
    assert_eq!(discard.projection.forecast_discard_risk(), Some(0));
}

#[test]
fn known_purple_trash_does_not_invent_a_discharge() {
    // Counterfactual from p4v0s1 turn 34: Save Alice's critical y4. Purple
    // is complete, so purple to Donald is not an *unknown* trash discharge.
    let mut state = position(p4v0s1_before_turn18(), 34);
    state
        .apply(Action::Clue {
            target: ALICE,
            clue: Clue::Rank(Rank::Four),
        })
        .unwrap();
    let d = actor_deductions(&state);
    let purple = Action::Clue {
        target: DONALD,
        clue: Clue::Suit(Suit::Purple),
    };
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    assert!(
        candidates
            .iter()
            .filter(|candidate| candidate.action == purple)
            .all(|candidate| candidate.move_kind() != Some(HGroupMoveKind::Discharge))
    );
    state.apply(purple).unwrap();
    let d = actor_deductions(&state);
    let notes = infer_h_group(&d, HGroupProfile::Max);
    assert!(!notes.playable_now.contains(&CardId::new(28)), "{notes:#?}");
    assert_eq!(
        select_h_group_action(&d, HGroupProfile::Max),
        Some(Action::Discard(CardId::new(35)))
    );
}

#[test]
fn red_four_enables_red_five_instead_of_a_scream() {
    // Fixture turn 36: Cathy has just clued Alice's r5. Donald should play
    // his known r4, not Scream to protect Alice's y4 and prevent r5 playing.
    let state = position(p4v0s1_before_turn18(), 36);
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view).unwrap();
    let replay = replay_h_group(&d, HGroupProfile::Max);
    let notes = infer_h_group_from_replay(&d, replay.clone(), HGroupProfile::Max);
    assert!(!crate::h_group::decision::emergency_discard_is_required(
        d.view(),
        &notes,
        &replay,
        HGroupProfile::Max
    ));
    assert_eq!(
        select_h_group_action(&d, HGroupProfile::Max),
        Some(Action::Play(CardId::new(28)))
    );
}

#[test]
fn unloaded_hand_uses_declined_protection_to_draw_safely() {
    // User-reviewed p4v0s1 turn 33: Alice has no work queued; Bob can give
    // the same r4 clue. Do not use Alice's actual y1 or her hidden new r5.
    let state = position(p4v0s1_before_turn18(), 33);
    let view = state.view_for(state.current_player()).unwrap();
    let deductions = LogicalDeductions::new(view.clone()).unwrap();
    let notes = infer_h_group(&deductions, HGroupProfile::Max);
    let card = CardId::new(1);
    let domain =
        crate::h_group::chop_safety::discard_domain(&deductions, &notes, HGroupProfile::Max, card)
            .unwrap();
    for identity in [
        Card::new(Suit::Yellow, Rank::Three),
        Card::new(Suit::Green, Rank::Three),
        Card::new(Suit::Yellow, Rank::Four),
        Card::new(Suit::Red, Rank::Five),
    ] {
        assert!(!domain.contains(identity), "{identity:?}: {domain:?}");
    }
    assert!(domain.contains(Card::new(Suit::Red, Rank::Four)));
    assert!(domain.contains(Card::new(Suit::Green, Rank::Four)));
    // An unprotected newly drawn card is not the old chop. Missing history
    // cannot establish a declined protection opportunity.
    let fresh = CardId::new(33);
    assert_eq!(
        crate::h_group::chop_safety::discard_domain(&deductions, &notes, HGroupProfile::Max, fresh),
        deductions.possible_identities(fresh)
    );
    let mut no_token = view.clone();
    no_token.clue_tokens = 0;
    no_token.history.clear();
    let no_token = LogicalDeductions::new(no_token).unwrap();
    assert_eq!(
        crate::h_group::chop_safety::discard_domain(&no_token, &notes, HGroupProfile::Max, card),
        no_token.possible_identities(card)
    );
    // The literal domain remains unchanged; the convention does not tell
    // Alice her actual card, nor justify playing it.
    assert!(
        deductions
            .possible_identities(card)
            .unwrap()
            .contains(Card::new(Suit::Green, Rank::Three))
    );
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    let discard = analysis
        .planner
        .root_actions
        .iter()
        .find(|action| action.action == Action::Discard(card))
        .unwrap();
    assert_eq!(discard.projection.forecast_discard_risk(), Some(0));
    assert_eq!(
        analysis.planner.best_action,
        Action::Discard(card),
        "{:#?}",
        analysis.planner.comparisons
    );
}

#[test]
fn two_for_one_survives_unresolved_discard_comparison() {
    // User-reviewed turn 4: neither 1s nor 4s proves avoidance of BDR;
    // retain the stronger 2-for-1 instead of awarding an unfinished line zero.
    let state = position(p4v0s1_before_turn18(), 4);
    let view = state.view_for(state.current_player()).unwrap();
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    assert_eq!(
        analysis.planner.best_action,
        Action::Clue {
            target: CATHY,
            clue: Clue::Rank(Rank::Four)
        }
    );
}

#[test]
fn critical_five_is_not_zero_value_in_a_chop_exchange() {
    let state = position(p4v0s1_before_turn18(), 18);
    let view = state.view_for(state.current_player()).unwrap();
    assert_eq!(
        crate::h_group::symbolic_line::important_discard(
            &view,
            HGroupProfile::Max,
            CardId::new(22)
        )
        .0,
        Some(SavePrincipleViolation::CriticalCard)
    );
    assert_eq!(
        crate::h_group::frontier_value::worsened_chop_exposure(
            &view,
            &view,
            HGroupProfile::Max,
            Some(CardId::new(22)),
            Some(CardId::new(18))
        ),
        None
    );
}

#[test]
fn tempo_does_not_exchange_purple_four_for_red_three() {
    // User-reviewed alternative from Donald's turn 4. His unknown 3s are
    // not replacements for Bob's visible r3. Draws remain blank.
    let state = position(p4v0s1_before_turn18(), 4);
    let mut view = state.view_for(state.current_player()).unwrap();
    for action in [
        Action::Clue {
            target: ALICE,
            clue: Clue::Rank(Rank::One),
        },
        Action::Play(CardId::new(1)),
        Action::Play(CardId::new(4)),
    ] {
        let (d, r) = PerspectiveProjector::new(&view, HGroupProfile::Max)
            .project(view.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let i = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
        view = crate::h_group::symbolic_line::apply_symbolic_action(
            &view,
            &d,
            &i,
            view.current_player,
            action,
        )
        .unwrap()
        .0;
    }
    let (d, _) = PerspectiveProjector::new(&view, HGroupProfile::Max)
        .project(view.current_player, PerspectiveDepth::NestedRecipients)
        .unwrap();
    let action = Action::Clue {
        target: BOB,
        clue: Clue::Rank(Rank::Two),
    };
    assert_ne!(
        crate::h_group::symbolic_line::choose_follow_up(
            d.view(),
            &d,
            HGroupProfile::Max,
            &crate::AnalysisControl::default(),
            &[],
        )
        .unwrap(),
        Some(action)
    );
    for (identity, expected) in [
        (
            Card::new(Suit::Blue, Rank::Three),
            Action::Discard(CardId::new(8)),
        ),
        // Blue and 3 to Alice are the same 1-for-1 move on her blue 3.
        // Negative blue is generally better than negative 3 for the rest of
        // her hand, so color wins (user review, 2026-12-11).
        (
            Card::new(Suit::Yellow, Rank::Three),
            Action::Clue {
                target: ALICE,
                clue: Clue::Suit(Suit::Blue),
            },
        ),
    ] {
        // Explicit conditional assignments, never supplied to the root as
        // known facts. Other draws and the un-clued hidden slots stay blank.
        let mut branch = view.clone();
        branch.hands[3]
            .iter_mut()
            .find(|c| c.id == CardId::new(13))
            .unwrap()
            .identity = Some(Card::new(Suit::Purple, Rank::Three));
        branch.hands[3]
            .iter_mut()
            .find(|c| c.id == CardId::new(14))
            .unwrap()
            .identity = Some(identity);
        let (d, _) = PerspectiveProjector::new(&branch, HGroupProfile::Max)
            .project(branch.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let selected = crate::h_group::symbolic_line::choose_follow_up(
            d.view(),
            &d,
            HGroupProfile::Max,
            &crate::AnalysisControl::default(),
            &[],
        )
        .unwrap();
        assert_eq!(
            selected,
            Some(expected),
            "conditional {identity:?}; candidates {:?}",
            analyze_h_group_convention(&d, HGroupProfile::Max).actions
        );
    }
}

#[test]
fn projected_bob_plays_blue_one_before_queueing_yellow_two() {
    // User-reviewed hypothetical from p4v0s1 turn 3. At turn 6 Bob has
    // b1 to play; merely counting another held card must not force him to
    // spend a clue on Donald's y2 instead. Cathy's hidden cards stay hidden.
    let state = position(p4v0s1_before_turn18(), 3);
    let mut view = state.view_for(state.current_player()).unwrap();
    for action in [
        Action::Clue {
            target: BOB,
            clue: Clue::Suit(Suit::Blue),
        },
        Action::Clue {
            target: ALICE,
            clue: Clue::Rank(Rank::One),
        },
        Action::Play(CardId::new(1)),
    ] {
        let (deductions, replay) = PerspectiveProjector::new(&view, HGroupProfile::Max)
            .project(view.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let inferences = infer_h_group_from_replay(&deductions, replay, HGroupProfile::Max);
        view = crate::h_group::symbolic_line::apply_symbolic_action(
            &view,
            &deductions,
            &inferences,
            view.current_player,
            action,
        )
        .unwrap()
        .0;
    }
    let (deductions, _) = PerspectiveProjector::new(&view, HGroupProfile::Max)
        .project(view.current_player, PerspectiveDepth::NestedRecipients)
        .unwrap();
    assert_eq!(
        crate::h_group::symbolic_line::choose_follow_up(
            deductions.view(),
            &deductions,
            HGroupProfile::Max,
            &crate::AnalysisControl::default(),
            &[],
        )
        .unwrap(),
        Some(Action::Play(CardId::new(4))),
    );
}

#[test]
fn demonstrated_reverse_layer_survives_nonadjacent_recipient() {
    // User-reviewed red branch, p4v0s1 turn 25: Alice's p2 blind play
    // demonstrated the red connection to Cathy, with Bob between them.
    let state = position(p4v0s1_before_turn18(), 18);
    let mut view = state.view_for(state.current_player()).unwrap();
    for action in [
        Action::Clue {
            target: CATHY,
            clue: Clue::Suit(Suit::Red),
        },
        Action::Discard(CardId::new(9)),
        Action::Clue {
            target: CATHY,
            clue: Clue::Rank(Rank::Five),
        },
        Action::Play(CardId::new(24)),
        Action::Play(CardId::new(17)),
        Action::Clue {
            target: DONALD,
            clue: Clue::Suit(Suit::Purple),
        },
        Action::Play(CardId::new(14)),
    ] {
        let (d, r) = PerspectiveProjector::new(&view, HGroupProfile::Max)
            .project(view.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
        view = crate::h_group::symbolic_line::apply_symbolic_action(
            &view,
            &d,
            &inferred,
            view.current_player,
            action,
        )
        .unwrap()
        .0;
    }
    let (d, r) = PerspectiveProjector::new(&view, HGroupProfile::Max)
        .project(view.current_player, PerspectiveDepth::NestedRecipients)
        .unwrap();
    let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
    assert_eq!(inferred.connection.unwrap().card, CardId::new(21));
    assert!(inferred.demonstrated_connections.contains(&CardId::new(21)));
}

#[test]
fn generation_discard_projects_reviewed_direct_green_line() {
    // User-reviewed Donald perspective at turn 20, for both root clues.
    // Future draws remain blank; #1 being y1 is visible to Donald, not Alice.
    let state = position(p4v0s1_before_turn18(), 20);
    let analysis = crate::analyze_position(
        &state.view_for(state.current_player()).unwrap(),
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    let clue = |target, clue| Action::Clue {
        target: PlayerId::new(target),
        clue,
    };
    for root in [
        clue(2, Clue::Suit(Suit::Purple)),
        clue(2, Clue::Rank(Rank::Five)),
    ] {
        let candidate = analysis
            .planner
            .root_actions
            .iter()
            .find(|c| c.action == root)
            .unwrap();
        let actions = candidate
            .projection
            .steps
            .iter()
            .map(|s| s.projected.action)
            .collect::<Vec<_>>();
        let expected = [
            root,
            Action::Play(CardId::new(24)),
            Action::Play(CardId::new(17)),
            clue(0, Clue::Suit(Suit::Red)),
            Action::Play(CardId::new(14)),
            Action::Discard(CardId::new(1)),
            clue(2, Clue::Suit(Suit::Green)),
            Action::Play(CardId::new(25)),
            Action::Play(CardId::new(12)),
            Action::Play(CardId::new(21)),
            Action::Discard(CardId::new(5)),
            Action::Play(CardId::new(22)),
        ];
        assert!(
            actions.starts_with(&expected[..6]),
            "root {root:?}: {actions:?}"
        );
        // The user permits a finesse/bluff as well as a direct clue. Test
        // the named direct-green branch explicitly, without requiring it to
        // beat every other clue to g2 (e.g. a rank clue also touching r2).
        let mut view = state.view_for(state.current_player()).unwrap();
        for action in expected.iter().take(6) {
            let (d, r) = PerspectiveProjector::new(&view, HGroupProfile::Max)
                .project(view.current_player, PerspectiveDepth::NestedRecipients)
                .unwrap();
            let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
            view = crate::h_group::symbolic_line::apply_symbolic_action(
                &view,
                &d,
                &inferred,
                view.current_player,
                *action,
            )
            .unwrap()
            .0;
        }
        let (d, r) = PerspectiveProjector::new(&view, HGroupProfile::Max)
            .project(view.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        assert!(
            h_group_clue_candidates_from_replay(&d, HGroupProfile::Max, &r)
                .iter()
                .any(|candidate| candidate.action == expected[6]),
            "the direct green clue must be admitted, not merely forced by the test"
        );
        let (_, branch) = crate::h_group::symbolic_line::project_h_group_projection(
            &view,
            HGroupProfile::Max,
            expected[6],
            32,
            &crate::AnalysisControl::default(),
        )
        .unwrap();
        let actual = branch
            .steps
            .iter()
            .map(|s| s.projected.action)
            .collect::<Vec<_>>();
        // The purple branch establishes p5. Rank 5 alone still leaves its
        // suit ambiguous; do not force a blind 5 play to make the lines match.
        // The requested subsequent red-to-Bob clue also needs clarification
        // because Donald retains his clued r3. These tails are not frozen.
        let through = if root == clue(2, Clue::Suit(Suit::Purple)) {
            12
        } else {
            11
        };
        assert!(
            actual.starts_with(&expected[6..through]),
            "root {root:?}, green branch: {actual:?}"
        );
    }
}

#[test]
fn fives_chop_move_prevents_critical_purple_five_loss() {
    // Reviewed turn-18 continuation: Donald must save Cathy's p5 at turn
    // 20, not give red and discard that critical card in the continuation.
    let state = position(p4v0s1_before_turn18(), 20);
    let analysis = crate::analyze_position(
        &state.view_for(state.current_player()).unwrap(),
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    let five = Action::Clue {
        target: CATHY,
        clue: Clue::Rank(Rank::Five),
    };
    let red = Action::Clue {
        target: CATHY,
        clue: Clue::Suit(Suit::Red),
    };
    // This regression covers the identified critical-loss comparison, not
    // the still-unresolved generation-discard continuation of other clues.
    assert!(analysis.planner.comparisons.iter().any(|comparison| {
        ((comparison.left == five && comparison.right == red)
            || (comparison.left == red && comparison.right == five))
            && comparison.preferred == five
            && comparison.reason == crate::ComparisonReason::SavePrinciple
    }));
}

#[test]
fn known_five_refund_does_not_force_scream_discard() {
    // User-reviewed purple line from p4v0s1 turn 18: at turn 22 Bob plays
    // b5, returning a clue. Level 7 forbids forcing the riskier Scream when
    // a less dangerous way to provide the token is available.
    let state = position(p4v0s1_before_turn18(), 22);
    assert_eq!(
        state.view_for(state.current_player()).unwrap().clue_tokens,
        0
    );
    let analysis = crate::analyze_position(
        &state.view_for(state.current_player()).unwrap(),
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    let expected = Action::Play(CardId::new(17));
    assert!(
        analysis
            .planner
            .root_actions
            .iter()
            .any(|c| c.action == expected)
    );
    assert_eq!(analysis.planner.best_action, expected);
}

#[test]
fn self_finesse_survives_nested_hidden_connector() {
    // p4v0s1 turn 28: Donald cannot see his own r1, but Alice has publicly
    // completed the r1 Self-Finesse. Her r2 must not become Unrecognized when
    // Donald projects Alice's next turn with his own cards hidden.
    let state = position(p4v0s1_before_turn18(), 28);
    let view = state.view_for(DONALD).unwrap();
    let (d, r) = PerspectiveProjector::new(&view, HGroupProfile::Max)
        .project(ALICE, PerspectiveDepth::NestedRecipients)
        .unwrap();
    let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
    let note = inferred
        .cards
        .iter()
        .find(|note| note.card == CardId::new(26))
        .unwrap();
    assert_eq!(
        note.identities,
        IdentitySet::singleton(Card::new(Suit::Red, Rank::Two))
    );
    assert!(inferred.playable_now.contains(&CardId::new(26)));
}

#[test]
fn recipient_self_finesse_requires_no_direct_play_alternative() {
    // User-reviewed p4v0s1 turn 24: the prior g2 Play Clue means Alice
    // cannot interpret 2s as a direct g2 play. Donald can leave r1 to her.
    let state = position(p4v0s1_before_turn18(), 24);
    let d = actor_deductions(&state);
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    assert_eq!(inferred.connection.unwrap().card, CardId::new(14));

    // Removing the earlier g2 promise (replacing green with a 5 Save)
    // preserves the direct-play alternative described by the user. Donald
    // must demonstrate r1, rather than let Alice bomb her r2 as g2.
    let mut alternative = position(p4v0s1_before_turn18(), 20);
    for action in [
        Action::Clue {
            target: CATHY,
            clue: Clue::Rank(Rank::Five),
        },
        Action::Play(CardId::new(24)),
        Action::Play(CardId::new(17)),
        Action::Clue {
            target: ALICE,
            clue: Clue::Rank(Rank::Two),
        },
    ] {
        alternative.apply(action).unwrap();
    }
    let d = deductions_for(&alternative, DONALD);
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    assert_eq!(inferred.connection.unwrap().card, CardId::new(23));

    let state = position(p4v0s1_before_turn18(), 25);
    let d = deductions_for(&state, ALICE);
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    assert_eq!(inferred.connection.unwrap().card, CardId::new(21));
}

#[test]
fn fresh_bluff_precedes_an_older_clued_prompt() {
    // User-reviewed purple branch at p4v0s1 turn 24: Donald must show
    // the Bluff immediately; his clued p3 remains due afterwards.
    let state = position(p4v0s1_before_turn18(), 18);
    let mut view = state.view_for(state.current_player()).unwrap();
    for action in [
        Action::Clue {
            target: DONALD,
            clue: Clue::Suit(Suit::Purple),
        },
        Action::Discard(CardId::new(9)),
        Action::Clue {
            target: CATHY,
            clue: Clue::Rank(Rank::Five),
        },
        Action::Play(CardId::new(24)),
        Action::Play(CardId::new(17)),
        Action::Clue {
            target: ALICE,
            clue: Clue::Rank(Rank::Four),
        },
    ] {
        let (d, r) = PerspectiveProjector::new(&view, HGroupProfile::Max)
            .project(view.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
        view = crate::h_group::symbolic_line::apply_symbolic_action(
            &view,
            &d,
            &inferred,
            view.current_player,
            action,
        )
        .unwrap()
        .0;
    }
    let (d, r) = PerspectiveProjector::new(&view, HGroupProfile::Max)
        .project(view.current_player, PerspectiveDepth::NestedRecipients)
        .unwrap();
    assert!(
        r.pending_connections
            .active()
            .any(|pending| pending.cards.contains(&CardId::new(14))
                && pending.kind == HGroupConnectionKind::Prompt)
    );
    let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
    assert_eq!(inferred.connection.unwrap().card, CardId::new(23));
}

#[test]
#[allow(clippy::too_many_lines)]
fn purple_line_uses_fives_chop_move() {
    // Reviewed p4v0s1 branch, turns 14-22. This does not change the fixture:
    // green to Donald, b4, g1, discard y4, then purple to Donald.
    let mut state = position(p4v0s1_before_turn18(), 15);
    for action in [
        Action::Play(CardId::new(11)),
        Action::Play(CardId::new(20)),
        Action::Discard(CardId::new(0)),
    ] {
        state.apply(action).unwrap();
    }
    let purple = Action::Clue {
        target: DONALD,
        clue: Clue::Suit(Suit::Purple),
    };
    let five = Action::Clue {
        target: CATHY,
        clue: Clue::Rank(Rank::Five),
    };
    let source = state.view_for(state.current_player()).unwrap();
    let mut public = source.clone();
    for action in [purple, Action::Discard(CardId::new(9))] {
        let (d, r) = PerspectiveProjector::new(&public, HGroupProfile::Max)
            .project(public.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let notes = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
        public = crate::h_group::symbolic_line::apply_symbolic_action(
            &public,
            &d,
            &notes,
            public.current_player,
            action,
        )
        .unwrap()
        .0;
    }
    let (donald, _) = PerspectiveProjector::new(&public, HGroupProfile::Max)
        .project(DONALD, PerspectiveDepth::NestedRecipients)
        .unwrap();
    let candidates = h_group_clue_candidates(&donald, HGroupProfile::Max);
    let purple_to_cathy = Action::Clue {
        target: CATHY,
        clue: Clue::Suit(Suit::Purple),
    };
    let candidate = candidates
        .iter()
        .find(|c| c.action == purple_to_cathy)
        .unwrap();
    assert_eq!(candidate.purpose(), CluePurpose::Play);
    assert_eq!(
        candidates
            .iter()
            .find(|c| c.action == five)
            .unwrap()
            .move_kind(),
        Some(HGroupMoveKind::FiveChopMove)
    );
    let (_, risky) = crate::h_group::symbolic_line::project_h_group_projection(
        &public,
        HGroupProfile::Max,
        purple_to_cathy,
        3,
        &crate::AnalysisControl::default(),
    )
    .unwrap();
    assert_eq!(
        risky
            .steps
            .iter()
            .map(|step| step.projected.action)
            .collect::<Vec<_>>(),
        vec![
            purple_to_cathy,
            Action::Play(CardId::new(24)),
            Action::Play(CardId::new(17))
        ]
    );
    // Superseded: this block once required Bob to Scream Discard here. Level
    // 7 forbids a Scream when a less dangerous way exists, and Bob's known
    // b5 refunds a clue (p4v0s1::known_five_refund_does_not_force_scream_discard).
    // https://hanabi.github.io/level-7/#the-scream-discard
    assert_eq!(risky.unresolved_discard, None);
    assert_eq!(risky.maximum_save_violations(), 0);
    let (_, projection) = crate::h_group::symbolic_line::project_h_group_projection(
        &source,
        HGroupProfile::Max,
        purple,
        5,
        &crate::AnalysisControl::default(),
    )
    .unwrap();
    let actions = projection
        .steps
        .iter()
        .map(|step| step.projected.action)
        .collect::<Vec<_>>();
    // Turn 20 originally required 5s. The user's later ruling
    // (t20-reviewed-generation-and-purple) changed it to purple to Cathy and
    // "now considers purple workable", so either reviewed clue is accepted.
    assert!(
        actions[2] == five || actions[2] == purple_to_cathy,
        "{actions:?}"
    );
    assert_eq!(
        [actions[0], actions[1], actions[3], actions[4]],
        [
            purple,
            Action::Discard(CardId::new(9)),
            Action::Play(CardId::new(24)),
            Action::Play(CardId::new(17))
        ]
    );
}

#[test]
fn red_line_protects_the_five_before_the_next_play() {
    // User-reviewed p4v0s1 branch: green to Donald at 14, b4, g1,
    // discard y4. Red to Cathy at 18 must not let her p5 be discarded.
    let mut state = position(p4v0s1_before_turn18(), 15);
    for action in [
        Action::Play(CardId::new(11)),
        Action::Play(CardId::new(20)),
        Action::Discard(CardId::new(0)),
    ] {
        state.apply(action).unwrap();
    }
    let red = Action::Clue {
        target: CATHY,
        clue: Clue::Suit(Suit::Red),
    };
    let (_, projection) = crate::h_group::symbolic_line::project_h_group_projection(
        &state.view_for(state.current_player()).unwrap(),
        HGroupProfile::Max,
        red,
        5,
        &crate::AnalysisControl::default(),
    )
    .unwrap();
    assert_eq!(
        projection
            .steps
            .iter()
            .map(|step| step.projected.action)
            .collect::<Vec<_>>(),
        vec![
            red,
            Action::Discard(CardId::new(9)),
            Action::Clue {
                target: CATHY,
                clue: Clue::Rank(Rank::Five)
            },
            Action::Play(CardId::new(24)),
            Action::Play(CardId::new(17)),
        ],
    );
}

#[test]
fn play_is_not_penalized_for_a_longer_discard_forecast() {
    // Human-reviewed p4v0s1 turn 12: play the promised y2. Both lines
    // eventually reach Donald's unknown chop; the longer line is not more
    // dangerous merely because its forecast sees more intervening turns.
    let state = position(p4v0s1_before_turn18(), 12);
    let analysis = crate::analyze_position(
        &state.view_for(state.current_player()).unwrap(),
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    assert_eq!(
        analysis.planner.best_action,
        Action::Play(CardId::new(15)),
        "{:#?}",
        analysis.planner.comparisons
    );
}

#[test]
fn blank_draw_does_not_enable_an_unsafe_double_bluff() {
    // Reviewed p4v0s1 turn 7 counterfactual. Unknown draws must not add
    // purple touches; Cathy cannot bluff Donald's unplayable finesse card.
    let state = position(p4v0s1_before_turn18(), 7);
    let view = state.view_for(CATHY).unwrap();
    let (outcome, evidence) = crate::h_group::symbolic_line::project_h_group_projection(
        &view,
        HGroupProfile::Max,
        Action::Play(CardId::new(8)),
        12,
        &crate::AnalysisControl::default(),
    )
    .unwrap();
    assert_eq!(evidence.clue_branches, []);
    assert_eq!(outcome.strikes, 0);
    assert!(
        evidence
            .steps
            .iter()
            .all(|step| match step.projected.action {
                Action::Play(card) | Action::Discard(card) =>
                    view.hands.iter().flatten().any(|known| known.id == card),
                Action::Clue { .. } => true,
            }),
        "a future draw cannot be credited as a known physical card"
    );
    let mut public = view.clone();
    // Execute the reviewed visible prefix, without drawing actual deck cards.
    for action in [
        Action::Play(CardId::new(8)),
        Action::Clue {
            target: BOB,
            clue: Clue::Suit(Suit::Blue),
        },
        Action::Clue {
            target: DONALD,
            clue: Clue::Suit(Suit::Yellow),
        },
        Action::Play(CardId::new(6)),
    ] {
        let (d, r) =
            crate::h_group::perspective::PerspectiveProjector::new(&public, HGroupProfile::Max)
                .project(public.current_player, PerspectiveDepth::NestedRecipients)
                .unwrap();
        let notes = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
        public = crate::h_group::symbolic_line::apply_symbolic_action(
            &public,
            &d,
            &notes,
            public.current_player,
            action,
        )
        .unwrap()
        .0;
    }
    let d = LogicalDeductions::new(public).unwrap();
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    assert!(
        !candidates.iter().any(|candidate| candidate.action
            == Action::Clue {
                target: BOB,
                clue: Clue::Suit(Suit::Purple),
            }),
        "{candidates:#?}"
    );
}

#[test]
fn four_charm_does_not_secure_visibly_false_connectors() {
    // Reviewed p4v0s1 opening comparison: the 4 Charm saves g4 and b4.
    // Recipient connector assumptions that disagree with Alice's visible
    // cards cannot count as additional saved cards or protected BDR.
    let state = position(p4v0s1_before_turn18(), 1);
    let view = state.view_for(ALICE).unwrap();
    let (outcome, _) = crate::h_group::symbolic_line::project_h_group_projection(
        &view,
        HGroupProfile::Max,
        Action::Clue {
            target: CATHY,
            clue: Clue::Rank(Rank::Four),
        },
        2,
        &crate::AnalysisControl::default(),
    )
    .unwrap();
    let value = outcome.position_value.unwrap();
    assert_eq!(value.secured_future_plays, 2, "{value:#?}");
    // The played b1 also counts as protected; fictitious connectors do not.
    assert_eq!(value.protected_bottom_deck_risks, 3, "{value:#?}");
}

#[test]
fn burn_preserves_the_final_playing_clock() {
    // p4v0s1 turn 48: y5, g4 and g5 are known; all needed cards are held.
    // https://hanabi.github.io/level-8/#burning-end-game-stalling
    let state = position(p4v0s1_before_turn18(), 48);
    let view = state.view_for(state.current_player()).unwrap();
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    assert!(
        matches!(analysis.planner.best_action, Action::Clue { .. }),
        "{:#?}",
        analysis.planner
    );
    let selected = analysis
        .planner
        .root_actions
        .iter()
        .find(|candidate| candidate.action == analysis.planner.best_action)
        .unwrap();
    assert!(
        selected.immediately_playable_touched > 0,
        "Level 8 prefers re-cluing an already playable card over a delayed promise"
    );
}

#[test]
fn fully_clued_endgame_clues_are_all_burns() {
    // Human-reviewed p4v0s1 turn 48: even a new collateral touch cannot
    // communicate another needed play after every remaining play is clued.
    let state = position(p4v0s1_before_turn11(), 48);
    let view = state.view_for(state.current_player()).unwrap();
    let clues = view
        .legal_actions()
        .into_iter()
        .filter(|a| matches!(a, Action::Clue { .. }))
        .count();
    let d = LogicalDeductions::new(view).unwrap();
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    assert_eq!(candidates.len(), clues);
    assert!(
        candidates
            .iter()
            .all(|candidate| candidate.move_kind() == Some(HGroupMoveKind::Burn))
    );
    for candidate in candidates {
        let mut after = state.clone();
        after.apply(candidate.action).unwrap();
        for observer in 0..4 {
            let d = deductions_for(&after, PlayerId::new(observer));
            let inferred = infer_h_group(&d, HGroupProfile::Max);
            assert!(
                inferred
                    .signals
                    .iter()
                    .any(|signal| signal.turn == 47 && signal.kind == HGroupMoveKind::Burn),
                "observer {observer}, {:?}: cards {:?}; current signals {:?}",
                candidate.action,
                inferred.cards,
                inferred
                    .signals
                    .iter()
                    .filter(|signal| signal.turn == 47)
                    .collect::<Vec<_>>()
            );
            assert!(
                !inferred
                    .signals
                    .iter()
                    .any(|signal| signal.turn == 47 && signal.kind != HGroupMoveKind::Burn),
                "{:?}: {:?}",
                candidate.action,
                inferred.signals
            );
        }
    }
}

#[test]
fn clues_the_last_missing_connector_before_surplus_discard() {
    // Reviewed p4v0s1 turn 46: g3/g4 are visible; Bob knows his own g5.
    // Seven tokens already fund the remaining clues. No draw is required.
    let state = position(p4v0s1_before_turn11(), 46);
    let source = state.view_for(state.current_player()).unwrap();
    let analysis = crate::analyze_position(
        &source,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    assert_eq!(
        analysis.planner.best_action,
        Action::Clue {
            target: CATHY,
            clue: Clue::Rank(Rank::Three)
        }
    );
}

#[test]
fn bluffs_through_the_givers_known_green_four() {
    // p4v0s1 turn 35: green to Bob goes through Cathy's already-known g4.
    // https://hanabi.github.io/level-11/#bluffs-through-already-clued-cards
    let state = position(p4v0s1_before_turn11(), 35);
    let d = actor_deductions(&state);
    let green = Action::Clue {
        target: BOB,
        clue: Clue::Suit(Suit::Green),
    };
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let own = infer_h_group(&d, HGroupProfile::Max);
    assert!(crate::h_group::interpretation::bluff_focus_is_one_away(
        d.view(),
        Card::new(Suit::Green, Rank::Five),
        &own.gotten(),
        &own.cards
    ));
    assert!(
        candidates.iter().any(|c| c.action == green),
        "cards={:?} gotten={:?} candidates={candidates:#?}",
        infer_h_group(&d, HGroupProfile::Max).cards,
        infer_h_group(&d, HGroupProfile::Max).gotten()
    );
    let (line, evidence) = crate::h_group::symbolic_line::project_h_group_projection(
        d.view(),
        HGroupProfile::Max,
        green,
        4,
        &crate::AnalysisControl::default(),
    )
    .unwrap();
    let after = position(p4v0s1_before_turn11(), 37);
    let bob = deductions_for(&after, BOB);
    let bob = infer_h_group(&bob, HGroupProfile::Max);
    assert_eq!(
        bob.cards
            .iter()
            .find(|card| card.card == CardId::new(19))
            .unwrap()
            .identities,
        IdentitySet::singleton(Card::new(Suit::Green, Rank::Five))
    );
    assert!(!bob.playable_now.contains(&CardId::new(19)));
    assert_eq!(
        crate::analyze_position(
            d.view(),
            crate::SupportedConvention::HGroup(HGroupProfile::Max),
            crate::PlannerConfig::default()
        )
        .unwrap()
        .planner
        .best_action,
        green,
        "the same r5 play additionally protects Bob's critical g5"
    );
    assert_eq!(line.strikes, 0, "{evidence:#?}");
    assert_eq!(
        evidence.steps.get(1).map(|step| step.projected.action),
        Some(Action::Play(CardId::new(33))),
        "{evidence:#?}"
    );
}

/// Human-reviewed p4v0s1 turn 22: Cathy's available clued r2 does not
/// prevent a rank-4 Bluff on her newest g2, saving Alice's y4.
/// <https://hanabi.github.io/level-11/#the-bluff>
#[test]
fn bluff_interrupts_an_ordinary_clued_play() {
    let fixture = p4v0s1_before_turn11();
    let state = position(fixture, 22);
    let d = actor_deductions(&state);
    let action = Action::Clue {
        target: ALICE,
        clue: Clue::Rank(Rank::Four),
    };
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let replay = replay_h_group(&d, HGroupProfile::Max);
    // Donald's already-promised p3 is a truthful connector, not a reason
    // to Bluff a second copy out of Cathy.
    assert!(crate::h_group::bluff::bluff_connector_is_promised(
        d.view(),
        &replay.hands,
        &replay.cards.already_playing,
        &replay.pending_connections,
        Card::new(Suit::Purple, Rank::Three),
        None,
    ));
    let candidate = candidates
        .iter()
        .find(|c| c.action == action)
        .expect("rank 4 is admitted even though Cathy has a clued play");
    assert_eq!(candidate.move_kind(), Some(HGroupMoveKind::Bluff));
    assert!(candidate.expiring_multi_card_opportunity());
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    assert!(crate::h_group::decision::can_park_surplus_five(
        d.view(),
        &inferred
    ));
    let mut unfunded = d.view().clone();
    unfunded.clue_tokens = 0;
    assert!(!crate::h_group::decision::can_park_surplus_five(
        &unfunded, &inferred
    ));
    let convention = analyze_h_group_convention(&d, HGroupProfile::Max);
    assert!(
        convention.forced_action.is_none(),
        "an ordinary b5 play is not mandatory"
    );
    let analysis = crate::analyze_position(
        d.view(),
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    assert_eq!(
        analysis.planner.best_action, action,
        "the reviewed 2-for-1 expires after Cathy's draw; b5 and its unneeded refund can wait"
    );
    for expected in [action, Action::Play(CardId::new(17))] {
        let root = analysis
            .planner
            .root_actions
            .iter()
            .find(|root| root.action == expected)
            .expect("both the Bluff and the ordinary play must reach root search");
        assert_ne!(root.projection.steps, []);
    }
    let (line, evidence) = crate::h_group::symbolic_line::project_h_group_projection(
        d.view(),
        HGroupProfile::Max,
        action,
        32,
        &crate::AnalysisControl::default(),
    )
    .unwrap();
    assert_eq!(line.strikes, 0);
    assert_eq!(
        evidence
            .steps
            .iter()
            .take(2)
            .map(|step| step.projected.action)
            .collect::<Vec<_>>(),
        vec![action, Action::Play(CardId::new(25))]
    );
    let after = position(fixture, 23);
    let cathy = deductions_for(&after, CATHY);
    assert_eq!(
        select_h_group_action(&cathy, HGroupProfile::Max),
        Some(Action::Play(CardId::new(25)))
    );
    let resolved = position(fixture, 24);
    let alice = deductions_for(&resolved, ALICE);
    let inferred = infer_h_group(&alice, HGroupProfile::Max);
    assert_eq!(
        inferred
            .cards
            .iter()
            .find(|note| note.card == CardId::new(2))
            .unwrap()
            .identities,
        IdentitySet::singleton(Card::new(Suit::Yellow, Rank::Four))
    );
}

#[test]
fn demonstrated_bluff_eliminates_older_good_touch_duplicates() {
    // p4v0s1 turn 24, after the reviewed g2 Bluff: Cathy's saved 2
    // cannot duplicate it. This is Good Touch, not physical card counting.
    let resolved = position(p4v0s1_before_turn11(), 24);
    let cathy = deductions_for(&resolved, CATHY);
    let inferred = infer_h_group(&cathy, HGroupProfile::Max);
    assert_eq!(
        inferred
            .cards
            .iter()
            .find(|note| note.card == CardId::new(18))
            .unwrap()
            .identities,
        IdentitySet::singleton(Card::new(Suit::Red, Rank::Two))
    );
    assert!(inferred.playable_now.contains(&CardId::new(18)));
}

/// Human-reviewed p4v0s1 turn 14: purple to Alice initiates the two
/// immediate blind plays (Cathy's g1, Donald's r1), not a 5 Color Ejection.
/// <https://hanabi.github.io/level-15/#the-double-bluff>
#[test]
fn purple_double_bluff_is_admitted() {
    let fixture = p4v0s1_before_turn11();
    let state = position(fixture, 14);
    let view = state.view_for(state.current_player()).unwrap();
    let deductions = LogicalDeductions::new(view.clone()).unwrap();
    let action = Action::Clue {
        target: ALICE,
        clue: Clue::Suit(Suit::Purple),
    };
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    for turn in 14..=16 {
        let after = fixture.state_at_turn(turn).unwrap();
        for player in 0..4 {
            let d = deductions_for(&after, PlayerId::new(player));
            let inferred = infer_h_group(&d, HGroupProfile::Max);
            if turn == 14 && player == 2 {
                assert!(
                    inferred.playable_now.contains(&CardId::new(20)),
                    "{inferred:#?}"
                );
                assert!(
                    !inferred
                        .signals
                        .iter()
                        .any(|s| s.turn == 13 && s.kind == HGroupMoveKind::FiveColorEjection)
                );
            }
            if turn == 15 && player == 3 {
                assert!(
                    inferred.playable_now.contains(&CardId::new(21)),
                    "{inferred:#?}"
                );
            }
            if turn == 16 && player == 0 {
                assert_eq!(
                    inferred
                        .cards
                        .iter()
                        .find(|note| note.card == CardId::new(22))
                        .unwrap()
                        .identities,
                    IdentitySet::singleton(Card::new(Suit::Purple, Rank::Five)),
                    "{inferred:#?}"
                );
            }
        }
    }
    let candidate = candidates
        .iter()
        .find(|candidate| candidate.action == action)
        .expect("the Double Bluff is admitted");
    let outcome =
        crate::h_group::clue_outcome::scheduled_clue_outcome(&view, HGroupProfile::Max, candidate)
            .unwrap();
    assert_eq!(outcome.convention_action_count, Some(3));
    assert_eq!(outcome.convention_connection_steps, Some(2));
    // Human-reviewed comparison: r2 is not facing a discard deadline;
    // Cathy already has a play and Alice/Bob can arrange red afterwards.
    // The automatic release of Donald's clued r3 is not a third card
    // obtained by the red clue.
    let red = candidates
        .iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: CATHY,
                    clue: Clue::Suit(Suit::Red),
                }
        })
        .unwrap();
    let red_outcome =
        crate::h_group::clue_outcome::scheduled_clue_outcome(&view, HGroupProfile::Max, red)
            .unwrap();
    assert_eq!(red_outcome.clue_efficiency, 2);
    assert_eq!(outcome.clue_efficiency, 3);
    assert!(candidate.value.total() > red.value.total());
    let (line, evidence) = crate::h_group::symbolic_line::project_h_group_projection(
        &view,
        HGroupProfile::Max,
        action,
        32,
        &crate::AnalysisControl::default(),
    )
    .unwrap();
    assert!(line.actions >= 3);
    assert!(line.score_gain >= 2);
    assert_eq!(line.strikes, 0);
    assert_eq!(
        evidence
            .steps
            .iter()
            .take(3)
            .map(|step| step.projected.action)
            .collect::<Vec<_>>(),
        vec![
            action,
            Action::Play(CardId::new(20)),
            Action::Play(CardId::new(21))
        ]
    );
}

/// Same reviewed demonstration, retaining the information hidden from each
/// source observer rather than exporting Alice's perfect-information note.
#[test]
fn double_bluff_keeps_observer_relative_focus_domains() {
    let state = position(p4v0s1_before_turn11(), 17);
    for (player, ranks) in [
        (0, vec![Rank::Five]),
        (1, vec![Rank::Four, Rank::Five]),
        (2, vec![Rank::Five]),
        (3, vec![Rank::Three, Rank::Four, Rank::Five]),
    ] {
        let source = state.view_for(PlayerId::new(player)).unwrap();
        let (d, r) = PerspectiveProjector::new(&source, HGroupProfile::Max)
            .project(ALICE, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let inferred = infer_h_group_from_replay(&d, r.clone(), HGroupProfile::Max);
        let expected = ranks.into_iter().fold(IdentitySet::default(), |set, rank| {
            set.union(IdentitySet::singleton(Card::new(Suit::Purple, rank)))
        });
        assert_eq!(
            inferred
                .cards
                .iter()
                .find(|note| note.card == CardId::new(22))
                .unwrap()
                .identities,
            expected,
            "source={player}; {inferred:#?}"
        );
        assert!(
            !r.pending_connections
                .iter()
                .any(|connection| connection.focus == CardId::new(22)),
            "no third blind play is owed"
        );
    }
}

/// Reviewed fixture opening, alternative clue: a blank in Alice's hand is
/// not evidence that Bob lacks a visible external b3 connector. This tests
/// projection uncertainty, not the optimality of an invented continuation.
#[test]
fn opening_charm_projection_excludes_the_clue_givers_hand() {
    let state = position(p4v0s1_before_turn18(), 1);
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view.clone()).unwrap();
    let action = Action::Clue {
        target: CATHY,
        clue: Clue::Rank(Rank::Four),
    };
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    assert_eq!(
        candidates
            .iter()
            .find(|c| c.action == action)
            .unwrap()
            .move_kind(),
        Some(HGroupMoveKind::Charm)
    );
    let outcome =
        crate::h_group::symbolic_line::project_h_group_line(&view, HGroupProfile::Max, action, 32);
    // The giver cannot intend a connection through their own hidden cards.
    // The Charm's b1 is therefore a supported play, not an unknown branch.
    assert!(outcome.actions >= 2);
    assert!(outcome.score_gain >= 1);
    let mut after = state.clone();
    after.apply(action).unwrap();
    let bob = deductions_for(&after, BOB);
    assert!(
        infer_h_group(&bob, HGroupProfile::Max)
            .signals
            .iter()
            .any(|s| s.kind == HGroupMoveKind::Charm)
    );
}

#[test]
fn move_one_prefers_protecting_bottom_deck_risk() {
    let fixture = p4v0s1_before_turn18();
    let state = position(fixture, 1);
    let deductions = actor_deductions(&state);
    let rank_three = Action::Clue {
        target: DONALD,
        clue: Clue::Rank(Rank::Three),
    };
    let purple = Action::Clue {
        target: DONALD,
        clue: Clue::Suit(Suit::Purple),
    };
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let score = |action| {
        candidates
            .iter()
            .find(|candidate| candidate.action == action)
            .expect("candidate is convention-valid")
            .score()
    };

    assert!(
        score(rank_three) > score(purple),
        "rank 3 protects the one-visible-copy red 3; both purple 4s are visible and trivially saveable: {candidates:#?}",
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(rank_three),
    );
}

#[test]
fn move_four_recognizes_the_visible_blue_continuation() {
    let fixture = p4v0s1_before_turn18();
    let state = position(fixture, 4);
    let view = state
        .view_for(state.current_player())
        .expect("Donald has a view");
    let deductions = LogicalDeductions::new(view).expect("position is logical");
    let clue = Clue::Rank(Rank::Four);
    let action = Action::Clue {
        target: CATHY,
        clue,
    };
    let touched = deductions.view().hands[2]
        .iter()
        .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
        .map(|card| card.id)
        .collect::<Vec<_>>();
    let signals = prospective_team_clue_signal_kinds(
        deductions.view(),
        HGroupProfile::Max,
        CATHY,
        clue,
        &touched,
    );
    let primary = prospective_clue_primary_interpretation(
        deductions.view(),
        HGroupProfile::Max,
        CATHY,
        clue,
        &touched,
    );
    let hazard = prospective_clue_hazard(
        deductions.view(),
        HGroupProfile::Max,
        CATHY,
        CardId::new(11),
        clue,
        &touched,
        false,
    );
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);

    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.action == action),
        "blue 1 and blue 2 are already scheduled in Bob's hand, so Alice's visible blue 3 connects Cathy's blue 4: signals={signals:?}; primary={primary:#?}; hazard={hazard:#?}; replay={:#?}; inferences={:#?}; candidates={candidates:#?}",
        replay_h_group(&deductions, HGroupProfile::Max),
        infer_h_group(&deductions, HGroupProfile::Max),
    );
}

#[test]
fn move_five_keeps_the_existing_prompt_ahead_of_a_four_charm() {
    let fixture = p4v0s1_before_turn18();
    let state = position(fixture, 5);
    let deductions = actor_deductions(&state);
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);

    assert!(
        !replay
            .signals
            .iter()
            .any(|signal| { signal.turn == 3 && signal.kind == HGroupMoveKind::Charm }),
        "the already-clued blue 2 is a Prompt in the layered blue-4 line, so the clue is not a 4 Charm: {replay:#?}",
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Clue {
            target: CATHY,
            clue: Clue::Suit(Suit::Yellow),
        }),
        "Alice must continue with the fixture's yellow clue; candidates={candidates:#?}",
    );
}

#[test]
fn move_eleven_rejects_an_unconnected_yellow_four() {
    let fixture = p4v0s1_before_turn18();
    let state = position(fixture, 11);
    let deductions = actor_deductions(&state);
    let target = ALICE;
    let clue = Clue::Rank(Rank::Four);
    let action = Action::Clue { target, clue };
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);

    assert!(
        !candidates
            .iter()
            .any(|candidate| candidate.action == action),
        "connections belonging to hypothetical red/green/purple 4s cannot justify Cathy's visibly yellow-4 focus: {candidates:#?}",
    );
}

#[test]
fn move_eleven_permits_discarding() {
    let fixture = p4v0s1_before_turn18();
    let state = position(fixture, 11);
    let deductions = actor_deductions(&state);
    // PTD is permission, not a requirement to outrank every newly implemented
    // clue in the greedy rollout policy. The full replay checks move selection.
    assert!(
        ordered_h_group_actions(&deductions, HGroupProfile::Max)
            .contains(&Action::Discard(CardId::new(9))),
        "Cathy may discard instead of giving the otherwise-mandatory 5 Stall to Bob",
    );
}

#[test]
fn projected_purple_retains_critical_save_alternative() {
    // Reviewed p4v0s1 turn-11 Stall hypothetical: after y2, b3, and
    // Bob's p4 discard, Cathy's purple clue must retain the critical p4
    // alternative, not force Donald to play it as p2. Future draws stay blank.
    let state = position(p4v0s1_before_turn18(), 11);
    let mut view = state.view_for(state.current_player()).unwrap();
    for action in [
        Action::Clue {
            target: BOB,
            clue: Clue::Rank(Rank::Five),
        },
        Action::Play(CardId::new(15)),
        Action::Play(CardId::new(3)),
        Action::Discard(CardId::new(5)),
    ] {
        let (d, r) = PerspectiveProjector::new(&view, HGroupProfile::Max)
            .project(view.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
        view = crate::h_group::symbolic_line::apply_symbolic_action(
            &view,
            &d,
            &inferred,
            view.current_player,
            action,
        )
        .unwrap()
        .0;
    }
    let (d, r) = PerspectiveProjector::new(&view, HGroupProfile::Max)
        .project(view.current_player, PerspectiveDepth::NestedRecipients)
        .unwrap();
    let purple = Action::Clue {
        target: DONALD,
        clue: Clue::Suit(Suit::Purple),
    };
    let admitted = h_group_clue_candidates(&d, HGroupProfile::Max)
        .iter()
        .any(|c| c.action == purple);
    assert_eq!(
        crate::h_group::symbolic_line::choose_follow_up(
            d.view(),
            &d,
            HGroupProfile::Max,
            &crate::AnalysisControl::default(),
            &[],
        )
        .unwrap(),
        Some(purple)
    );
    let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
    let after = crate::h_group::symbolic_line::apply_symbolic_action(
        &view,
        &d,
        &inferred,
        view.current_player,
        purple,
    )
    .unwrap()
    .0;
    let (d, r) = PerspectiveProjector::new(&after, HGroupProfile::Max)
        .project(after.current_player, PerspectiveDepth::NestedRecipients)
        .unwrap();
    let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
    let focus = inferred
        .cards
        .iter()
        .find(|card| card.card == CardId::new(12))
        .unwrap();
    assert_eq!(
        focus.identities,
        IdentitySet::singleton(Card::new(Suit::Purple, Rank::Two))
            .union(IdentitySet::singleton(Card::new(Suit::Purple, Rank::Four)))
    );
    assert!(focus.saved);
    assert!(!inferred.playable_now.contains(&CardId::new(12)));
    assert!(admitted);
    // A selected unknown discard is not a convention-forced action. In
    // particular, this hypothetical does not establish inevitable BDR.
    assert_eq!(d.view().clue_tokens, 1);
    assert_eq!(
        crate::SupportedConvention::HGroup(HGroupProfile::Max)
            .analyze(&d)
            .forced_action,
        None
    );
}

#[test]
fn turn_twenty_one_purple_bluffs_bobs_green_two() {
    // User-reviewed current p4v0s1 turns 21–22: purple to Donald gets Bob's
    // g2 through Donald's already-clued p3. The fictitious p2 connection
    // need not be truthful: Bob immediately demonstrates the Bluff.
    // https://hanabi.github.io/level-11/#bluffs-through-already-clued-cards
    let replay = p4v0s1_before_turn19();
    let state = position(replay, 21);
    let view = state.view_for(state.current_player()).unwrap();
    assert!(view.hands[0].iter().all(|card| card.identity.is_none()));
    let action = Action::Clue {
        target: DONALD,
        clue: Clue::Suit(Suit::Purple),
    };
    for (rank, admits_bluff) in [(Rank::Two, true), (Rank::Three, false)] {
        let mut branch = view.clone();
        branch.hands[1]
            .iter_mut()
            .find(|card| card.id == CardId::new(25))
            .unwrap()
            .identity = Some(Card::new(Suit::Green, rank));
        let d = LogicalDeductions::new(branch).unwrap();
        let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
        assert_eq!(
            candidates.iter().any(|candidate| {
                candidate.action == action && candidate.move_kind() == Some(HGroupMoveKind::Bluff)
            }),
            admits_bluff,
            "{rank:?}: {candidates:?}"
        );
    }
    let (line, evidence) = crate::h_group::symbolic_line::project_h_group_projection(
        &view,
        HGroupProfile::Max,
        action,
        2,
        &crate::AnalysisControl::default(),
    )
    .unwrap();
    assert_eq!(
        evidence.steps.get(1).map(|step| step.projected.action),
        Some(Action::Play(CardId::new(25)))
    );
    assert_eq!(line.strikes, 0);
}

fn reviewed_turn_twenty_seven_projection() -> (LogicalDeductions, crate::h_group::model::HGroupState)
{
    // User-reviewed branch of the pre-#19-revision p4v0s1: Bob discards p4 at turn26.
    // The reveal is a conditional outcome; his replacement draw stays unknown.
    let fixture = p4v0s1_before_turn19();
    let state = position(fixture, 26);
    let source = state.view_for(state.current_player()).unwrap();
    let after = crate::h_group::perspective::ProspectiveTransition::discard(
        &source,
        BOB,
        CardId::new(5),
        Card::new(Suit::Purple, Rank::Four),
    );
    PerspectiveProjector::new(&after, HGroupProfile::Max)
        .project(CATHY, PerspectiveDepth::NestedRecipients)
        .unwrap()
}

#[test]
fn reviewed_turn_twenty_seven_counts_givers_known_duplicate() {
    let (d, r) = reviewed_turn_twenty_seven_projection();
    let notes = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
    let own = notes
        .cards
        .iter()
        .find(|c| c.card == CardId::new(18))
        .unwrap();
    assert_eq!(
        own.identities,
        IdentitySet::singleton(Card::new(Suit::Red, Rank::Two))
    );
    let action = Action::Clue {
        target: ALICE,
        clue: Clue::Rank(Rank::One),
    };
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let candidate = candidates.iter().find(|c| c.action == action).unwrap();
    assert_eq!(
        candidate.checks().minimum_clue_value.new_cards,
        1,
        "Alice's p2 is new, but Donald's duplicate r2 is not"
    );

    // Remove only Cathy's pre-clue identity knowledge in the causal input.
    // The actual hidden face must not rescue duplicate accounting.
    let team = crate::h_group::prospective::compiled_baseline_team(d.view(), HGroupProfile::Max);
    let mut baselines = (0..4)
        .map(|p| {
            crate::h_group::line_state::projected_line_state(
                d.view(),
                &team.projection(PlayerId::new(p)).unwrap(),
            )
        })
        .collect::<Vec<_>>();
    let touched = d.view().hands[0]
        .iter()
        .filter(|c| c.identity.is_some_and(|id| id.rank == Rank::One))
        .map(|c| c.id)
        .collect::<Vec<_>>();
    let compiled = crate::h_group::prospective::compiled_prospective_clue(
        d.view(),
        HGroupProfile::Max,
        ALICE,
        Clue::Rank(Rank::One),
        &touched,
    )
    .unwrap();
    for (knows, expected) in [(true, 1), (false, 2)] {
        let mut prior = notes.clone();
        if !knows {
            prior
                .cards
                .iter_mut()
                .find(|c| c.card == CardId::new(18))
                .unwrap()
                .identities = d.possible_identities(CardId::new(18)).unwrap();
        }
        baselines[2].epistemic =
            crate::h_group::epistemic::EpistemicState::from_analysis(&d, &prior);
        assert_eq!(
            baselines[2]
                .epistemic
                .belief(CardId::new(18))
                .unwrap()
                .known_identity()
                .is_some(),
            knows
        );
        let outcome = crate::h_group::clue_outcome::compile_uncached(
            d.view(),
            HGroupProfile::Max,
            &compiled,
            &baselines,
            Some(HGroupMoveKind::UnnecessaryIgnition),
        )
        .unwrap();
        assert_eq!(outcome.clue_efficiency, expected);
    }
}

#[test]
fn reviewed_green_bluff_requires_minimum_clue_value() {
    // User-reviewed p4v0s1 turn 33 in the turn-28 purple-to-Alice line:
    // g4 is already clued and Bob's p3 duplicates Donald's secured p3.
    let fixture = p4v0s1_before_turn27();
    for (turn, target, clue, admitted) in [
        (32, CATHY, Clue::Suit(Suit::Green), false),
        // Filling in r4's rank obtains no new card either.
        (32, CATHY, Clue::Rank(Rank::Four), false),
        (18, ALICE, Clue::Rank(Rank::Four), true),
        (20, DONALD, Clue::Suit(Suit::Purple), true),
    ] {
        let state = fixture.state_at_turn(turn).unwrap();
        let mut view = state.view_for(state.current_player()).unwrap();
        // Model the turn-28 forecast without leaking its subsequent draws.
        if turn == 32 {
            for card in view.hands.iter_mut().flatten() {
                if card.id.index() >= 32 {
                    card.identity = None;
                }
            }
            for entry in &mut view.history {
                if let ObservedEvent::Drew { card, identity, .. } = &mut entry.event
                    && card.index() >= 32
                {
                    *identity = None;
                }
            }
        }
        if turn == 32 {
            let p3 = Card::new(Suit::Purple, Rank::Three);
            // A known secured duplicate removes value; an unknown identity
            // cannot. Repeating the same secured card never adds value.
            for (known, expected) in [(Some(p3), 0), (None, 1)] {
                assert_eq!(
                    crate::h_group::admission::minimum_clue_value(
                        &view,
                        &[
                            (CardId::new(14), known),
                            (CardId::new(10), Some(Card::new(Suit::Green, Rank::Four)))
                        ],
                        [CardId::new(10), CardId::new(30)],
                    ),
                    expected
                );
            }
        }
        let d = LogicalDeductions::new(view).unwrap();
        let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
        let candidate = candidates
            .iter()
            .find(|c| c.action == Action::Clue { target, clue });
        assert_eq!(
            candidate.is_some(),
            admitted,
            "turn {}: {candidate:?}",
            turn + 1
        );
        if admitted {
            assert_eq!(candidate.unwrap().move_kind(), Some(HGroupMoveKind::Bluff));
        }
    }
}

#[test]
fn reviewed_turn_thirty_known_trash_prevents_false_anxiety() {
    // User's 2026-09-25 continuation: Bob purple -> Cathy, then Cathy
    // discards her known r2. Cluing the last unclued card does not lock
    // a hand with known trash. Future draws are not needed for this proof.
    let fixture = p4v0s1_before_turn26_purple();
    let state = position(fixture, 30);
    for hide_draws in [false, true] {
        let mut view = state.view_for(BOB).unwrap();
        if hide_draws {
            for card in view.hands.iter_mut().flatten() {
                if card.id.index() >= 30 {
                    card.identity = None;
                }
            }
            for entry in &mut view.history {
                if let ObservedEvent::Drew { card, identity, .. } = &mut entry.event
                    && card.index() >= 30
                {
                    *identity = None;
                }
            }
        }
        let d = LogicalDeductions::new(view.clone()).unwrap();
        let action = Action::Clue {
            target: CATHY,
            clue: Clue::Suit(Suit::Purple),
        };
        assert!(
            h_group_clue_candidates(&d, HGroupProfile::Max)
                .iter()
                .any(|candidate| candidate.action == action),
            "known trash permits the reviewed purple clue; hidden draws: {hide_draws}"
        );
        let after = crate::h_group::perspective::ProspectiveTransition::clue_by(
            &view,
            BOB,
            CATHY,
            Clue::Suit(Suit::Purple),
            &[CardId::new(22)],
        );
        let (recipient, replay) = PerspectiveProjector::new(&after, HGroupProfile::Max)
            .project(CATHY, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let inferred = crate::h_group::decision::infer_h_group_from_replay(
            &recipient,
            replay,
            HGroupProfile::Max,
        );
        assert_eq!(
            crate::h_group::decision::convention_known_trash_discard(recipient.view(), &inferred),
            Some(CardId::new(18))
        );
        assert_eq!(
            select_h_group_action(&recipient, HGroupProfile::Max),
            Some(Action::Discard(CardId::new(18)))
        );
    }
}

#[test]
fn reviewed_purple_play_with_known_duplicate_collateral() {
    // p4v0s1 live turn 30: user confirms purple to Cathy is the normal
    // Play Clue after Alice plays p2, despite touching Cathy's duplicate p3.
    let fixture = p4v0s1_before_turn19();
    let state = position(fixture, 30);
    let root = position(fixture, 29).view_for(ALICE).unwrap();
    let after_play = ProspectiveTransition::successful_play(
        &root,
        ALICE,
        CardId::new(24),
        Card::new(Suit::Purple, Rank::Two),
    );
    let (projected, _) = PerspectiveProjector::new(&after_play, HGroupProfile::Max)
        .project(BOB, PerspectiveDepth::NestedRecipients)
        .unwrap();
    for view in [state.view_for(BOB).unwrap(), projected.view().clone()] {
        let clue = Clue::Suit(Suit::Purple);
        let compiled = crate::h_group::prospective::compiled_prospective_clue(
            &view,
            HGroupProfile::Max,
            CATHY,
            clue,
            &[CardId::new(22), CardId::new(30)],
        )
        .unwrap();
        let d = LogicalDeductions::new(view).unwrap();
        let replay = replay_h_group(&d, HGroupProfile::Max);
        assert!(
            compiled
                .projection(CATHY)
                .unwrap()
                .knows_trash(CardId::new(30), &replay.promptable())
        );
        let recipient = compiled.projection(CATHY).unwrap();
        let collateral = recipient
            .inferred
            .cards
            .iter()
            .find(|c| c.card == CardId::new(30))
            .unwrap();
        assert!(
            collateral
                .identities
                .contains(Card::new(Suit::Purple, Rank::Three)),
            "{collateral:?}"
        );
        // No duplicate evidence means useful purple identities are not trash.
        assert!(!recipient.knows_trash(CardId::new(30), &CardSet::default()));
        assert!(!recipient.knows_trash(CardId::new(22), &replay.promptable()));
        assert_eq!(
            select_h_group_action(&recipient.deductions, HGroupProfile::Max),
            Some(Action::Discard(CardId::new(30)))
        );
        let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
        let candidate = candidates
            .iter()
            .find(|c| {
                c.action
                    == Action::Clue {
                        target: CATHY,
                        clue,
                    }
            })
            .expect("reviewed purple Play Clue must be admitted");
        assert_eq!(candidate.move_kind(), Some(HGroupMoveKind::PlayClue));
    }
}

#[test]
fn reviewed_purple_connectors_survive_their_public_plays() {
    // Current p4v0s1: reviewed normal purple Play Clue at30 relies on
    // Donald's established p3/p4. A hypothetical p3-first response must not
    // rewrite that old clue as an Ejection or turn his p4 into p1.
    let fixture = p4v0s1_before_turn19();
    let state = position(fixture, 29);
    let root = state.view_for(ALICE).unwrap();
    let after_play = ProspectiveTransition::successful_play(
        &root,
        ALICE,
        CardId::new(24),
        Card::new(Suit::Purple, Rank::Two),
    );
    let after_clue = ProspectiveTransition::clue_by(
        &after_play,
        BOB,
        CATHY,
        Clue::Suit(Suit::Purple),
        &[CardId::new(22), CardId::new(30)],
    );
    let after_discard = ProspectiveTransition::discard(
        &after_clue,
        CATHY,
        CardId::new(30),
        Card::new(Suit::Purple, Rank::Three),
    );
    for (played, identity) in [
        (13, Card::new(Suit::Red, Rank::Three)),
        (14, Card::new(Suit::Purple, Rank::Three)),
    ] {
        let after = ProspectiveTransition::successful_play(
            &after_discard,
            DONALD,
            CardId::new(played),
            identity,
        );
        let mut positions = vec![after_discard.clone(), after.clone()];
        positions.extend(
            [
                Card::new(Suit::Red, Rank::One),
                Card::new(Suit::Yellow, Rank::One),
                Card::new(Suit::Yellow, Rank::Two),
                Card::new(Suit::Green, Rank::One),
                Card::new(Suit::Green, Rank::Two),
                Card::new(Suit::Blue, Rank::One),
                Card::new(Suit::Blue, Rank::Three),
            ]
            .into_iter()
            .map(|reveal| ProspectiveTransition::discard(&after, ALICE, CardId::new(21), reveal)),
        );
        for position in &positions {
            let (d, replay) = PerspectiveProjector::new(position, HGroupProfile::Max)
                .project(DONALD, PerspectiveDepth::NestedRecipients)
                .unwrap();
            assert!(!replay.signals.iter().any(
                |signal| signal.turn == 29 && signal.kind == HGroupMoveKind::FiveColorEjection
            ));
            let missing = |view: &PlayerView| {
                crate::h_group::recognition::unassigned_finesse_ranks(
                    view,
                    BOB,
                    CATHY,
                    Card::new(Suit::Purple, Rank::Five),
                    [2, 2, 2, 5, 2],
                    &replay.promptable(),
                    29,
                )
            };
            assert_eq!(missing(d.view()), 1);
            // Remove the literal rank clue that establishes Donald's p3.
            // His hidden face and its later public play cannot replace it.
            let mut no_rank_evidence = d.view().clone();
            no_rank_evidence.history.retain(|entry| entry.turn != 0);
            assert_eq!(missing(&no_rank_evidence), 2);
            assert!(!replay.signals.iter().any(
                |signal| signal.turn == 15 && signal.kind == HGroupMoveKind::TimeTravelChopMove
            ));
            if position.turn >= 32 {
                let value = crate::h_group::frontier_value::evaluate(
                    &root,
                    position,
                    HGroupProfile::Max,
                    Action::Play(CardId::new(24)),
                )
                .unwrap();
                assert!(value.committed_future_plays >= 3, "{value:?}");
            }
            let inferred =
                crate::h_group::decision::infer_h_group_from_replay(&d, replay, HGroupProfile::Max);
            assert_eq!(
                inferred
                    .cards
                    .iter()
                    .find(|card| card.card == CardId::new(12))
                    .unwrap()
                    .identities,
                IdentitySet::singleton(Card::new(Suit::Purple, Rank::Four))
            );
        }
    }
}

#[test]
fn reviewed_known_purple_connector_is_not_a_new_prompt() {
    // Current p4v0s1 turn32: p3 was literally identified before Bob's
    // normal turn30 purple Play Clue. Level1: an already-known play is
    // not a new Prompt, so it must not exclude Donald's ordinary r3 play.
    let fixture = p4v0s1_before_turn19();
    for turn in [29, 31] {
        let state = fixture.state_at_turn(turn).unwrap();
        let d = deductions_for(&state, DONALD);
        let inferred = infer_h_group(&d, HGroupProfile::Max);
        assert!(inferred.playable_now.contains(&CardId::new(14)));
        assert_eq!(
            inferred
                .cards
                .iter()
                .find(|c| c.card == CardId::new(14))
                .unwrap()
                .identities,
            IdentitySet::singleton(Card::new(Suit::Purple, Rank::Three))
        );
        assert!(
            inferred.connection.is_none(),
            "turn {}: {:?}",
            turn + 1,
            inferred.connection
        );
    }
}

#[test]
fn reviewed_priority_requires_a_clued_teammate_successor() {
    // Current p4v0s1 turn32, Level25 Priority: r3 leads to Cathy's
    // clued r4; p3 leads to Donald's own p4. Bob's unclued p4 does not
    // promote p3 into the teammate category.
    let fixture = p4v0s1_before_turn19();
    let state = position(fixture, 32);
    let d = deductions_for(&state, DONALD);
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    let first = |view: &PlayerView| {
        crate::h_group::play_order::ordered_playable_cards(view, &inferred, HGroupProfile::Max)[0]
    };
    assert_eq!(first(d.view()), CardId::new(13));
    // Negative control: without visible evidence for the teammate's red4,
    // Donald's known own p4 gives purple3 Priority. No hidden face is used.
    let mut hidden_successor = d.view().clone();
    hidden_successor.hands[2]
        .iter_mut()
        .find(|c| c.id == CardId::new(28))
        .unwrap()
        .identity = None;
    assert_eq!(first(&hidden_successor), CardId::new(14));
}

#[test]
fn reviewed_lighter_hand_can_delegate_a_save_with_one_known_play() {
    // Current p4v0s1 turn33 extends the reviewed Team Distribution
    // principle: Alice's y4 is less work than Bob's g5 and eventual y5.
    // The same Save can be given by Bob before Cathy acts in every safe
    // discard branch; neither Alice's unknown chop nor new draw is exposed.
    let fixture = p4v0s1_before_turn19();
    let state = position(fixture, 33);
    let d = deductions_for(&state, ALICE);
    let notes = infer_h_group(&d, HGroupProfile::Max);
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let save = candidates
        .iter()
        .find(|c| {
            c.action
                == Action::Clue {
                    target: CATHY,
                    clue: Clue::Rank(Rank::Five),
                }
        })
        .unwrap();
    assert!(crate::h_group::draw_distribution::unloaded_hand_handoff(
        &d,
        &notes,
        HGroupProfile::Max,
        save,
        CardId::new(21)
    ));
    assert!(
        crate::h_group::draw_distribution::discard_priority(
            &d,
            &notes,
            HGroupProfile::Max,
            &candidates,
            CardId::new(21)
        )
        .is_some()
    );
    for hidden_cards in [vec![27], vec![19, 27]] {
        let mut hidden_work = d.view().clone();
        for card in &mut hidden_work.hands[1] {
            if hidden_cards.contains(&card.id.index()) {
                card.identity = None;
            }
        }
        let hidden = LogicalDeductions::new(hidden_work).unwrap();
        assert!(!crate::h_group::draw_distribution::unloaded_hand_handoff(
            &hidden,
            &notes,
            HGroupProfile::Max,
            save,
            CardId::new(21)
        ));
    }
}

#[test]
fn reviewed_red_three_priority_prompt_reaches_cathy() {
    let f = p4v0s1_before_turn19();
    for observer in [1, 2, 3] {
        let state = position(f, 34);
        let d = deductions_for(&state, PlayerId::new(observer));
        let r = replay_h_group(&d, HGroupProfile::Max);
        assert!(
            r.signals.iter().any(|s| s.turn == 31
                && s.kind == HGroupMoveKind::Priority
                && s.cards == [CardId::new(28)]),
            "observer{observer}: {:?}",
            r.signals
                .iter()
                .filter(|s| s.turn == 31)
                .collect::<Vec<_>>()
        );
        if observer == 2 {
            assert!(
                infer_h_group_from_replay(&d, r, HGroupProfile::Max)
                    .playable_now
                    .contains(&CardId::new(28))
            );
        }
    }
}

#[test]
fn reviewed_clarification_releases_priority_projection_dependency() {
    let f = p4v0s1_before_turn19();
    let state = position(f, 34);
    let view = state.view_for(BOB).unwrap();
    let after = ProspectiveTransition::clue_by(
        &view,
        BOB,
        CATHY,
        Clue::Rank(Rank::Five),
        &[CardId::new(22), CardId::new(33)],
    );
    for (source, should_depend) in [(&view, true), (&after, false)] {
        let (d, r) = PerspectiveProjector::new(source, HGroupProfile::Max)
            .project(CATHY, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let notes = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
        let dependencies = crate::h_group::projection_requirements::compile(d.view(), &notes);
        assert_eq!(
            dependencies
                .iter()
                .any(|r| r.action == Action::Play(CardId::new(28))),
            should_depend,
            "{dependencies:?}"
        );
        assert!(notes.playable_now.contains(&CardId::new(28)));
    }
}

#[test]
fn reviewed_turn_forty_three_bluff_retracts_the_hidden_green_finesse() {
    // Hypothetical continuation of reviewed turn43: 5s to Bob, green to
    // Bob, then Alice's visible y3 demonstrates a Bluff. Cathy's g4 is
    // known through public Good Touch, without exposing her hidden faces.
    let f = p4v0s1_before_turn19();
    let state = position(f, 43);
    let view = state.view_for(CATHY).unwrap();
    let saved = ProspectiveTransition::clue_by(
        &view,
        CATHY,
        BOB,
        Clue::Rank(Rank::Five),
        &[CardId::new(19), CardId::new(27)],
    );
    let clued = ProspectiveTransition::clue_by(
        &saved,
        DONALD,
        BOB,
        Clue::Suit(Suit::Green),
        &[CardId::new(19)],
    );
    let after = ProspectiveTransition::successful_play(
        &clued,
        ALICE,
        CardId::new(42),
        Card::new(Suit::Yellow, Rank::Three),
    );
    let d = LogicalDeductions::new(after.clone()).unwrap();
    let r = replay_h_group(&d, HGroupProfile::Max);
    assert!(r.signals.iter().any(|s| s.turn == 44
        && s.kind == HGroupMoveKind::Bluff
        && s.cards == [CardId::new(42), CardId::new(19)]));
    assert!(
        !r.pending_connections
            .iter()
            .any(|c| c.focus == CardId::new(19) && r.pending_connections.is_active(c))
    );
    let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
    assert!(!inferred.playable_now.contains(&CardId::new(40)));
    assert_ne!(
        inferred
            .cards
            .iter()
            .find(|c| c.card == CardId::new(40))
            .unwrap()
            .identities,
        IdentitySet::singleton(Card::new(Suit::Green, Rank::Three))
    );
    for observer in [0, 1, 3] {
        let projected = PerspectiveProjector::new(&after, HGroupProfile::Max)
            .project_with_evidence(PlayerId::new(observer), PerspectiveDepth::NestedRecipients)
            .unwrap();
        assert!(
            !projected
                .assumptions
                .iter()
                .any(|a| a.card == CardId::new(40)),
            "a disproved connection cannot become another player's visible evidence"
        );
    }
}

#[test]
fn reviewed_good_touch_identities_reach_priority_and_bluff_consumers() {
    // The same public identity must reach its convention consumer and
    // downstream action/export checks; recognition cannot require a face.
    // Those consumers are reviewed_red_three_priority_prompt_reaches_cathy
    // (#32) and reviewed_turn_forty_three_bluff_retracts_the_hidden_green_finesse
    // (#43), which run as their own tests.
    let fixture = p4v0s1_before_turn19();
    let cases = [
        (31, 3, 13, Card::new(Suit::Red, Rank::Three)),
        (42, 2, 10, Card::new(Suit::Green, Rank::Four)),
    ];
    for (turn, observer, card, identity) in cases {
        let state = fixture.state_at_turn(turn).unwrap();
        let d = deductions_for(&state, PlayerId::new(observer));
        let id = CardId::new(card);
        assert!(
            d.view().hands[usize::from(observer)]
                .iter()
                .find(|c| c.id == id)
                .unwrap()
                .identity
                .is_none()
        );
        let notes = infer_h_group(&d, HGroupProfile::Max);
        assert_eq!(
            notes
                .cards
                .iter()
                .find(|c| c.card == id)
                .unwrap()
                .identities,
            IdentitySet::singleton(identity)
        );
    }
}

#[test]
fn reviewed_yellow_clue_cannot_duplicate_its_own_new_finesse() {
    // Hypothetical continuation of reviewed p4v0s1 turn43. A Promise
    // Clue needs an earlier Finesse; this yellow clue creates Alice's y3.
    let f = p4v0s1_before_turn19();
    let state = position(f, 43);
    let view = state.view_for(CATHY).unwrap();
    let played = ProspectiveTransition::successful_play(
        &view,
        CATHY,
        CardId::new(22),
        Card::new(Suit::Purple, Rank::Five),
    );
    let clued = ProspectiveTransition::clue_by(
        &played,
        DONALD,
        BOB,
        Clue::Suit(Suit::Yellow),
        &[CardId::new(27), CardId::new(39), CardId::new(43)],
    );
    let (d, r) = PerspectiveProjector::new(&clued, HGroupProfile::Max)
        .project(ALICE, PerspectiveDepth::NestedRecipients)
        .unwrap();
    assert!(
        !r.signals
            .iter()
            .any(|s| s.turn == 43 && s.kind == HGroupMoveKind::PromiseClue)
    );
    let notes = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
    assert!(!notes.discard_now.contains(&CardId::new(42)));
    assert!(notes.playable_now.contains(&CardId::new(42)));
    assert_eq!(
        analyze_h_group_convention(&d, HGroupProfile::Max).preferred_action,
        Some(Action::Clue {
            target: BOB,
            clue: Clue::Rank(Rank::Five),
        })
    );
}

#[test]
fn reviewed_yellow_out_of_order_fix_uses_bobs_connector() {
    let f = p4v0s1_before_turn19();
    let state = position(f, 43);
    let view = state.view_for(CATHY).unwrap();
    let played = ProspectiveTransition::successful_play(
        &view,
        CATHY,
        CardId::new(22),
        Card::new(Suit::Purple, Rank::Five),
    );
    let clued = ProspectiveTransition::clue_by(
        &played,
        DONALD,
        BOB,
        Clue::Suit(Suit::Yellow),
        &[CardId::new(27), CardId::new(39), CardId::new(43)],
    );
    let fixed = ProspectiveTransition::clue_by(
        &clued,
        ALICE,
        BOB,
        Clue::Rank(Rank::Five),
        &[CardId::new(19), CardId::new(27)],
    );
    let (before_d, before_r) = PerspectiveProjector::new(&clued, HGroupProfile::Max)
        .project(BOB, PerspectiveDepth::NestedRecipients)
        .unwrap();
    let before = infer_h_group_from_replay(&before_d, before_r, HGroupProfile::Max);
    assert!(
        !before.playable_now.contains(&CardId::new(43)),
        "the initial clue alone does not establish the OOO response"
    );
    for observer in 0..4 {
        let (d, r) = PerspectiveProjector::new(&fixed, HGroupProfile::Max)
            .project(PlayerId::new(observer), PerspectiveDepth::NestedRecipients)
            .unwrap();
        assert!(
            r.pending_connections.iter().any(|c| c.actor == BOB
                && c.cards == [CardId::new(43)]
                && c.expected == Card::new(Suit::Yellow, Rank::Three)),
            "observer {observer}"
        );
        assert!(
            !r.pending_connections
                .iter()
                .any(|c| c.focus == CardId::new(27)
                    && c.actor == ALICE
                    && c.expected == Card::new(Suit::Yellow, Rank::Three))
        );
        let notes = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
        if observer == 1 {
            assert!(d.view().hands[1].iter().all(|card| card.identity.is_none()));
            assert!(notes.playable_now.contains(&CardId::new(43)));
            assert!(!notes.discard_now.contains(&CardId::new(43)));
            assert_eq!(
                analyze_h_group_convention(&d, HGroupProfile::Max).preferred_action,
                Some(Action::Play(CardId::new(43)))
            );
        }
    }
}

#[test]
fn reviewed_endgame_burn_is_not_blocked_by_a_removed_fix_focus() {
    let fixture = p4v0s1_before_turn19();
    // Both successful plays and discards retire the obligation. Discarding
    // p5 here tests lifecycle cleanup only, not a recommended game move.
    for action in [
        Action::Play(CardId::new(22)),
        Action::Discard(CardId::new(22)),
    ] {
        let mut before = position(fixture, 43);
        let d = deductions_for(&before, DONALD);
        let r = replay_h_group_inner(
            &d,
            HGroupProfile::Max,
            PerspectiveDepth::ObserverOnly,
            false,
        );
        assert!(
            r.required_fixes
                .iter()
                .any(|fix| fix.required.focus == CardId::new(22))
        );
        before.apply(action).unwrap();
        let d = deductions_for(&before, DONALD);
        let r = replay_h_group_inner(
            &d,
            HGroupProfile::Max,
            PerspectiveDepth::ObserverOnly,
            false,
        );
        assert!(
            !r.required_fixes
                .iter()
                .any(|fix| fix.required.focus == CardId::new(22))
        );
    }
    let state = position(fixture, 52);
    let d = actor_deductions(&state);
    let replay = replay_h_group_inner(
        &d,
        HGroupProfile::Max,
        PerspectiveDepth::ObserverOnly,
        false,
    );
    assert!(
        replay
            .required_fixes
            .iter()
            .all(|fix| d.view().hands[fix.required.target.index()]
                .iter()
                .any(|c| c.id == fix.required.focus)),
        "{:?}",
        replay.required_fixes
    );
    let green = Action::Clue {
        target: BOB,
        clue: Clue::Suit(Suit::Green),
    };
    assert!(
        h_group_clue_candidates(&d, HGroupProfile::Max)
            .iter()
            .any(|c| c.action == green && c.move_kind() == Some(HGroupMoveKind::Burn))
    );
    let mut after = state;
    after.apply(green).unwrap();
    for observer in 0..4 {
        let d = deductions_for(&after, PlayerId::new(observer));
        let notes = infer_h_group(&d, HGroupProfile::Max);
        assert!(
            notes
                .signals
                .iter()
                .any(|s| s.turn == 51 && s.kind == HGroupMoveKind::Burn),
            "observer {observer}"
        );
        if observer == 1 {
            assert!(notes.playable_now.contains(&CardId::new(19)));
        }
    }
}
