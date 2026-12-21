use crate::h_group::interpretation::h_group_rejected_clues_from_replay;
use crate::h_group::prospective::TeamConventionSnapshot;
use crate::h_group::prospective::prospective_play_has_unsafe_inference;

use super::*;

#[test]
fn current_turn_nineteen_bluff_requires_the_reactors_response() {
    // Current user-reviewed p4v0s1 turn 19, branching only the proposed clue.
    // Bob's Truth Principle: Donald sees Alice's p2 and waits for the truthful
    // connection after 4s to Donald. A teammate's imagined Self-Bluff cannot
    // replace that reading. 4s to Alice really does get Donald's r1 immediately.
    let replay = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn8-revision.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(18).unwrap();
    let d = LogicalDeductions::new(state.view_for(state.current_player()).unwrap()).unwrap();
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    for (target, reacts) in [(PlayerId::new(3), false), (PlayerId::new(0), true)] {
        let clue = Clue::Rank(Rank::Four);
        let action = Action::Clue { target, clue };
        let touched = d.view().hands[target.index()]
            .iter()
            .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
            .map(|card| card.id)
            .collect::<Vec<_>>();
        let compiled = super::super::prospective::compiled_prospective_clue(
            d.view(),
            HGroupProfile::Max,
            target,
            clue,
            &touched,
        )
        .unwrap();
        let donald = compiled.projection(PlayerId::new(3)).unwrap();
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
fn first_seed_purple_four_progress_precedes_premature_protection() {
    // User-reviewed 2026-09-20, p4v0s1 turn 28, Donald's perspective.
    // The unseen r4 in Donald's hand and future draws must not enter this line.
    let state = historical_replay_p4v0s1().state_at_turn(27).unwrap();
    let analysis = crate::analyze_position(
        &state.view_for(PlayerId::new(3)).unwrap(),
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
            target: PlayerId::new(2),
            clue: Clue::Suit(Suit::Purple),
        },
        Action::Play(CardId::new(22)),
        Action::Play(CardId::new(13)),
        Action::Discard(CardId::new(1)),
        Action::Clue {
            target: PlayerId::new(0),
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
fn first_seed_safe_discharge_beats_surplus_discard() {
    // Human-reviewed turn 35: yellow obtains r4 + r5 for one clue with
    // no BDR; Cathy's face-unknown #18 is a safe discard, not a better plan.
    let state = historical_replay_p4v0s1().state_at_turn(34).unwrap();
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
        target: PlayerId::new(0),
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
fn first_seed_unknown_trash_discharge_and_unnecessary_push() {
    // User-reviewed p4v0s1 turns 35–37: yellow focuses trash #29,
    // Donald discharges #28, then Alice pushes #33 because r4 was directly
    // clueable. The older y4 already has a 4 clue; it is not a new benefit.
    let replay = historical_replay_p4v0s1();
    let state = replay.state_at_turn(34).unwrap();
    let d = LogicalDeductions::new(state.view_for(PlayerId::new(2)).unwrap()).unwrap();
    let action = Action::Clue {
        target: PlayerId::new(0),
        clue: Clue::Suit(Suit::Yellow),
    };
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    assert!(
        candidates.iter().any(|c| c.action == action),
        "{candidates:?}"
    );
    let known_trash = prospective_clue_view(
        d.view(),
        PlayerId::new(0),
        Clue::Suit(Suit::Blue),
        &[CardId::new(36)],
    );
    let known = LogicalDeductions::new(known_trash).unwrap();
    assert!(
        !infer_h_group(&known, HGroupProfile::Max)
            .signals
            .iter()
            .any(|s| s.turn == 34 && s.kind == HGroupMoveKind::UnknownTrashDischarge)
    );
    let state = replay.state_at_turn(35).unwrap();
    let d = LogicalDeductions::new(state.view_for(PlayerId::new(3)).unwrap()).unwrap();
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
    let state = replay.state_at_turn(36).unwrap();
    let d = LogicalDeductions::new(state.view_for(PlayerId::new(0)).unwrap()).unwrap();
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
fn first_seed_discharge_response_survives_bobs_projection() {
    // Same reviewed line, but Bob's hand is unavailable to the forecast.
    // Perspective changes must not lose the third-position demonstration.
    let state = historical_replay_p4v0s1().state_at_turn(33).unwrap();
    let view = state.view_for(PlayerId::new(1)).unwrap();
    let after_four = prospective_clue_view(
        &view,
        PlayerId::new(0),
        Clue::Rank(Rank::Four),
        &[CardId::new(2), CardId::new(36)],
    );
    let after_yellow = ProspectiveTransition::symbolic_clue_by(
        &after_four,
        PlayerId::new(2),
        PlayerId::new(0),
        Clue::Suit(Suit::Yellow),
        &[CardId::new(2), CardId::new(29)],
    );
    let (d, replay) = PerspectiveProjector::new(&after_yellow, HGroupProfile::Max)
        .project(PlayerId::new(3), PerspectiveDepth::NestedRecipients)
        .unwrap();
    let notes = infer_h_group_from_replay(&d, replay, HGroupProfile::Max);
    assert!(notes.playable_now.contains(&CardId::new(28)), "{notes:?}");
    let after_play = prospective_play_view(
        &after_yellow,
        PlayerId::new(3),
        CardId::new(28),
        Card::new(Suit::Red, Rank::Four),
    );
    let (d, replay) = PerspectiveProjector::new(&after_play, HGroupProfile::Max)
        .project(PlayerId::new(0), PerspectiveDepth::NestedRecipients)
        .unwrap();
    assert!(
        infer_h_group_from_replay(&d, replay, HGroupProfile::Max)
            .playable_now
            .contains(&CardId::new(33))
    );
}

#[test]
fn first_seed_known_own_copy_prevents_false_discard_elimination() {
    // Bug-reproduction branch from p4v0s1 turn 29, Alice's perspective.
    // Alice's exact r2 is hidden physically, but is already known. Cathy's
    // later duplicate r2 discard must not claim another r2 in Cathy's hand.
    let state = historical_replay_p4v0s1().state_at_turn(28).unwrap();
    let mut view = state.view_for(state.current_player()).unwrap();
    let actions = [
        Action::Clue {
            target: PlayerId::new(2),
            clue: Clue::Suit(Suit::Purple),
        },
        Action::Discard(CardId::new(16)),
        Action::Play(CardId::new(22)),
        Action::Clue {
            target: PlayerId::new(1),
            clue: Clue::Rank(Rank::Five),
        },
        Action::Clue {
            target: PlayerId::new(3),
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
        && signal.target == Some(PlayerId::new(2))));
    assert!(inferred.playable_now.contains(&CardId::new(26)));
}

#[test]
fn first_seed_trash_push_does_not_need_a_second_play_clue() {
    // Alternative branch from p4v0s1 turn 46: 2s to Alice pushes her g3
    // and ignites Cathy's y3. The pushed g3 remains due after Cathy plays.
    let state = historical_replay_p4v0s1_before_turn34()
        .state_at_turn(45)
        .unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let after = prospective_clue_view(
        &view,
        PlayerId::new(0),
        Clue::Rank(Rank::Two),
        &[CardId::new(29)],
    );
    let after = prospective_play_view(
        &after,
        PlayerId::new(2),
        CardId::new(42),
        Card::new(Suit::Yellow, Rank::Three),
    );
    let (deductions, replay) = PerspectiveProjector::new(&after, HGroupProfile::Max)
        .project(PlayerId::new(3), PerspectiveDepth::NestedRecipients)
        .unwrap();
    assert!(replay.cards.forced_playable.contains(&CardId::new(44)));
    let candidates = h_group_clue_candidates_from_replay(&deductions, HGroupProfile::Max, &replay);
    assert!(!candidates.iter().any(|candidate| candidate.action
        == Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Suit(Suit::Green),
        }
        && candidate.move_kind() == Some(HGroupMoveKind::PlayClue)));
}

#[test]
fn first_seed_ignition_cannot_promise_both_copies_of_yellow_three() {
    // Derived from p4v0s1 turn 46; this asserts Good Touch, not an optimal move.
    // 1s pushes Donald's y3 and ignites Cathy's y3. Both cannot play.
    // 2s to Alice instead obtains different identities (g3 and y3).
    let state = historical_replay_p4v0s1_before_turn34()
        .state_at_turn(45)
        .unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let deductions = LogicalDeductions::new(view).unwrap();
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    assert!(!candidates.iter().any(|candidate| candidate.action
        == Action::Clue {
            target: PlayerId::new(3),
            clue: Clue::Rank(Rank::One),
        }));
    assert!(candidates.iter().any(|candidate| candidate.action
        == Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Rank(Rank::Two),
        }));
}

#[test]
fn first_seed_direct_clue_handoff_preserves_recipient_work() {
    // Derived p4v0s1 turn-44 regression: Alice already knows her y4.
    // It remains the same downstream play if she gives the y3 clue herself,
    // even when that retained commitment is absent from her *new* effects.
    let state = historical_replay_p4v0s1_before_turn34()
        .state_at_turn(43)
        .unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view.clone()).unwrap();
    let notes = infer_h_group(&d, HGroupProfile::Max);
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let clue = candidates
        .iter()
        .find(|c| {
            c.action
                == Action::Clue {
                    target: PlayerId::new(2),
                    clue: Clue::Suit(Suit::Yellow),
                }
        })
        .unwrap();
    assert!(super::super::draw_distribution::unloaded_hand_handoff(
        &d,
        &notes,
        HGroupProfile::Max,
        clue,
        CardId::new(32)
    ));
}

#[test]
fn first_seed_unloaded_donald_draws_and_hands_save_to_alice() {
    // User-reviewed p4v0s1 live turn 40: Donald has no known useful
    // cards, Alice has y4. Alice can give the same 5 Save before Bob acts.
    // Conditional y3 belongs in Donald's hand rather than behind Alice's y4.
    let state = historical_replay_p4v0s1_before_turn34()
        .state_at_turn(39)
        .unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view.clone()).unwrap();
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let save = candidates
        .iter()
        .find(|c| {
            c.action
                == Action::Clue {
                    target: PlayerId::new(1),
                    clue: Clue::Rank(Rank::Five),
                }
        })
        .unwrap();
    let yellow = super::super::draw_distribution::completion_times_after_clue(
        &d,
        HGroupProfile::Max,
        save,
        Card::new(Suit::Yellow, Rank::Three),
    );
    let yellow = yellow.expect("the y3/y4 prefix is funded even if the y5 tail is not");
    assert!(yellow.0 < yellow.1, "{yellow:?}");
    assert!(
        super::super::draw_distribution::unloaded_hand_handoff(
            &d,
            &inferred,
            HGroupProfile::Max,
            save,
            CardId::new(23),
        ),
        "the useful-workload handoff independently supports Donald drawing"
    );
    assert!(
        super::super::draw_distribution::discard_priority(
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
    // clued; all other useful possibilities have visible replacements.
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn19-revision.json"
    ))
    .unwrap();
    let state = fixture.state_at_turn(25).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view.clone()).unwrap();
    let notes = infer_h_group(&d, HGroupProfile::Max);
    let card = CardId::new(5);
    let literal = d.possible_identities(card).unwrap();
    let domain =
        super::super::chop_safety::discard_domain(&d, &notes, HGroupProfile::Max, card).unwrap();
    for suit in [Suit::Yellow, Suit::Green] {
        let identity = Card::new(suit, Rank::Three);
        assert!(literal.contains(identity));
        assert!(
            !domain.contains(identity),
            "Save Principle excludes {identity:?}: {domain:?}"
        );
    }
    assert_eq!(d.possible_identities(card), Some(literal));
    assert!(domain.len() > 1, "safe to discard does not mean identified");
    assert!(domain.iter().all(|identity| {
        !is_eventually_useful(&view, identity)
            || view
                .hands
                .iter()
                .flatten()
                .any(|other| other.id != card && other.identity == Some(identity))
    }));
    let (_, projection) = super::super::symbolic_line::project_leaf_projection(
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
    // Without the earlier team decisions, the uncertain chop stays uncertain.
    let mut without_history = view;
    without_history.history.clear();
    let without_history = LogicalDeductions::new(without_history).unwrap();
    assert_eq!(
        super::super::chop_safety::discard_domain(
            &without_history,
            &notes,
            HGroupProfile::Max,
            card
        ),
        without_history.possible_identities(card)
    );
}

#[test]
fn reviewed_save_principle_exclusions_apply_after_plays_and_clues() {
    // The user's p4v0s1 rulings at live turns 33, 38 and 40 establish
    // the same inference, not three independent strategic exceptions.
    // Turn 42 checks the same invariant when a Save exposes the next chop;
    // it is a derived regression, not a separate human optimal-move ruling.
    // Turn 44 covers a predecessor's voluntary trash discard with tokens.
    let current = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn19-revision.json"
    ))
    .unwrap();
    let historical = historical_replay_p4v0s1_before_turn34();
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
            super::super::chop_safety::discard_domain(&d, &notes, HGroupProfile::Max, card)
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
            super::super::chop_safety::discard_domain(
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
fn first_seed_donald_discard_does_not_invent_playable_three_risk() {
    // User-reviewed live turn 40: an available 5 Save is not grounds to
    // reintroduce excluded y3/g3 possibilities into Donald's BDR estimate.
    let state = historical_replay_p4v0s1().state_at_turn(39).unwrap();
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
        let state = historical_replay_p4v0s1().state_at_turn(turn - 1).unwrap();
        let d = LogicalDeductions::new(state.view_for(state.current_player()).unwrap()).unwrap();
        let notes = infer_h_group(&d, HGroupProfile::Max);
        assert!(!notes.playable_now.is_empty() || notes.connection.is_some());
        let chop = notes.chops[d.view().observer.index()].unwrap();
        assert_eq!(
            super::super::chop_safety::discard_domain(&d, &notes, HGroupProfile::Max, chop),
            d.possible_identities(chop),
            "turn {turn}"
        );
    }
}

#[test]
fn first_seed_forecast_discharge_needs_giver_evidence() {
    // Bug-reproduction branch from reviewed turn 39, not an optimal line:
    // after yellow Save and trash discards, Bob cannot assume Cathy's
    // hidden chop is y3 simply because a Discharge would promise y3.
    let state = historical_replay_p4v0s1().state_at_turn(38).unwrap();
    let mut view = state.view_for(PlayerId::new(2)).unwrap();
    let actions = [
        Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Suit(Suit::Yellow),
        },
        Action::Clue {
            target: PlayerId::new(1),
            clue: Clue::Rank(Rank::Five),
        },
        Action::Discard(CardId::new(36)),
        Action::Discard(CardId::new(30)),
        Action::Clue {
            target: PlayerId::new(3),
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
                super::super::ProspectiveTransition::symbolic_clue_by(
                    &view, actor, target, clue, &touched,
                )
            }
            Action::Discard(card) => super::super::ProspectiveTransition::discard(
                &view,
                actor,
                card,
                view.identity(card).unwrap(),
            ),
            Action::Play(_) => unreachable!(),
        };
    }
    let (d, replay) = super::super::PerspectiveProjector::new(&view, HGroupProfile::Max)
        .project(
            PlayerId::new(1),
            super::super::PerspectiveDepth::NestedRecipients,
        )
        .unwrap();
    assert!(crate::h_group::sight_of(d.view(), CardId::new(18)).is_hidden());
    let candidates =
        super::super::h_group_clue_candidates_from_replay(&d, HGroupProfile::Max, &replay);
    assert!(!candidates.iter().any(|c| c.action
        == Action::Clue {
            target: PlayerId::new(3),
            clue: Clue::Rank(Rank::One)
        }
        && c.move_kind() == Some(HGroupMoveKind::TrashPushDischarge)));
}

#[test]
fn first_seed_four_save_accounts_for_collateral_trash() {
    // p4v0s1 turn 39: y4 is the exact critical focus, g4 is already clued
    // in Cathy, and the other suits are complete. Alice's other touched
    // 4s cannot be useful, even though literal rank information permits it.
    let mut state = historical_replay_p4v0s1().state_at_turn(38).unwrap();
    state
        .apply(Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Rank(Rank::Four),
        })
        .unwrap();
    let d = LogicalDeductions::new(state.view_for(PlayerId::new(0)).unwrap()).unwrap();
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
                !super::super::is_eventually_useful(d.view(), identity)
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
fn first_seed_missing_connectors_compare_both_drawers() {
    // Reviewed p4v0s1 turn 38: Bob's discard has zero BDR. Compare who
    // draws, conditional on each missing 3, with the same y4 Save funded.
    // Never use the actual r3 on Bob's chop or assign an unseen 5 to him.
    let state = historical_replay_p4v0s1_before_turn34()
        .state_at_turn(37)
        .unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view.clone()).unwrap();
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let save = candidates
        .iter()
        .find(|c| {
            c.action
                == Action::Clue {
                    target: PlayerId::new(0),
                    clue: Clue::Rank(Rank::Four),
                }
        })
        .unwrap();
    let yellow = super::super::draw_distribution::completion_times_after_clue(
        &d,
        HGroupProfile::Max,
        save,
        Card::new(Suit::Yellow, Rank::Three),
    )
    .unwrap();
    let green = super::super::draw_distribution::completion_times_after_clue(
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
        super::super::draw_distribution::discard_priority(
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
fn first_seed_four_save_projects_the_reviewed_discharge() {
    // The user replaced the old turn-34 direct r4 clue with 4s to Alice.
    // That Save enables the reviewed yellow UTD and Unnecessary Trash Push:
    // it is no longer an inert Early Save while the direct line gets two plays.
    let state = historical_replay_p4v0s1().state_at_turn(33).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    let play_clue = Action::Clue {
        target: PlayerId::new(3),
        clue: Clue::Rank(Rank::Four),
    };
    let save = Action::Clue {
        target: PlayerId::new(0),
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
fn first_seed_chop_safety_survives_later_token_exhaustion() {
    // User-reviewed p4v0s1 turn 38: Alice's earlier declined protection
    // rules out y3/g3 on Bob's chop. Her turn-37 zero-token play does not
    // erase that evidence, nor does Bob's unplayable clued 5.
    let state = historical_replay_p4v0s1().state_at_turn(37).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view.clone()).unwrap();
    let notes = infer_h_group(&d, HGroupProfile::Max);
    let card = CardId::new(16);
    let domain =
        super::super::chop_safety::discard_domain(&d, &notes, HGroupProfile::Max, card).unwrap();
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
fn first_seed_known_purple_trash_does_not_invent_a_discharge() {
    // Counterfactual from p4v0s1 turn 34: Save Alice's critical y4. Purple
    // is complete, so purple to Donald is not an *unknown* trash discharge.
    let mut state = historical_replay_p4v0s1().state_at_turn(33).unwrap();
    state
        .apply(Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Rank(Rank::Four),
        })
        .unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view).unwrap();
    let purple = Action::Clue {
        target: PlayerId::new(3),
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
    let d = LogicalDeductions::new(state.view_for(state.current_player()).unwrap()).unwrap();
    let notes = infer_h_group(&d, HGroupProfile::Max);
    assert!(!notes.playable_now.contains(&CardId::new(28)), "{notes:#?}");
    assert_eq!(
        select_h_group_action(&d, HGroupProfile::Max),
        Some(Action::Discard(CardId::new(35)))
    );
}

#[test]
fn first_seed_red_four_enables_red_five_instead_of_a_scream() {
    // Fixture turn 36: Cathy has just clued Alice's r5. Donald should play
    // his known r4, not Scream to protect Alice's y4 and prevent r5 playing.
    let state = historical_replay_p4v0s1().state_at_turn(35).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view).unwrap();
    let replay = replay_h_group(&d, HGroupProfile::Max);
    let notes = infer_h_group_from_replay(&d, replay.clone(), HGroupProfile::Max);
    assert!(!super::super::decision::emergency_discard_is_required(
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
fn first_seed_unloaded_hand_uses_declined_protection_to_draw_safely() {
    // User-reviewed p4v0s1 turn 33: Alice has no work queued; Bob can give
    // the same r4 clue. Do not use Alice's actual y1 or her hidden new r5.
    let state = historical_replay_p4v0s1().state_at_turn(32).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let deductions = LogicalDeductions::new(view.clone()).unwrap();
    let notes = infer_h_group(&deductions, HGroupProfile::Max);
    let card = CardId::new(1);
    let domain =
        super::super::chop_safety::discard_domain(&deductions, &notes, HGroupProfile::Max, card)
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
        super::super::chop_safety::discard_domain(&deductions, &notes, HGroupProfile::Max, fresh),
        deductions.possible_identities(fresh)
    );
    let mut no_token = view.clone();
    no_token.clue_tokens = 0;
    no_token.history.clear();
    let no_token = LogicalDeductions::new(no_token).unwrap();
    assert_eq!(
        super::super::chop_safety::discard_domain(&no_token, &notes, HGroupProfile::Max, card),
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
fn first_seed_two_for_one_survives_unresolved_discard_comparison() {
    // User-reviewed turn 4: neither 1s nor 4s proves avoidance of BDR;
    // retain the stronger 2-for-1 instead of awarding an unfinished line zero.
    let state = historical_replay_p4v0s1().state_at_turn(3).unwrap();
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
            target: PlayerId::new(2),
            clue: Clue::Rank(Rank::Four)
        }
    );
}

#[test]
fn first_seed_critical_five_is_not_zero_value_in_a_chop_exchange() {
    let state = historical_replay_p4v0s1().state_at_turn(17).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    assert_eq!(
        super::super::symbolic_line::important_discard(&view, HGroupProfile::Max, CardId::new(22))
            .0,
        Some(SavePrincipleViolation::CriticalCard)
    );
    assert_eq!(
        super::super::frontier_value::worsened_chop_exposure(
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
fn first_seed_tempo_does_not_exchange_purple_four_for_red_three() {
    // User-reviewed alternative from Donald's turn 4. His unknown 3s are
    // not replacements for Bob's visible r3. Draws remain blank.
    let state = historical_replay_p4v0s1().state_at_turn(3).unwrap();
    let mut view = state.view_for(state.current_player()).unwrap();
    for action in [
        Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Rank(Rank::One),
        },
        Action::Play(CardId::new(1)),
        Action::Play(CardId::new(4)),
    ] {
        let (d, r) = PerspectiveProjector::new(&view, HGroupProfile::Max)
            .project(view.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let i = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
        view = super::super::symbolic_line::apply_symbolic_action(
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
        target: PlayerId::new(1),
        clue: Clue::Rank(Rank::Two),
    };
    assert_ne!(
        crate::h_group::choose_follow_up(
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
                target: PlayerId::new(0),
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
        let selected = crate::h_group::choose_follow_up(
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
fn first_seed_projected_bob_plays_blue_one_before_queueing_yellow_two() {
    // User-reviewed hypothetical from p4v0s1 turn 3. At turn 6 Bob has
    // b1 to play; merely counting another held card must not force him to
    // spend a clue on Donald's y2 instead. Cathy's hidden cards stay hidden.
    let state = historical_replay_p4v0s1().state_at_turn(2).unwrap();
    let mut view = state.view_for(state.current_player()).unwrap();
    for action in [
        Action::Clue {
            target: PlayerId::new(1),
            clue: Clue::Suit(Suit::Blue),
        },
        Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Rank(Rank::One),
        },
        Action::Play(CardId::new(1)),
    ] {
        let (deductions, replay) = PerspectiveProjector::new(&view, HGroupProfile::Max)
            .project(view.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let inferences = infer_h_group_from_replay(&deductions, replay, HGroupProfile::Max);
        view = super::super::symbolic_line::apply_symbolic_action(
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
        crate::h_group::choose_follow_up(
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
fn first_seed_demonstrated_reverse_layer_survives_nonadjacent_recipient() {
    // User-reviewed red branch, p4v0s1 turn 25: Alice's p2 blind play
    // demonstrated the red connection to Cathy, with Bob between them.
    let state = historical_replay_p4v0s1().state_at_turn(17).unwrap();
    let mut view = state.view_for(state.current_player()).unwrap();
    for action in [
        Action::Clue {
            target: PlayerId::new(2),
            clue: Clue::Suit(Suit::Red),
        },
        Action::Discard(CardId::new(9)),
        Action::Clue {
            target: PlayerId::new(2),
            clue: Clue::Rank(Rank::Five),
        },
        Action::Play(CardId::new(24)),
        Action::Play(CardId::new(17)),
        Action::Clue {
            target: PlayerId::new(3),
            clue: Clue::Suit(Suit::Purple),
        },
        Action::Play(CardId::new(14)),
    ] {
        let (d, r) = PerspectiveProjector::new(&view, HGroupProfile::Max)
            .project(view.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
        view = super::super::symbolic_line::apply_symbolic_action(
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
fn first_seed_generation_discard_projects_reviewed_direct_green_line() {
    // User-reviewed Donald perspective at turn 20, for both root clues.
    // Future draws remain blank; #1 being y1 is visible to Donald, not Alice.
    let state = historical_replay_p4v0s1().state_at_turn(19).unwrap();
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
            view = super::super::symbolic_line::apply_symbolic_action(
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
        let (_, branch) = super::super::symbolic_line::project_h_group_projection(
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
fn first_seed_fives_chop_move_prevents_critical_purple_five_loss() {
    // Reviewed turn-18 continuation: Donald must save Cathy's p5 at turn
    // 20, not give red and discard that critical card in the continuation.
    let state = historical_replay_p4v0s1().state_at_turn(19).unwrap();
    let analysis = crate::analyze_position(
        &state.view_for(state.current_player()).unwrap(),
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    let five = Action::Clue {
        target: PlayerId::new(2),
        clue: Clue::Rank(Rank::Five),
    };
    let red = Action::Clue {
        target: PlayerId::new(2),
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
fn first_seed_known_five_refund_does_not_force_scream_discard() {
    // User-reviewed purple line from p4v0s1 turn 18: at turn 22 Bob plays
    // b5, returning a clue. Level 7 forbids forcing the riskier Scream when
    // a less dangerous way to provide the token is available.
    let state = historical_replay_p4v0s1().state_at_turn(21).unwrap();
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
fn first_seed_self_finesse_survives_nested_hidden_connector() {
    // p4v0s1 turn 28: Donald cannot see his own r1, but Alice has publicly
    // completed the r1 Self-Finesse. Her r2 must not become Unrecognized when
    // Donald projects Alice's next turn with his own cards hidden.
    let state = historical_replay_p4v0s1().state_at_turn(27).unwrap();
    let view = state.view_for(PlayerId::new(3)).unwrap();
    let (d, r) = PerspectiveProjector::new(&view, HGroupProfile::Max)
        .project(PlayerId::new(0), PerspectiveDepth::NestedRecipients)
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
fn first_seed_recipient_self_finesse_requires_no_direct_play_alternative() {
    // User-reviewed p4v0s1 turn 24: the prior g2 Play Clue means Alice
    // cannot interpret 2s as a direct g2 play. Donald can leave r1 to her.
    let state = historical_replay_p4v0s1().state_at_turn(23).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view).unwrap();
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    assert_eq!(inferred.connection.unwrap().card, CardId::new(14));

    // Removing the earlier g2 promise (replacing green with a 5 Save)
    // preserves the direct-play alternative described by the user. Donald
    // must demonstrate r1, rather than let Alice bomb her r2 as g2.
    let mut alternative = historical_replay_p4v0s1().state_at_turn(19).unwrap();
    for action in [
        Action::Clue {
            target: PlayerId::new(2),
            clue: Clue::Rank(Rank::Five),
        },
        Action::Play(CardId::new(24)),
        Action::Play(CardId::new(17)),
        Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Rank(Rank::Two),
        },
    ] {
        alternative.apply(action).unwrap();
    }
    let d = LogicalDeductions::new(alternative.view_for(PlayerId::new(3)).unwrap()).unwrap();
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    assert_eq!(inferred.connection.unwrap().card, CardId::new(23));

    let state = historical_replay_p4v0s1().state_at_turn(24).unwrap();
    let d = LogicalDeductions::new(state.view_for(PlayerId::new(0)).unwrap()).unwrap();
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    assert_eq!(inferred.connection.unwrap().card, CardId::new(21));
}

#[test]
fn first_seed_fresh_bluff_precedes_an_older_clued_prompt() {
    // User-reviewed purple branch at p4v0s1 turn 24: Donald must show
    // the Bluff immediately; his clued p3 remains due afterwards.
    let state = historical_replay_p4v0s1().state_at_turn(17).unwrap();
    let mut view = state.view_for(state.current_player()).unwrap();
    for action in [
        Action::Clue {
            target: PlayerId::new(3),
            clue: Clue::Suit(Suit::Purple),
        },
        Action::Discard(CardId::new(9)),
        Action::Clue {
            target: PlayerId::new(2),
            clue: Clue::Rank(Rank::Five),
        },
        Action::Play(CardId::new(24)),
        Action::Play(CardId::new(17)),
        Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Rank(Rank::Four),
        },
    ] {
        let (d, r) = PerspectiveProjector::new(&view, HGroupProfile::Max)
            .project(view.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
        view = super::super::symbolic_line::apply_symbolic_action(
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
fn first_seed_purple_line_uses_fives_chop_move() {
    // Reviewed p4v0s1 branch, turns 14-22. This does not change the fixture:
    // green to Donald, b4, g1, discard y4, then purple to Donald.
    let mut state = historical_replay_p4v0s1().state_at_turn(14).unwrap();
    for action in [
        Action::Play(CardId::new(11)),
        Action::Play(CardId::new(20)),
        Action::Discard(CardId::new(0)),
    ] {
        state.apply(action).unwrap();
    }
    let purple = Action::Clue {
        target: PlayerId::new(3),
        clue: Clue::Suit(Suit::Purple),
    };
    let five = Action::Clue {
        target: PlayerId::new(2),
        clue: Clue::Rank(Rank::Five),
    };
    let source = state.view_for(state.current_player()).unwrap();
    let mut public = source.clone();
    for action in [purple, Action::Discard(CardId::new(9))] {
        let (d, r) = PerspectiveProjector::new(&public, HGroupProfile::Max)
            .project(public.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let notes = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
        public = super::super::symbolic_line::apply_symbolic_action(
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
        .project(PlayerId::new(3), PerspectiveDepth::NestedRecipients)
        .unwrap();
    let candidates = h_group_clue_candidates(&donald, HGroupProfile::Max);
    let purple_to_cathy = Action::Clue {
        target: PlayerId::new(2),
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
    let (_, risky) = super::super::symbolic_line::project_h_group_projection(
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
    // b5 refunds a clue (first_seed_known_five_refund_does_not_force_scream_discard).
    // https://hanabi.github.io/level-7/#the-scream-discard
    assert_eq!(risky.unresolved_discard, None);
    assert_eq!(risky.maximum_save_violations(), 0);
    let (_, projection) = super::super::symbolic_line::project_h_group_projection(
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
fn first_seed_red_line_protects_the_five_before_the_next_play() {
    // User-reviewed p4v0s1 branch: green to Donald at 14, b4, g1,
    // discard y4. Red to Cathy at 18 must not let her p5 be discarded.
    let mut state = historical_replay_p4v0s1().state_at_turn(14).unwrap();
    for action in [
        Action::Play(CardId::new(11)),
        Action::Play(CardId::new(20)),
        Action::Discard(CardId::new(0)),
    ] {
        state.apply(action).unwrap();
    }
    let red = Action::Clue {
        target: PlayerId::new(2),
        clue: Clue::Suit(Suit::Red),
    };
    let (_, projection) = super::super::symbolic_line::project_h_group_projection(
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
                target: PlayerId::new(2),
                clue: Clue::Rank(Rank::Five)
            },
            Action::Play(CardId::new(24)),
            Action::Play(CardId::new(17)),
        ],
    );
}

#[test]
fn first_seed_play_is_not_penalized_for_a_longer_discard_forecast() {
    // Human-reviewed p4v0s1 turn 12: play the promised y2. Both lines
    // eventually reach Donald's unknown chop; the longer line is not more
    // dangerous merely because its forecast sees more intervening turns.
    let state = historical_replay_p4v0s1().state_at_turn(11).unwrap();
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
fn first_seed_blank_draw_does_not_enable_an_unsafe_double_bluff() {
    // Reviewed p4v0s1 turn 7 counterfactual. Unknown draws must not add
    // purple touches; Cathy cannot bluff Donald's unplayable finesse card.
    let state = historical_replay_p4v0s1().state_at_turn(6).unwrap();
    let view = state.view_for(PlayerId::new(2)).unwrap();
    let (outcome, evidence) = super::super::symbolic_line::project_h_group_projection(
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
            target: PlayerId::new(1),
            clue: Clue::Suit(Suit::Blue),
        },
        Action::Clue {
            target: PlayerId::new(3),
            clue: Clue::Suit(Suit::Yellow),
        },
        Action::Play(CardId::new(6)),
    ] {
        let (d, r) =
            super::super::perspective::PerspectiveProjector::new(&public, HGroupProfile::Max)
                .project(public.current_player, PerspectiveDepth::NestedRecipients)
                .unwrap();
        let notes = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
        public = super::super::symbolic_line::apply_symbolic_action(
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
                target: PlayerId::new(1),
                clue: Clue::Suit(Suit::Purple),
            }),
        "{candidates:#?}"
    );
}

#[test]
fn first_seed_four_charm_does_not_secure_visibly_false_connectors() {
    // Reviewed p4v0s1 opening comparison: the 4 Charm saves g4 and b4.
    // Recipient connector assumptions that disagree with Alice's visible
    // cards cannot count as additional saved cards or protected BDR.
    let state = historical_replay_p4v0s1().state_at_turn(0).unwrap();
    let view = state.view_for(PlayerId::new(0)).unwrap();
    let (outcome, _) = super::super::symbolic_line::project_h_group_projection(
        &view,
        HGroupProfile::Max,
        Action::Clue {
            target: PlayerId::new(2),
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
fn reviewed_rank_two_opening_queues_purple_before_an_early_five_save() {
    fn check(evidence: &super::super::plan::ProjectionEvidence, expected: &[Action]) -> usize {
        let actions = evidence
            .steps
            .iter()
            .map(|step| step.projected.action)
            .collect::<Vec<_>>();
        assert_eq!(actions, expected[..actions.len()], "{evidence:#?}");
        assert!(
            evidence
                .steps
                .iter()
                .all(|step| step.consequences.strikes == 0)
        );
        evidence
            .clue_branches
            .iter()
            .map(|branch| check(&branch.continuation, expected))
            .max()
            .unwrap_or(0)
            .max(actions.len())
    }
    // User-reviewed p4v0s2 turn 2 line, projected from Bob's information.
    // Unknown draws and Bob's hand must not be filled from simulator truth.
    let state = expert_replay_p4v0s2().state_at_turn(1).unwrap();
    let view = state.view_for(PlayerId::new(1)).unwrap();
    let root = Action::Clue {
        target: PlayerId::new(3),
        clue: Clue::Rank(Rank::Two),
    };
    let (_, evidence) = super::super::symbolic_line::project_h_group_projection(
        &view,
        HGroupProfile::Max,
        root,
        14,
        &crate::AnalysisControl::default(),
    )
    .unwrap();
    let expected = [
        root,
        Action::Play(CardId::new(11)), // p1
        Action::Play(CardId::new(15)), // g1
        Action::Clue {
            target: PlayerId::new(2),
            clue: Clue::Suit(Suit::Purple),
        },
        Action::Play(CardId::new(7)),  // g2
        Action::Play(CardId::new(10)), // r1
        Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Suit(Suit::Blue),
        },
        Action::Play(CardId::new(1)), // b1
        Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Suit(Suit::Purple),
        },
        Action::Play(CardId::new(9)),  // p2
        Action::Play(CardId::new(13)), // r2
        Action::Play(CardId::new(0)),  // p3
        Action::Clue {
            target: PlayerId::new(3),
            clue: Clue::Rank(Rank::Five),
        },
        Action::Discard(CardId::new(8)), // r4, turn 15 (not turn 11)
    ];
    assert_eq!(
        check(&evidence, &expected),
        expected.len(),
        "must actually reach the reviewed discard"
    );
}

#[test]
fn fourth_replay_anxiety_play_does_not_layer_a_gentlemans_discard() {
    // p4v0s3 turn 34: Alice's forced r3 play does not ask Bob to play g4.
    // Cathy already owns the exact g4 transferred by Bob on turn 26.
    let state = expert_replay_p4v0s3().state_at_turn(33).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view).unwrap();
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    assert!(inferred.connection.is_none(), "{inferred:#?}");
    assert_eq!(
        select_h_group_action(&d, HGroupProfile::Max),
        Some(Action::Play(CardId::new(30))),
        "{inferred:#?}"
    );
}

#[test]
fn fourth_replay_rank_four_locks_alice_into_the_leftmost_anxiety_play() {
    // Human-reviewed p4v0s3 turns 30–33: the 4s clue leaves both untouched
    // cards chop-moved. At zero tokens Alice must play leftmost slot 3 (r3).
    // https://hanabi.github.io/level-9/#the-anxiety-play-forcing-a-locked-player-to-play
    let state = expert_replay_p4v0s3().state_at_turn(32).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    assert_eq!(view.clue_tokens, 0);
    let d = LogicalDeductions::new(view).unwrap();
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    assert_eq!(
        select_h_group_action(&d, HGroupProfile::Max),
        Some(Action::Play(CardId::new(1))),
        "{inferred:#?}"
    );
    let state = expert_replay_p4v0s3().state_at_turn(29).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view.clone()).unwrap();
    let four = Action::Clue {
        target: PlayerId::new(0),
        clue: Clue::Rank(Rank::Four),
    };
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    assert!(
        candidates.iter().any(|candidate| candidate.action == four),
        "{candidates:#?}"
    );
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    // This regression owns admission and the forced-play prefix. Full replay
    // parity still checks the root choice and the unresolved later 4 identity.
    let projection = &analysis
        .planner
        .root_actions
        .iter()
        .find(|candidate| candidate.action == four)
        .unwrap()
        .projection;
    assert_eq!(
        projection
            .steps
            .iter()
            .take(4)
            .map(|step| step.projected.action)
            .collect::<Vec<_>>(),
        vec![
            four,
            Action::Play(CardId::new(9)),
            Action::Play(CardId::new(32)),
            Action::Play(CardId::new(1))
        ],
        "{projection:#?}"
    );
}

#[test]
fn fourth_replay_turn_twenty_six_does_not_assume_an_unfinished_play_line_is_safe() {
    // Reviewed GD of g4. A longer GD forecast must not lose to the shorter
    // play forecast merely because it reaches a later loss. An unresolved
    // clue in the play line is not evidence that the continuation is safe.
    let state = expert_replay_p4v0s3().state_at_turn(25).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    assert_eq!(
        analysis.planner.best_action,
        Action::Discard(CardId::new(7)),
        "{:#?}",
        analysis.planner.comparisons
    );
}

#[test]
fn fourth_replay_turn_thirty_visible_replacements_remove_discard_bdr() {
    // Human-reviewed p4v0s3 turn 30: all needed non-critical identities have
    // visible replacements. Bob's unknown chop must not acquire BDR merely
    // because it could contain an unseen critical card. The blue line loses r4.
    let state = expert_replay_p4v0s3().state_at_turn(29).unwrap();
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
        .find(|candidate| candidate.action == Action::Discard(CardId::new(5)))
        .unwrap();
    // The forecast now continues past the discard into one branch per card
    // it may reveal, and those branches end on moves that are not assessed,
    // so there is no whole-line risk total. The reviewed fact is about the
    // discard itself: it carries no risk in any branch.
    assert_eq!(
        discard.projection.steps[0].consequences.bottom_deck_risk,
        None
    );
    assert_eq!(discard.projection.bottom_deck_risks_at(1), 0);
    assert_eq!(discard.projection.unresolved_discard, None);
    let blue = analysis
        .planner
        .root_actions
        .iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: PlayerId::new(0),
                    clue: Clue::Suit(Suit::Blue),
                }
        })
        .unwrap();
    assert!(blue.projection.steps.iter().any(|step| {
        step.consequences.bottom_deck_risk == Some(Card::new(Suit::Red, Rank::Four))
    }));
    // The updated human review prefers 4s, not discard. Keep this test about
    // risk assessment; the replay parity test owns the chosen-move expectation.
}

#[test]
fn fourth_replay_red_one_precedes_transferred_green_four() {
    // Human-reviewed p4v0s3 turn 27: the GD establishes g4, but r1 leads
    // into Cathy's clued r2. A globally known transfer is not an urgent finesse.
    let state = expert_replay_p4v0s3().state_at_turn(26).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let deductions = LogicalDeductions::new(view.clone()).unwrap();
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    assert_eq!(
        ordered_playable_cards(&view, &inferred, HGroupProfile::Max).first(),
        Some(&CardId::new(29)),
        "{inferred:#?}"
    );
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    assert_eq!(analysis.planner.best_action, Action::Play(CardId::new(29)));
}

#[test]
fn fourth_replay_red_clue_checks_cathys_actual_decision_turn() {
    // p4v0s3 turn 25: r1/r3 is unresolved immediately after red. Bob acts
    // before Cathy; admission must evaluate his response before rejecting r1.
    let state = expert_replay_p4v0s3().state_at_turn(24).unwrap();
    let d = LogicalDeductions::new(state.view_for(state.current_player()).unwrap()).unwrap();
    let red = Action::Clue {
        target: PlayerId::new(2),
        clue: Clue::Suit(Suit::Red),
    };
    let after = ProspectiveTransition::clue(
        d.view(),
        PlayerId::new(2),
        Clue::Suit(Suit::Red),
        &[CardId::new(9), CardId::new(29)],
    );
    let arrival = super::super::prospective::project_recipient_arrival(
        &after,
        HGroupProfile::Max,
        PlayerId::new(2),
        &[CardId::new(9), CardId::new(29)],
    )
    .unwrap();
    let recipient = arrival.projection(PlayerId::new(2)).unwrap();
    assert_eq!(recipient.deductions.view().turn, 26);
    assert_eq!(
        recipient
            .inferred
            .cards
            .iter()
            .find(|card| card.card == CardId::new(29))
            .unwrap()
            .identities,
        IdentitySet::singleton(Card::new(Suit::Red, Rank::One))
    );
    let hazard = super::super::prospective::prospective_clue_hazard(
        d.view(),
        HGroupProfile::Max,
        PlayerId::new(2),
        CardId::new(29),
        Clue::Suit(Suit::Red),
        &[CardId::new(9), CardId::new(29)],
        true,
    );
    assert_eq!(hazard, None);
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    assert!(
        candidates.iter().any(|candidate| candidate.action == red),
        "{candidates:#?}"
    );
}

#[test]
fn fourth_replay_two_save_preserves_positional_red_options() {
    // Human-reviewed p4v0s3 turn 24: Bob/Cathy both have r1 on Finesse
    // Position. Saving r2 leaves a possible r1 -> prompted r2 -> r3 line.
    // Donald may hold r3, but neither its identity nor a future Bluff is known.
    let state = expert_replay_p4v0s3().state_at_turn(23).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view.clone()).unwrap();
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let candidate = |rank| {
        *candidates
            .iter()
            .find(|candidate| {
                candidate.action
                    == Action::Clue {
                        target: PlayerId::new(2),
                        clue: Clue::Rank(rank),
                    }
            })
            .unwrap()
    };
    let direct =
        super::super::positional_value::evaluate(&d, HGroupProfile::Max, *candidate(Rank::One));
    let save =
        super::super::positional_value::evaluate(&d, HGroupProfile::Max, *candidate(Rank::Two));
    // Superseded: this test once required a Pang of Guilt here. The user's
    // later p4v0s2 #31 ruling applies it only while 2-for-1s are still needed
    // (future efficiency >= 1.00). Here it is 0.625, so the direct 1s costs no
    // Pang. The reviewed 2 Save still wins on its own conditional prompt chain.
    assert_eq!(direct.foregone_blind_plays, 0);
    assert_eq!(save.foregone_blind_plays, 0);
    assert_eq!(save.conditional_prompt_chains, 1);
    assert!(view.hands[3].iter().all(|card| card.identity.is_none()));
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    assert_eq!(
        analysis.planner.best_action,
        candidate(Rank::Two).action,
        "{analysis:#?}"
    );
}

#[test]
fn fourth_replay_rank_four_recipient_does_not_stomp_the_red_one() {
    // Reviewed alternative at p4v0s3 turn 24: Donald's 4s promises Alice
    // r4 through Cathy's r1. Alice must not spend another clue naming r1.
    let state = expert_replay_p4v0s3().state_at_turn(23).unwrap();
    let source = state.view_for(PlayerId::new(3)).unwrap();
    let source = ProspectiveTransition::clue_by(
        &source,
        PlayerId::new(3),
        PlayerId::new(0),
        Clue::Rank(Rank::Four),
        &[CardId::new(3), CardId::new(22)],
    );
    let (d, replay) = PerspectiveProjector::new(&source, HGroupProfile::Max)
        .project(PlayerId::new(0), PerspectiveDepth::NestedRecipients)
        .unwrap();
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    assert_eq!(
        inferred
            .cards
            .iter()
            .find(|note| note.card == CardId::new(3))
            .unwrap()
            .identities,
        IdentitySet::singleton(Card::new(Suit::Red, Rank::Four)),
        "{inferred:#?}"
    );
    assert!(
        !candidates.iter().any(|candidate| candidate.action
            == Action::Clue {
                target: PlayerId::new(2),
                clue: Clue::Rank(Rank::One),
            }),
        "candidates: {candidates:#?}; pending: {:#?}; clues: {:#?}",
        replay.pending_connections,
        replay.clues
    );
}

#[test]
fn fourth_replay_two_save_does_not_invent_a_prompt_on_a_chop_moved_card() {
    let state = expert_replay_p4v0s3().state_at_turn(21).unwrap();
    let view = state.view_for(PlayerId::new(1)).unwrap();
    let d = LogicalDeductions::new(view.clone()).unwrap();
    // Human-reviewed turn 22. The old precheck treated Cathy's Chop-Moved
    // p4 as a potential r1 Prompt using only its literal clue mask. Trust the
    // actual recipient interpretation and its ordinary safety validation.
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    assert!(
        candidates.iter().any(|candidate| candidate.action
            == Action::Clue {
                target: PlayerId::new(2),
                clue: Clue::Rank(Rank::Two)
            }
            && candidate.is_save()),
        "{candidates:#?}"
    );
}

#[test]
fn fourth_replay_cannot_tempo_a_chop_moved_duplicate_purple_three() {
    // Turn 20: Alice's p3 is Chop Moved, not positively clued. Donald's
    // known p3 is already playing, so purple cannot bypass Good Touch by
    // being reclassified as a Tempo Clue Chop Move.
    let state = expert_replay_p4v0s3().state_at_turn(19).unwrap();
    let d = LogicalDeductions::new(state.view_for(PlayerId::new(3)).unwrap()).unwrap();
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    assert!(
        !candidates.iter().any(|candidate| candidate.action
            == Action::Clue {
                target: PlayerId::new(0),
                clue: Clue::Suit(Suit::Purple)
            }),
        "{candidates:#?}"
    );
}

#[test]
fn fourth_replay_green_gets_more_new_plays_than_rank_four() {
    let state = expert_replay_p4v0s3().state_at_turn(16).unwrap();
    let d = LogicalDeductions::new(state.view_for(PlayerId::new(0)).unwrap()).unwrap();
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    for (clue, count) in [(Clue::Suit(Suit::Green), 2), (Clue::Rank(Rank::Four), 1)] {
        let candidate = candidates
            .iter()
            .find(|candidate| {
                candidate.action
                    == Action::Clue {
                        target: PlayerId::new(1),
                        clue,
                    }
            })
            .unwrap();
        let outcome = super::super::clue_outcome::scheduled_clue_outcome(
            d.view(),
            HGroupProfile::Max,
            candidate,
        )
        .unwrap();
        assert_eq!(outcome.action_coverage, count, "{clue:?}: {outcome:#?}");
    }
}

#[test]
fn fourth_replay_green_continuation_plays_instead_of_inventing_an_urgent_ejection() {
    // Reviewed turn 17 continuation, from Alice's perspective: Bob plays
    // the transferred p2, then Cathy plays g2 to advance the green Finesse.
    // In particular Alice's hidden cards and Bob's new draw stay unknown.
    let state = expert_replay_p4v0s3().state_at_turn(16).unwrap();
    let source = state.view_for(PlayerId::new(0)).unwrap();
    let source = ProspectiveTransition::clue_by(
        &source,
        PlayerId::new(0),
        PlayerId::new(1),
        Clue::Suit(Suit::Green),
        &[CardId::new(7)],
    );
    let source = ProspectiveTransition::successful_play(
        &source,
        PlayerId::new(1),
        CardId::new(18),
        Card::new(Suit::Purple, Rank::Two),
    );
    let (d, _) = PerspectiveProjector::new(&source, HGroupProfile::Max)
        .project(PlayerId::new(2), PerspectiveDepth::NestedRecipients)
        .unwrap();
    assert!(!prospective_play_has_unsafe_inference(
        &d,
        HGroupProfile::Max,
        CardId::new(11)
    ));
    assert_eq!(
        select_h_group_action(&d, HGroupProfile::Max),
        Some(Action::Play(CardId::new(11)))
    );
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    assert!(!candidates.iter().any(|candidate| candidate.action
        == Action::Clue {
            target: PlayerId::new(3),
            clue: Clue::Suit(Suit::Blue),
        }));
    assert!(
        !candidates
            .iter()
            .any(|candidate| candidate.target() == PlayerId::new(3) && candidate.is_urgent_save())
    );
    assert_eq!(
        ordered_h_group_actions(&d, HGroupProfile::Max).first(),
        Some(&Action::Play(CardId::new(11)))
    );
    assert_eq!(
        crate::h_group::choose_follow_up(
            d.view(),
            &d,
            HGroupProfile::Max,
            &crate::AnalysisControl::default(),
            &[],
        )
        .unwrap(),
        Some(Action::Play(CardId::new(11)))
    );
    let source = ProspectiveTransition::successful_play(
        &source,
        PlayerId::new(2),
        CardId::new(11),
        Card::new(Suit::Green, Rank::Two),
    );
    let (donald, _) = PerspectiveProjector::new(&source, HGroupProfile::Max)
        .project(PlayerId::new(3), PerspectiveDepth::NestedRecipients)
        .unwrap();
    let inferred = infer_h_group(&donald, HGroupProfile::Max);
    assert_eq!(
        select_h_group_action(&donald, HGroupProfile::Max),
        Some(Action::Play(CardId::new(14))),
        "{inferred:#?}"
    );
    let decision = crate::h_group::choose_follow_up(
        donald.view(),
        &donald,
        HGroupProfile::Max,
        &crate::AnalysisControl::default(),
        &[],
    )
    .unwrap();
    // Alice's partial-world forecast need not choose Donald's actual replay
    // move: he may instead Save Cathy's r2. The regression here is avoiding
    // the critical b5 discard that used to win by hiding behind a zero-length
    // forecast. Actual turn-20 move parity is tested by the complete replay.
    assert!(decision.is_some());
    assert_ne!(decision, Some(Action::Discard(CardId::new(21))));
}

#[test]
fn fourth_replay_leaves_the_shared_green_clue_to_unoccupied_alice() {
    // Reviewed p4v0s3 turn 16: Donald can play/transfer p2; Alice has no
    // play and can give the same green clue to Bob without losing the line.
    let state = expert_replay_p4v0s3().state_at_turn(15).unwrap();
    let deductions = LogicalDeductions::new(state.view_for(PlayerId::new(3)).unwrap()).unwrap();
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Discard(CardId::new(12))),
    );
}

#[test]
fn fourth_replay_chop_moved_duplicate_does_not_discard_the_purple_connector() {
    // Human-reviewed alternative at p4v0s3 turn 11: 4s to Bob makes Donald's
    // p3 exact. Alice's visible p3 is only Chop Moved, not arranged to play.
    let mut state = expert_replay_p4v0s3().state_at_turn(10).unwrap();
    state
        .apply(Action::Clue {
            target: PlayerId::new(1),
            clue: Clue::Rank(Rank::Four),
        })
        .unwrap();
    let deductions = LogicalDeductions::new(state.view_for(PlayerId::new(3)).unwrap()).unwrap();
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    assert!(inferred.chop_moved.contains(&CardId::new(0)));
    assert!(!inferred.clued_or_promised().contains(&CardId::new(0)));
    assert!(inferred.clued_or_promised().contains(&CardId::new(14)));
    assert!(!is_convention_trash(
        deductions.view(),
        Card::new(Suit::Purple, Rank::Three),
        &inferred.clued_or_promised(),
        &inferred.cards,
    ));
    assert_ne!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Discard(CardId::new(14)))
    );
}

#[test]
fn fourth_replay_turn_seventeen_admits_the_reviewed_green_connection() {
    // Human-reviewed p4v0s3 turn 17: Cathy's promised g2 plays after Bob's
    // next turn, then her g3 connects Bob's g4. Do not require another g2
    // Prompt merely because Bob must wait for this Reverse Finesse.
    // https://hanabi.github.io/level-2/#the-reverse-finesse
    let state = expert_replay_p4v0s3().state_at_turn(16).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view.clone()).unwrap();
    let target = PlayerId::new(1);
    let clue = Clue::Suit(Suit::Green);
    let interpretation = prospective_clue_primary_interpretation(
        &view,
        HGroupProfile::Max,
        target,
        clue,
        &[CardId::new(7)],
    );
    let interpretation = interpretation.expect("recipient recognizes the delayed play");
    assert_eq!(
        interpretation.focus_identities,
        IdentitySet::singleton(Card::new(Suit::Green, Rank::Four))
    );
    assert!(interpretation.hypotheses.iter().any(|hypothesis| {
        hypothesis.connection_steps.iter().any(|step| {
            step.actor == PlayerId::new(2)
                && step.cards == [CardId::new(23)]
                && step.expected == Card::new(Suit::Green, Rank::Three)
        })
    }));
    assert!(
        h_group_clue_candidates(&d, HGroupProfile::Max)
            .iter()
            .any(|candidate| candidate.action == Action::Clue { target, clue })
    );
}

#[test]
fn second_replay_projected_ejection_cannot_force_a_green_five_misplay() {
    // p4v0s9 turn 15 after Bob's reviewed blue clue. Bob's projection of
    // Cathy must not authorize green as a Stacked Ejection when Donald
    // instead reads his green 5 as an immediately playable green 3.
    let mut state = expert_replay_p4v0s9().state_at_turn(13).unwrap();
    state
        .apply(Action::Clue {
            target: PlayerId::new(3),
            clue: Clue::Suit(Suit::Blue),
        })
        .unwrap();
    let public = state.view_for(PlayerId::new(1)).unwrap();
    let projected = PerspectiveProjector::new(&public, HGroupProfile::Max)
        .project_with_evidence(PlayerId::new(2), PerspectiveDepth::NestedRecipients)
        .unwrap();
    let a = analyze_h_group_convention(&projected.deductions, HGroupProfile::Max);
    assert!(!a.actions.iter().any(|candidate| candidate.action
        == Action::Clue {
            target: PlayerId::new(3),
            clue: Clue::Suit(Suit::Green)
        }));
}

#[test]
fn second_replay_finesse_establishes_one_more_play_than_rank_two() {
    // Human-reviewed p4v0s9 turn 10: p2 -> p3 -> p4 plus the b1 follow-up
    // yields one more play than p2 + b2 plus that same b1. Protection of an
    // unthreatened b2 must not erase the extra established play.
    let state = expert_replay_p4v0s9().state_at_turn(9).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let analysis = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    let four = Action::Clue {
        target: PlayerId::new(2),
        clue: Clue::Rank(Rank::Four),
    };
    let two = Action::Clue {
        target: PlayerId::new(3),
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
fn first_replay_final_clue_does_not_override_an_available_play() {
    // Human-reviewed p4v0s415 turn 45: Alice can advance p4 -> p5 herself.
    // The final-clue-over-idle-discard preference must not override a play.
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s415-before-turn27-revision.json"
    ))
    .unwrap();
    let state = fixture.state_at_turn(44).unwrap();
    let analysis = crate::analyze_position(
        &state.view_for(PlayerId::new(0)).unwrap(),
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
                    target: PlayerId::new(2),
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
    let mut unfunded = state.view_for(PlayerId::new(0)).unwrap();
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
fn first_replay_playable_five_save_does_not_eject() {
    // Human-reviewed p4v0s415 turn 34: both g5 and b5 play immediately;
    // choosing rank over color therefore does not forgo a play (RCE premise).
    // https://hanabi.github.io/extras/ejections/#the-rank-choice-ejection-with-a-number-2-or-a-number-5-rce
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s415-before-turn27-revision.json"
    ))
    .unwrap();
    let before = fixture.state_at_turn(33).unwrap();
    let d = LogicalDeductions::new(before.view_for(PlayerId::new(1)).unwrap()).unwrap();
    assert!(h_group_clue_candidates(&d, HGroupProfile::Max).iter().any(
        |candidate| candidate.action
            == Action::Clue {
                target: PlayerId::new(0),
                clue: Clue::Rank(Rank::Five)
            }
    ));
    let state = fixture.state_at_turn(34).unwrap();
    for observer in 0..4 {
        let d = LogicalDeductions::new(state.view_for(PlayerId::new(observer)).unwrap()).unwrap();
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
fn fifth_replay_burn_preserves_the_final_playing_clock() {
    // p4v0s1 turn 48: y5, g4 and g5 are known; all needed cards are held.
    // https://hanabi.github.io/level-8/#burning-end-game-stalling
    let state = historical_replay_p4v0s1().state_at_turn(47).unwrap();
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
fn fifth_replay_fully_clued_endgame_clues_are_all_burns() {
    // Human-reviewed p4v0s1 turn 48: even a new collateral touch cannot
    // communicate another needed play after every remaining play is clued.
    let state = historical_replay_p4v0s1_before_turn11()
        .state_at_turn(47)
        .unwrap();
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
            let d =
                LogicalDeductions::new(after.view_for(PlayerId::new(observer)).unwrap()).unwrap();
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
fn fifth_replay_clues_the_last_missing_connector_before_surplus_discard() {
    // Reviewed p4v0s1 turn 46: g3/g4 are visible; Bob knows his own g5.
    // Seven tokens already fund the remaining clues. No draw is required.
    let state = historical_replay_p4v0s1_before_turn11()
        .state_at_turn(45)
        .unwrap();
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
            target: PlayerId::new(2),
            clue: Clue::Rank(Rank::Three)
        }
    );
}

#[test]
fn fifth_replay_bluffs_through_the_givers_known_green_four() {
    // p4v0s1 turn 35: green to Bob goes through Cathy's already-known g4.
    // https://hanabi.github.io/level-11/#bluffs-through-already-clued-cards
    let state = historical_replay_p4v0s1_before_turn11()
        .state_at_turn(34)
        .unwrap();
    let d = LogicalDeductions::new(state.view_for(state.current_player()).unwrap()).unwrap();
    let green = Action::Clue {
        target: PlayerId::new(1),
        clue: Clue::Suit(Suit::Green),
    };
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let own = infer_h_group(&d, HGroupProfile::Max);
    assert!(super::super::interpretation::bluff_focus_is_one_away(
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
    let (line, evidence) = super::super::symbolic_line::project_h_group_projection(
        d.view(),
        HGroupProfile::Max,
        green,
        4,
        &crate::AnalysisControl::default(),
    )
    .unwrap();
    let after = historical_replay_p4v0s1_before_turn11()
        .state_at_turn(36)
        .unwrap();
    let bob = LogicalDeductions::new(after.view_for(PlayerId::new(1)).unwrap()).unwrap();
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
fn fifth_replay_bluff_interrupts_an_ordinary_clued_play() {
    let fixture = historical_replay_p4v0s1_before_turn11();
    let state = fixture.state_at_turn(21).unwrap();
    let d = LogicalDeductions::new(state.view_for(state.current_player()).unwrap()).unwrap();
    let action = Action::Clue {
        target: PlayerId::new(0),
        clue: Clue::Rank(Rank::Four),
    };
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let replay = replay_h_group(&d, HGroupProfile::Max);
    // Donald's already-promised p3 is a truthful connector, not a reason
    // to Bluff a second copy out of Cathy.
    assert!(super::super::bluff::bluff_connector_is_promised(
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
    assert!(super::super::decision::can_park_surplus_five(
        d.view(),
        &inferred
    ));
    let mut unfunded = d.view().clone();
    unfunded.clue_tokens = 0;
    assert!(!super::super::decision::can_park_surplus_five(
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
    let (line, evidence) = super::super::symbolic_line::project_h_group_projection(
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
    let after = fixture.state_at_turn(22).unwrap();
    let cathy = LogicalDeductions::new(after.view_for(PlayerId::new(2)).unwrap()).unwrap();
    assert_eq!(
        select_h_group_action(&cathy, HGroupProfile::Max),
        Some(Action::Play(CardId::new(25)))
    );
    let resolved = fixture.state_at_turn(23).unwrap();
    let alice = LogicalDeductions::new(resolved.view_for(PlayerId::new(0)).unwrap()).unwrap();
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
fn fifth_replay_demonstrated_bluff_eliminates_older_good_touch_duplicates() {
    // p4v0s1 turn 24, after the reviewed g2 Bluff: Cathy's saved 2
    // cannot duplicate it. This is Good Touch, not physical card counting.
    let resolved = historical_replay_p4v0s1_before_turn11()
        .state_at_turn(23)
        .unwrap();
    let cathy = LogicalDeductions::new(resolved.view_for(PlayerId::new(2)).unwrap()).unwrap();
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

#[test]
fn reviewed_pending_finesse_still_blocks_a_queued_bluff() {
    // p4v0s415 turn 3: Donald owes the blind play for Alice's yellow card.
    let fixture = reviewed_rank_three_branch_p4v0s415();
    let state = fixture.state_at_turn(2).unwrap();
    let d = LogicalDeductions::new(state.view_for(PlayerId::new(3)).unwrap()).unwrap();
    let replay = replay_h_group(&d, HGroupProfile::Max);
    assert!(super::super::bluff::bluff_is_queued(
        &replay.pending_connections,
        PlayerId::new(3),
        None,
    ));
}

/// Human-reviewed p4v0s1 turn 14: purple to Alice initiates the two
/// immediate blind plays (Cathy's g1, Donald's r1), not a 5 Color Ejection.
/// <https://hanabi.github.io/level-15/#the-double-bluff>
#[test]
fn fifth_replay_purple_double_bluff_is_admitted() {
    let fixture = historical_replay_p4v0s1_before_turn11();
    let state = fixture.state_at_turn(13).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let deductions = LogicalDeductions::new(view.clone()).unwrap();
    let action = Action::Clue {
        target: PlayerId::new(0),
        clue: Clue::Suit(Suit::Purple),
    };
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    for turn in 14..=16 {
        let after = fixture.state_at_turn(turn).unwrap();
        for player in 0..4 {
            let d = LogicalDeductions::new(after.view_for(PlayerId::new(player)).unwrap()).unwrap();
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
        super::super::clue_outcome::scheduled_clue_outcome(&view, HGroupProfile::Max, candidate)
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
                    target: PlayerId::new(2),
                    clue: Clue::Suit(Suit::Red),
                }
        })
        .unwrap();
    let red_outcome =
        super::super::clue_outcome::scheduled_clue_outcome(&view, HGroupProfile::Max, red).unwrap();
    assert_eq!(red_outcome.clue_efficiency, 2);
    assert_eq!(outcome.clue_efficiency, 3);
    assert!(candidate.value.total() > red.value.total());
    let (line, evidence) = super::super::symbolic_line::project_h_group_projection(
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
fn fifth_replay_double_bluff_keeps_observer_relative_focus_domains() {
    let state = historical_replay_p4v0s1_before_turn11()
        .state_at_turn(16)
        .unwrap();
    for (player, ranks) in [
        (0, vec![Rank::Five]),
        (1, vec![Rank::Four, Rank::Five]),
        (2, vec![Rank::Five]),
        (3, vec![Rank::Three, Rank::Four, Rank::Five]),
    ] {
        let source = state.view_for(PlayerId::new(player)).unwrap();
        let (d, r) = PerspectiveProjector::new(&source, HGroupProfile::Max)
            .project(PlayerId::new(0), PerspectiveDepth::NestedRecipients)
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

#[test]
fn reviewed_finessed_red_three_cannot_be_promised_by_a_later_three_clue() {
    // User ruling, p4v0s415 #12 (Donald to act): Bob's #7 red clue was a
    // play clue and the red card got negative 3 from Bob's #11 3 clue, so it
    // is red 4. Red 3 must come from Cathy's visible unclued red 3, which is
    // finessed; Cathy's red 2 on #12 answers that red clue, not the 3 clue.
    // Donald's 3 in slot 1 is therefore blue 3, not red 3.
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    let state = fixture.state_at_turn(11).unwrap();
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
    let view = state.view_for(PlayerId::new(3)).unwrap();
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
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    let state = fixture.state_at_turn(11).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let deductions = LogicalDeductions::new(view.clone()).unwrap();
    let mut inferred = infer_h_group(&deductions, HGroupProfile::Max);
    let ordered = ordered_playable_cards(&view, &inferred, HGroupProfile::Max);
    for card in [CardId::new(13), CardId::new(18)] {
        assert_eq!(
            super::super::decision::semantic_play_order(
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
            super::super::decision::semantic_play_order(
                &view,
                &inferred,
                HGroupProfile::Max,
                card,
                &ordered
            )
            .is_some()
        );
    }
    let state = fixture.state_at_turn(9).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let (_, projection) = crate::SupportedConvention::HGroup(HGroupProfile::Max)
        .project_symbolic_projection(
            &view,
            Action::Clue {
                target: PlayerId::new(3),
                clue: Clue::Rank(Rank::Three),
            },
            32,
            &crate::AnalysisControl::default(),
        )
        .unwrap();
    let donald = projection
        .steps
        .iter()
        .find(|step| step.projected.actor == PlayerId::new(3))
        .unwrap();
    assert_eq!(donald.projected.action, Action::Play(CardId::new(18)));
}

#[test]
fn demonstrated_yellow_layer_is_shared_across_observer_projections() {
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    for turn in [4, 8, 11, 12] {
        let state = fixture.state_at_turn(turn).unwrap();
        for observer in 0..4 {
            let view = state.view_for(PlayerId::new(observer)).unwrap();
            let (d, r) = PerspectiveProjector::new(&view, HGroupProfile::Max)
                .project(PlayerId::new(0), PerspectiveDepth::NestedRecipients)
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
                    connection.actor == PlayerId::new(3)
                        && connection.focus == CardId::new(2)
                        && connection.expected == Card::new(Suit::Yellow, Rank::One)
                }),
                "the public y1 obligation must remain assigned to Donald"
            );
        }
    }
    let state = fixture.state_at_turn(11).unwrap();
    let view = state.view_for(PlayerId::new(3)).unwrap();
    let outcome = super::super::symbolic_line::project_h_group_line(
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

/// Reviewed fixture opening, alternative clue: a blank in Alice's hand is
/// not evidence that Bob lacks a visible external b3 connector. This tests
/// projection uncertainty, not the optimality of an invented continuation.
#[test]
fn fifth_opening_charm_projection_excludes_the_clue_givers_hand() {
    let state = historical_replay_p4v0s1().state_at_turn(0).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let d = LogicalDeductions::new(view.clone()).unwrap();
    let action = Action::Clue {
        target: PlayerId::new(2),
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
        super::super::symbolic_line::project_h_group_line(&view, HGroupProfile::Max, action, 32);
    // The giver cannot intend a connection through their own hidden cards.
    // The Charm's b1 is therefore a supported play, not an unknown branch.
    assert!(outcome.actions >= 2);
    assert!(outcome.score_gain >= 1);
    let mut after = state.clone();
    after.apply(action).unwrap();
    let bob = LogicalDeductions::new(after.view_for(PlayerId::new(1)).unwrap()).unwrap();
    assert!(
        infer_h_group(&bob, HGroupProfile::Max)
            .signals
            .iter()
            .any(|s| s.kind == HGroupMoveKind::Charm)
    );
}

#[test]
fn reviewed_yellow_play_is_not_a_redundant_invisible_alternative() {
    let state = expert_replay_p4v0s2().state_at_turn(7).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    // User-reviewed p4v0s2 turn 8: y1 is new information even though Bob
    // already has g2 to play; loading the hand is strategy, not illegality.
    let d = LogicalDeductions::new(view).unwrap();
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let yellow = candidates
        .iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: PlayerId::new(1),
                    clue: Clue::Suit(Suit::Yellow),
                }
        })
        .unwrap();
    assert!(yellow.immediate_play());
    assert_eq!(yellow.move_kind(), Some(HGroupMoveKind::PlayClue));
    let blue = candidates
        .iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: PlayerId::new(0),
                    clue: Clue::Suit(Suit::Blue),
                }
        })
        .unwrap();
    assert!(
        yellow.score() < blue.score(),
        "give idle Alice an action rather than loading Bob"
    );
}

/// User-reviewed p4v0s2 turn 8: Cathy supplies b2 behind a playable r1
/// layer. Alice needs only b1 + b3, so 4s to Bob cannot be a 4 Charm.
/// <https://hanabi.github.io/level-23/#the-4-charm>
#[test]
fn third_replay_four_charm_counts_blind_plays_in_the_reactors_hand() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(7).unwrap();
    for observer in [PlayerId::new(0), PlayerId::new(3)] {
        let view = state.view_for(observer).unwrap();
        let explicit = view
            .hands
            .iter()
            .flatten()
            .filter(|card| was_clued_before(&view, view.turn, card.id))
            .map(|card| card.id)
            .collect();
        assert_eq!(
            super::super::recognition::unassigned_finesse_ranks(
                &view,
                PlayerId::new(3),
                PlayerId::new(0),
                Card::new(Suit::Blue, Rank::Four),
                std::array::from_fn(|suit| u8::try_from(view.play_stacks[suit].len()).unwrap()),
                &explicit,
                view.turn,
            ),
            2
        );
    }
    let deductions =
        LogicalDeductions::new(state.view_for(state.current_player()).unwrap()).unwrap();
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    for clue in [Clue::Rank(Rank::Four), Clue::Suit(Suit::Blue)] {
        let action = Action::Clue {
            target: PlayerId::new(1),
            clue,
        };
        assert!(
            !candidates
                .iter()
                .any(|candidate| candidate.action == action)
        );
        let mut after = state.clone();
        after.apply(action).unwrap();
        let d = LogicalDeductions::new(after.view_for(PlayerId::new(0)).unwrap()).unwrap();
        let replay = replay_h_group(&d, HGroupProfile::Max);
        assert!(
            !replay
                .signals
                .iter()
                .any(|signal| signal.turn == 7 && signal.kind == HGroupMoveKind::Charm)
        );
    }
}

/// Slot-selection invariants using the reviewed p4v0s415 turn-35 notes.
/// <https://hanabi.github.io/level-18/#the-elimination-finesse>
#[test]
fn elimination_finesse_slot_selection_respects_notes_and_chop_moves() {
    let fixture = reviewed_rank_three_branch_p4v0s415();
    let state = fixture.state_at_turn(34).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let deductions = LogicalDeductions::new(view).unwrap();
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    let actor = PlayerId::new(1);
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
    let fixture = reviewed_rank_three_branch_p4v0s415();
    let state = fixture.state_at_turn(34).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let deductions = LogicalDeductions::new(view.clone()).unwrap();
    let target = PlayerId::new(3);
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
            step.actor == PlayerId::new(1)
                && step.cards == [CardId::new(6)]
                && step.expected == Card::new(Suit::Purple, Rank::Two)
        })
    }));
    let after = fixture.state_at_turn(35).unwrap();
    let owner = LogicalDeductions::new(after.view_for(PlayerId::new(1)).unwrap()).unwrap();
    assert_eq!(
        infer_h_group(&owner, HGroupProfile::Max)
            .connection
            .map(|connection| connection.card),
        Some(CardId::new(6))
    );
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Review {
    seed: String,
    reviewed_through: Option<usize>,
    continuation: String,
    profile: String,
    objective: String,
    checks: Vec<String>,
}

fn expert_reviews() -> Vec<Review> {
    serde_json::from_str(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/expert-manifest.json"
    ))
    .unwrap()
}

#[test]
fn every_expert_fixture_has_one_explicit_review_contract() {
    let manifest = expert_reviews();
    let mut registered = manifest
        .iter()
        .map(|review| format!("game-{}.json", review.seed))
        .collect::<Vec<_>>();
    registered.sort();
    assert!(
        registered.windows(2).all(|pair| pair[0] != pair[1]),
        "duplicate review contract"
    );
    let directory =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../hanabi-protocol/tests/fixtures");
    let mut fixtures = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| {
            name.starts_with("game-")
                && std::path::Path::new(name)
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
        })
        .collect::<Vec<_>>();
    fixtures.sort();
    assert_eq!(
        registered, fixtures,
        "new fixtures must declare their review boundary"
    );
}

fn assert_expert_replay_matches_engine(seed: &str, replay: &HanabiLiveReplay) {
    let manifest = expert_reviews();
    assert_eq!(
        manifest.iter().filter(|review| review.seed == seed).count(),
        1
    );
    let review = manifest.iter().find(|review| review.seed == seed).unwrap();
    let profile = review.profile.parse().unwrap();
    assert_eq!(review.checks, ["legality", "reviewed-action-parity"]);
    assert_eq!(
        review.continuation,
        if review.reviewed_through.is_some() {
            "engine-generated"
        } else {
            "human-reviewed"
        }
    );
    replay.replay().expect("entire fixture remains rules-legal");
    let through = review.reviewed_through.unwrap_or(replay.actions.len());
    assert!(through > 0 && through <= replay.actions.len());
    eprintln!(
        "{seed}: reviewed action parity {through}/{} moves; suffix provenance: {}",
        replay.actions.len(),
        review.continuation
    );
    for turn in 0..u32::try_from(through).expect("replay fits in u32") {
        let profiling = std::env::var_os("HANABI_PROFILE_REPLAY").is_some();
        let started = std::time::Instant::now();
        if profiling {
            crate::test_profile::start();
        }
        let state = replay.state_at_turn(turn).expect("fixture prefix is legal");
        let actor = state.current_player();
        let view = state.view_for(actor).expect("current player has a view");
        let analysis = crate::analyze_position(
            &view,
            crate::SupportedConvention::HGroup(profile),
            crate::PlannerConfig {
                objective: review.objective.parse().unwrap(),
                ..crate::PlannerConfig::default()
            },
        )
        .unwrap_or_else(|error| {
            panic!(
                "fixture position at move {} is analyzable: {error}",
                turn + 1
            )
        });
        let expected = replay_action_at_turn(replay, turn);
        if profiling {
            crate::test_profile::finish(seed, turn + 1, started.elapsed());
        }
        if analysis.planner.best_action == expected {
            continue;
        }
        let link = hanabi_protocol::replay_link(replay, usize::try_from(turn).unwrap() + 1)
            .unwrap_or_else(|error| format!("Replay link generation failed: {error}"));
        let review = format!(
            "{seed}, Hanab Live turn {} ({}):\nFixture: {expected:?}\nEngine: {:?}\nReplay: {link}",
            turn + 1,
            replay.players[actor.index()],
            analysis.planner.best_action,
        );
        // Print before the large diagnostics so the review link is easy to find.
        eprintln!("{review}");
        let deductions = LogicalDeductions::new(view).expect("fixture position is logical");
        let clue_candidates = h_group_clue_candidates(&deductions, profile);
        let replay = replay_h_group(&deductions, profile);
        let admitted = clue_candidates
            .iter()
            .map(|candidate| candidate.action)
            .collect::<Vec<_>>();
        let rejected = h_group_rejected_clues_from_replay(&deductions, profile, &replay, &admitted);
        let inferences = infer_h_group(&deductions, profile);
        assert_eq!(
            analysis.planner.best_action,
            expected,
            "{review}\nengine disagrees at move {}; planner comparisons: {:#?}; planner candidates: {:#?}; convention candidates: {clue_candidates:#?}; rejected clues: {rejected:#?}; inferences: {inferences:#?}",
            turn + 1,
            analysis.planner.comparisons,
            analysis.planner.root_actions,
        );
    }
}

/// The active fixture contains the user-reviewed continuation through turn 46.
#[test]
fn first_expert_replay_reviewed_prefix_matches_engine() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .expect("active replay is valid");
    replay.replay().expect("reviewed continuation is legal");
    assert_expert_replay_matches_engine("p4v0s415", &replay);
}

#[test]
fn first_replay_three_bluff_does_not_chop_move_recipient_cards() {
    // Human-reviewed p4v0s415 turn 30 is a 3 Bluff, not a Trash Chop Move.
    // #18's historical rank-3 promise cannot account for p3 after #18 played b3.
    // https://hanabi.github.io/level-13/#the-3-bluff
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s415-before-turn27-revision.json"
    ))
    .unwrap();
    for turn in [30, 31, 39] {
        let state = fixture.state_at_turn(turn).unwrap();
        for observer in 0..4 {
            let deductions =
                LogicalDeductions::new(state.view_for(PlayerId::new(observer)).unwrap()).unwrap();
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
fn first_replay_turn_thirty_one_bluff_keeps_secured_duplicate_playable() {
    // Reviewed p4v0s415 turn 31: Cathy blind-plays g4 although Alice's
    // other g4 is already secured. Both p2s are visible in Bob's hand.
    // https://hanabi.github.io/level-13/#the-3-bluff
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s415-before-turn27-revision.json"
    ))
    .unwrap();
    let state = fixture.state_at_turn(30).unwrap();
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
fn first_replay_resolved_three_bluff_does_not_create_hesitation_play() {
    // Branch from reviewed p4v0s415 turn 30. A disconnected g4 establishes
    // a 3 Bluff; Donald can discard while his saved 3 remains unplayable.
    // This asserts interpretation, not that the alternative is optimal.
    // https://hanabi.github.io/level-13/#the-3-bluff
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s415-before-turn27-revision.json"
    ))
    .unwrap();
    let mut state = fixture.state_at_turn(29).unwrap();
    for action in [
        Action::Clue {
            target: PlayerId::new(3),
            clue: Clue::Rank(Rank::Three),
        },
        Action::Play(CardId::new(32)),
        Action::Discard(CardId::new(21)),
    ] {
        state.apply(action).unwrap();
    }
    let deductions = LogicalDeductions::new(state.view_for(PlayerId::new(0)).unwrap()).unwrap();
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
fn first_replay_move_thirty_bluff_must_not_touch_played_purple_one() {
    // User-reviewed p4v0s415 turn 30: purple would newly touch Donald's
    // p3 #33 AND p1 #26, although p1 #19 already played on turn 21.
    // https://hanabi.github.io/beginner/good-touch-principle/
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s415-before-turn27-revision.json"
    ))
    .unwrap();
    let state = fixture.state_at_turn(29).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    assert_eq!(view.play_stacks[Suit::Purple.index()].len(), 1);
    assert_eq!(
        view.identity(CardId::new(26)),
        Some(Card::new(Suit::Purple, Rank::One))
    );
    let deductions = LogicalDeductions::new(view).unwrap();
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let clue = |clue| Action::Clue {
        target: PlayerId::new(3),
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
fn first_replay_move_eight_keeps_a_loaded_clue_in_superposition() {
    let fixture = reviewed_rank_three_branch_p4v0s415();
    let state = fixture.state_at_turn(7).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Donald has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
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
fn first_replay_move_ten_admits_the_direct_rank_three_play_clue() {
    let fixture = reviewed_rank_three_branch_p4v0s415();
    let state = fixture.state_at_turn(9).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Bob has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let expected = Action::Clue {
        target: PlayerId::new(3),
        clue: Clue::Rank(Rank::Three),
    };
    let hazard = prospective_clue_hazard(
        deductions.view(),
        HGroupProfile::Max,
        PlayerId::new(3),
        CardId::new(18),
        Clue::Rank(Rank::Three),
        &[CardId::new(18)],
        true,
    );
    let mut after = state.clone();
    after
        .apply(expected)
        .expect("rank 3 is a legal game action");
    let recipient_view = after.view_for(PlayerId::new(3)).expect("Donald has a view");
    let recipient_deductions = LogicalDeductions::new(recipient_view).expect("logical view");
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
fn first_replay_move_seven_is_a_fix_of_the_promised_red_one() {
    let fixture = reviewed_rank_three_branch_p4v0s415();
    let before = fixture.state_at_turn(6).expect("fixture prefix is legal");
    let before_view = before
        .view_for(before.current_player())
        .expect("Cathy has a view");
    let before_deductions = LogicalDeductions::new(before_view).expect("logical view");
    let before_replay = replay_h_group(&before_deductions, HGroupProfile::Max);
    let after = fixture.state_at_turn(7).expect("fixture clue is legal");
    for observer in [PlayerId::new(0), PlayerId::new(3)] {
        let after_view = after.view_for(observer).expect("observer has a view");
        let after_deductions = LogicalDeductions::new(after_view).expect("logical view");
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

#[test]
fn second_expert_replay_matches_engine() {
    assert_expert_replay_matches_engine("p4v0s9", &expert_replay_p4v0s9());
}

#[test]
fn second_replay_move_fourteen_admits_blue_to_donald() {
    let fixture = expert_replay_p4v0s9();
    let state = fixture.state_at_turn(13).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Bob has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let action = Action::Clue {
        target: PlayerId::new(3),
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
        PlayerId::new(3),
        focus,
        Clue::Suit(Suit::Blue),
        &touched,
        false,
    );
    let signals = prospective_team_clue_signal_kinds(
        deductions.view(),
        HGroupProfile::Max,
        PlayerId::new(3),
        Clue::Suit(Suit::Blue),
        &touched,
    );
    let recipient_signals = prospective_clue_signal_kinds(
        deductions.view(),
        HGroupProfile::Max,
        PlayerId::new(3),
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
fn second_replay_move_seventeen_excludes_the_promised_purple_two() {
    let fixture = expert_replay_p4v0s9();
    let state = fixture.state_at_turn(16).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Alice has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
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
fn third_expert_replay_matches_engine() {
    assert_expert_replay_matches_engine("p4v0s2", &expert_replay_p4v0s2());
}

#[test]
fn third_replay_two_new_duplicate_fours_still_violate_good_touch() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(38).expect("fixture prefix is legal");
    let deductions = LogicalDeductions::new(
        state
            .view_for(state.current_player())
            .expect("Cathy has a view"),
    )
    .expect("valid deductions");
    let rank_four = Action::Clue {
        target: PlayerId::new(0),
        clue: Clue::Rank(Rank::Four),
    };

    assert!(
        !h_group_clue_candidates(&deductions, HGroupProfile::Max)
            .iter()
            .any(|candidate| candidate.action == rank_four),
        "two newly touched copies would both look like future plays, so accounting for every physical copy does not excuse Good Touch",
    );
}

#[test]
fn fourth_expert_replay_matches_engine() {
    assert_expert_replay_matches_engine("p4v0s3", &expert_replay_p4v0s3());
}

#[test]
fn fifth_replay_move_one_prefers_protecting_bottom_deck_risk() {
    let fixture = historical_replay_p4v0s1();
    let state = fixture.state_at_turn(0).expect("initial position is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Alice has a view");
    let deductions = LogicalDeductions::new(view).expect("initial position is logical");
    let rank_three = Action::Clue {
        target: PlayerId::new(3),
        clue: Clue::Rank(Rank::Three),
    };
    let purple = Action::Clue {
        target: PlayerId::new(3),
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
fn fifth_replay_move_four_recognizes_the_visible_blue_continuation() {
    let fixture = historical_replay_p4v0s1();
    let state = fixture.state_at_turn(3).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Donald has a view");
    let deductions = LogicalDeductions::new(view).expect("position is logical");
    let clue = Clue::Rank(Rank::Four);
    let action = Action::Clue {
        target: PlayerId::new(2),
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
        PlayerId::new(2),
        clue,
        &touched,
    );
    let primary = prospective_clue_primary_interpretation(
        deductions.view(),
        HGroupProfile::Max,
        PlayerId::new(2),
        clue,
        &touched,
    );
    let hazard = prospective_clue_hazard(
        deductions.view(),
        HGroupProfile::Max,
        PlayerId::new(2),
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
fn fifth_replay_move_five_keeps_the_existing_prompt_ahead_of_a_four_charm() {
    let fixture = historical_replay_p4v0s1();
    let state = fixture.state_at_turn(4).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Alice has a view");
    let deductions = LogicalDeductions::new(view).expect("position is logical");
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
            target: PlayerId::new(2),
            clue: Clue::Suit(Suit::Yellow),
        }),
        "Alice must continue with the fixture's yellow clue; candidates={candidates:#?}",
    );
}

#[test]
fn fifth_replay_move_eleven_rejects_an_unconnected_yellow_four() {
    let fixture = historical_replay_p4v0s1();
    let state = fixture.state_at_turn(10).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Cathy has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let target = PlayerId::new(0);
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
fn fifth_replay_move_eleven_permits_discarding() {
    let fixture = historical_replay_p4v0s1();
    let state = fixture.state_at_turn(10).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Cathy has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    // PTD is permission, not a requirement to outrank every newly implemented
    // clue in the greedy rollout policy. The full replay checks move selection.
    assert!(
        ordered_h_group_actions(&deductions, HGroupProfile::Max)
            .contains(&Action::Discard(CardId::new(9))),
        "Cathy may discard instead of giving the otherwise-mandatory 5 Stall to Bob",
    );
}

#[test]
fn fourth_replay_opening_color_clue_is_a_four_charm() {
    let fixture = expert_replay_p4v0s3();
    let state = fixture.state_at_turn(0).expect("fixture prefix is legal");
    let view = state.view_for(PlayerId::new(0)).expect("Alice has a view");
    let deductions = LogicalDeductions::new(view).expect("valid deductions");
    let charm = Action::Clue {
        target: PlayerId::new(3),
        clue: Clue::Suit(Suit::Yellow),
    };
    let rank_charm = Action::Clue {
        target: PlayerId::new(3),
        clue: Clue::Rank(Rank::Four),
    };

    assert!(
        !h_group_clue_candidates(&deductions, HGroupProfile::Level(HGroupLevel::Level22))
            .iter()
            .any(|candidate| candidate.action == charm),
        "the Charm must not be available before Level 23"
    );
    assert!(
        h_group_clue_candidates(&deductions, HGroupProfile::Level(HGroupLevel::Level23))
            .iter()
            .any(|candidate| candidate.action == charm),
        "Level 23 permits a 4 Charm with either a color clue or a rank clue"
    );
    assert!(
        h_group_clue_candidates(&deductions, HGroupProfile::Level(HGroupLevel::Level23))
            .iter()
            .any(|candidate| candidate.action == rank_charm),
        "the ordinary rank form of the 4 Charm remains available"
    );

    let after_clue = fixture
        .state_at_turn(1)
        .expect("opening Charm is a legal fixture prefix");
    let deductions = LogicalDeductions::new(
        after_clue
            .view_for(PlayerId::new(1))
            .expect("Bob has a view"),
    )
    .expect("valid deductions");
    let replay = replay_h_group(&deductions, HGroupProfile::Level(HGroupLevel::Level23));
    assert!(
        replay.signals.iter().any(|signal| {
            signal.kind == HGroupMoveKind::Charm
                && signal.target == Some(PlayerId::new(1))
                && signal.cards == [CardId::new(4)]
        }),
        "the color 4 Charm must force Bob's Fourth Finesse Position: {replay:#?}"
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Level(HGroupLevel::Level23)),
        Some(Action::Play(CardId::new(4))),
        "Bob must immediately prove the Charm by blind-playing his Fourth Finesse Position",
    );
}

#[test]
fn fourth_replay_move_three_uses_the_charm_settled_prompt_without_inverting_focus() {
    let fixture = expert_replay_p4v0s3();
    let state = fixture.state_at_turn(2).expect("fixture prefix is legal");
    let deductions = LogicalDeductions::new(
        state
            .view_for(state.current_player())
            .expect("Cathy has a view"),
    )
    .expect("valid deductions");
    let rank_two = Clue::Rank(Rank::Two);
    let rank_two_touched = deductions.view().hands[3]
        .iter()
        .filter(|card| {
            card.identity
                .is_some_and(|identity| rank_two.matches(identity))
        })
        .map(|card| card.id)
        .collect::<Vec<_>>();
    assert!(
        !prospective_clue_signal_kinds(
            deductions.view(),
            HGroupProfile::Max,
            PlayerId::new(3),
            rank_two,
            &rank_two_touched,
        )
        .contains(&HGroupMoveKind::FocusInversion),
        "a 2 Save remains chop-focused; filling in the collateral yellow 2 does not invert focus",
    );

    let expected = Action::Clue {
        target: PlayerId::new(1),
        clue: Clue::Rank(Rank::Three),
    };
    assert!(
        h_group_clue_candidates(&deductions, HGroupProfile::Max)
            .iter()
            .any(|candidate| candidate.action == expected),
        "the Charm-settled yellow 4 must not block Donald's yellow-2 Prompt into Bob's yellow 3",
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(expected),
    );
}

#[test]
fn fourth_replay_move_five_uses_the_visible_reverse_prompt() {
    let fixture = expert_replay_p4v0s3();
    let before_clue = fixture.state_at_turn(4).expect("fixture prefix is legal");
    let deductions = LogicalDeductions::new(
        before_clue
            .view_for(before_clue.current_player())
            .expect("Alice has a view"),
    )
    .expect("valid deductions");
    let yellow = Action::Clue {
        target: PlayerId::new(2),
        clue: Clue::Suit(Suit::Yellow),
    };
    assert!(
        h_group_clue_candidates(&deductions, HGroupProfile::Max)
            .iter()
            .any(|candidate| candidate.action == yellow),
        "yellow 5 connects through Donald's visible, previously clued yellow 4",
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(yellow),
    );

    let after_clue = fixture.state_at_turn(5).expect("fixture clue is legal");
    let deductions = LogicalDeductions::new(
        after_clue
            .view_for(after_clue.current_player())
            .expect("Bob has a view"),
    )
    .expect("valid deductions");
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(6))),
        "the visible reverse Prompt must not create a false yellow-4 Layered Finesse in Bob's hand",
    );
}

#[test]
fn fourth_replay_move_seven_recognizes_the_accounted_yellow_trash_chop_move() {
    let fixture = expert_replay_p4v0s3();
    let state = fixture.state_at_turn(6).expect("fixture prefix is legal");
    let deductions = LogicalDeductions::new(
        state
            .view_for(state.current_player())
            .expect("Cathy has a view"),
    )
    .expect("valid deductions");
    let expected = Action::Clue {
        target: PlayerId::new(0),
        clue: Clue::Suit(Suit::Yellow),
    };
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.action == expected),
        "yellow 1-3 are played, Donald has the promised yellow 4, and Cathy has the gotten yellow 5, so Alice's yellow card is known trash: {candidates:#?}",
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(expected),
    );
}

#[test]
fn fourth_replay_move_nine_discards_the_trash_chop_move_target_off_chop() {
    let fixture = expert_replay_p4v0s3();
    let state = fixture.state_at_turn(8).expect("fixture prefix is legal");
    let deductions = LogicalDeductions::new(
        state
            .view_for(state.current_player())
            .expect("Alice has a view"),
    )
    .expect("valid deductions");
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    assert_ne!(
        inferred.chops[0],
        Some(CardId::new(2)),
        "the Trash Chop Move moved Alice's chop beyond the clued yellow trash",
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Discard(CardId::new(2))),
        "discarding off-chop known trash does not end the Early Game",
    );
}

#[test]
fn fourth_replay_move_eight_uses_the_demonstrated_charm_identity_as_a_prompt() {
    let fixture = expert_replay_p4v0s3();
    let state = fixture.state_at_turn(7).expect("fixture prefix is legal");
    let deductions = LogicalDeductions::new(
        state
            .view_for(state.current_player())
            .expect("Donald has a view"),
    )
    .expect("valid deductions");
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    assert_eq!(
        replay.cards.facts.known_identity(CardId::new(15)),
        Some(Card::new(Suit::Yellow, Rank::Four)),
        "Bob's demonstrated Charm proves the hidden clue focus is yellow 4 to Donald",
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(15))),
        "the proven yellow 4 is the visible reverse Prompt for Cathy's yellow 5",
    );
}

#[test]
fn third_replay_move_thirty_two_resolves_the_demonstrated_bluff() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(31).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Donald has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);

    assert!(
        !inferred.playable_now.contains(&CardId::new(33)),
        "Bob's purple-5 play demonstrates Alice's Bluff and cancels the competing yellow-2 Finesse: {inferred:#?}",
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Discard(CardId::new(14))),
    );
}

#[test]
fn third_replay_green_four_counterfactual_prefers_rank_four_to_bob() {
    let mut fixture = expert_replay_p4v0s2();
    // Preserve the deck multiset while making Alice's ambiguous rank-4 card
    // green rather than yellow.
    fixture.deck.swap(2, 39);
    let state = fixture.state_at_turn(30).expect("fixture prefix is legal");
    let view = state.view_for(PlayerId::new(2)).expect("Cathy has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let rank_two = Action::Clue {
        target: PlayerId::new(0),
        clue: Clue::Rank(Rank::Two),
    };
    let rank_four = Action::Clue {
        target: PlayerId::new(1),
        clue: Clue::Rank(Rank::Four),
    };
    let candidate = |action| {
        candidates
            .iter()
            .find(|candidate| candidate.action == action)
            .expect("both comparison clues are convention-valid")
    };

    assert!(candidate(rank_four).action_coverage() > candidate(rank_two).action_coverage());
    assert!(candidate(rank_four).score() > candidate(rank_two).score());
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(rank_four),
    );
}

#[test]
fn third_replay_declined_rank_four_resolves_alices_card_as_yellow_four() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(36).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("current player has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let baseline_domain = || {
        super::super::inverse_planning::baseline(|| {
            let ordinary = replay_h_group(&deductions, HGroupProfile::Max);
            assert_eq!(ordinary.strategic_deductions, []);
            convention_card_inferences(&deductions, &ordinary)
                .into_iter()
                .find(|note| note.card == CardId::new(2))
                .unwrap()
                .identities
        })
    };
    let ordinary_domain = baseline_domain();
    assert!(ordinary_domain.contains(Card::new(Suit::Green, Rank::Four)));
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    assert!(
        replay
            .strategic_deductions
            .iter()
            .any(|proof| proof.card == CardId::new(2)
                && proof.checked_assignments > 1
                && proof.witnesses.len() > 1
                && proof.is_valid()),
        "the exact note must have joint-hand evidence, not a one-world shortcut"
    );
    let inferred = infer_h_group_from_replay(&deductions, replay.clone(), HGroupProfile::Max);
    let yellow_four = Card::new(Suit::Yellow, Rank::Four);
    let card = inferred
        .cards
        .iter()
        .find(|card| card.card == CardId::new(2))
        .expect("Alice still holds card #2");

    assert_eq!(card.identities, IdentitySet::singleton(yellow_four));
    assert!(inferred.playable_now.contains(&CardId::new(2)));
    assert_eq!(
        baseline_domain(),
        ordinary_domain,
        "strategic conclusions must not contaminate lower-order counterfactual queries"
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(2))),
    );
}

#[test]
fn third_replay_counterfactual_yellow_line_is_not_interrupted_by_an_early_save() {
    // Human-reviewed alternative to Donald's red clue on Hanab Live turn 36.
    // This is a counterfactual branch, not a change to the expert replay.
    let mut fixture = expert_replay_p4v0s2();
    fixture.deck.swap(2, 39);
    let state = fixture.state_at_turn(35).expect("legal reviewed prefix");
    let view = state
        .view_for(PlayerId::new(3))
        .expect("Donald's legal view");
    let root = Action::Clue {
        target: PlayerId::new(1),
        clue: Clue::Suit(Suit::Yellow),
    };
    let (outcome, evidence) = super::super::symbolic_line::project_h_group_projection(
        &view,
        HGroupProfile::Max,
        root,
        4,
        &crate::AnalysisControl::default(),
    )
    .expect("unlimited analysis");
    // Donald's short forecast of Alice may have her clue Bob's red 5 before
    // Cathy's yellow 5. Either way she clues a card to play, and Bob plays.
    // It must not have her spend the token on an unneeded Save of green 5.
    let actions = evidence
        .steps
        .iter()
        .map(|step| step.projected.action)
        .collect::<Vec<_>>();
    let save = Action::Clue {
        target: PlayerId::new(1),
        clue: Clue::Rank(Rank::Five),
    };
    assert_eq!(actions[0], root);
    assert!(matches!(actions[1], Action::Clue { .. }) && actions[1] != save);
    assert!(matches!(actions[2], Action::Play(_)), "{evidence:#?}");
    assert!(!actions.contains(&save), "{evidence:#?}");
    assert_eq!(outcome.strikes, 0);

    // On her own turn, Alice continues as reviewed: yellow to Cathy, after
    // which Bob plays yellow 4 and Cathy plays yellow 5.
    let mut state = state;
    state.apply(root).expect("legal counterfactual clue");
    let analysis = crate::analyze_position(
        &state.view_for(PlayerId::new(0)).unwrap(),
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    let yellow = Action::Clue {
        target: PlayerId::new(2),
        clue: Clue::Suit(Suit::Yellow),
    };
    assert_eq!(analysis.planner.best_action, yellow);
    let line = analysis
        .planner
        .root_actions
        .iter()
        .find(|candidate| candidate.action == yellow)
        .unwrap();
    assert_eq!(
        line.projection
            .steps
            .iter()
            .take(3)
            .map(|step| step.projected.action)
            .collect::<Vec<_>>(),
        [
            yellow,
            Action::Play(CardId::new(28)),
            Action::Play(CardId::new(38)),
        ]
    );
}

#[test]
fn third_replay_counterfactual_finesse_checks_the_rest_of_alices_hand() {
    // p4v0s2, turn 36: changing the focal card alone is insufficient. A
    // different newest card in Alice's hand changes yellow to Bob's reading.
    super::super::inverse_planning::baseline(|| {
        let mut fixture = expert_replay_p4v0s2();
        fixture.deck.swap(2, 39);
        let interpretation = |fixture: &HanabiLiveReplay| {
            let state = fixture.state_at_turn(35).unwrap();
            let view = state.view_for(PlayerId::new(3)).unwrap();
            super::super::prospective_clue_primary_interpretation(
                &view,
                HGroupProfile::Max,
                PlayerId::new(1),
                Clue::Suit(Suit::Yellow),
                &[CardId::new(28)],
            )
            .unwrap()
            .focus_identities
        };
        let ordinary = interpretation(&fixture);
        fixture.deck.swap(36, 39);
        let interfering = interpretation(&fixture);
        assert_eq!(
            ordinary,
            IdentitySet::singleton(Card::new(Suit::Yellow, Rank::Four))
        );
        assert!(interfering.contains(Card::new(Suit::Yellow, Rank::Five)));
        assert_ne!(ordinary, interfering);
    });
}

#[test]
fn third_replay_gentlemans_discard_does_not_delay_an_immediate_five_refund() {
    // Counterfactual p4v0s2 turn 36: Bob can transfer y4 to Alice's newest
    // card, but playing it lets Cathy finish yellow immediately. The token
    // from the transfer is not a benefit over that already-funded sequence.
    super::super::inverse_planning::baseline(|| {
        let mut fixture = expert_replay_p4v0s2();
        fixture.deck.swap(2, 39);
        fixture.deck.swap(36, 39);
        let mut state = fixture.state_at_turn(35).unwrap();
        state
            .apply(Action::Clue {
                target: PlayerId::new(1),
                clue: Clue::Rank(Rank::Four),
            })
            .unwrap();
        state
            .apply(Action::Clue {
                target: PlayerId::new(2),
                clue: Clue::Suit(Suit::Yellow),
            })
            .unwrap();
        let d = LogicalDeductions::new(state.view_for(PlayerId::new(1)).unwrap()).unwrap();
        assert_eq!(
            select_h_group_action(&d, HGroupProfile::Max),
            Some(Action::Play(CardId::new(28)))
        );
    });
}

#[test]
fn third_replay_move_thirty_one_does_not_defer_a_one_for_one_play_clue() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(30).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Cathy has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");

    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Rank(Rank::Two),
        }),
        "an ordinary direct Play Clue must not be treated as a multi-action line merely because later inverse planning can resolve Alice's old rank-4 clue",
    );
}

#[test]
fn third_replay_move_thirty_six_prefers_occupying_play_over_save() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(35).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Donald has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    assert!(
        !replay.cards.already_playing.contains(&CardId::new(34))
            && !replay.pending_connections.iter().any(|connection| {
                connection.actor == PlayerId::new(1)
                    && replay.pending_connections.is_active(connection)
            }),
        "Bob has no pre-existing play obligation before Donald's clue: {replay:#?}",
    );
    let five = Action::Clue {
        target: PlayerId::new(1),
        clue: Clue::Rank(Rank::Five),
    };
    let red = Action::Clue {
        target: PlayerId::new(1),
        clue: Clue::Suit(Suit::Red),
    };
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let candidate = |action| {
        candidates
            .iter()
            .find(|candidate| candidate.action == action)
            .expect("both ordinary clues remain convention-valid")
    };

    assert!(candidate(five).is_save() && !candidate(five).immediate_play());
    assert!(candidate(red).immediate_play() && !candidate(red).is_save());
    assert!(
        candidate(red).score() > candidate(five).score(),
        "red occupies Bob with red 5, postponing any discard of his green-5 chop; red={:#?}; five={:#?}",
        candidate(red),
        candidate(five),
    );
}

#[test]
/// User review (2026-12-10): at 1 clue, Donald discards first. Alice then
/// clues yellow to Cathy, Bob plays his 3-clued green 3, Cathy plays yellow
/// 5, and Donald gives green to Bob, finishing at #46. Cluing green first
/// finishes at #47.
fn third_replay_move_forty_discards_before_the_green_finesse() {
    let fixture = historical_replay_p4v0s2_before_turn39();
    let state = fixture.state_at_turn(39).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Donald has a view");
    let target = PlayerId::new(1);
    let clue = Clue::Suit(Suit::Green);
    let touched = view.hands[target.index()]
        .iter()
        .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
        .map(|card| card.id)
        .collect::<Vec<_>>();
    let interpretation =
        prospective_clue_primary_interpretation(&view, HGroupProfile::Max, target, clue, &touched);
    let interpretation = interpretation.expect("recipient recognizes the green clue");
    assert_eq!(interpretation.kind, HGroupClueKind::Play);
    assert_eq!(interpretation.focus, CardId::new(23));
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Discard(CardId::new(21))),
        "discarding first finishes a turn sooner; candidates={candidates:#?}",
    );
    let finished = fixture
        .state_at_turn(46)
        .expect("the reviewed line is legal");
    assert_eq!(finished.score(), 25);
}

#[test]
fn third_replay_final_green_line_remains_committed_before_the_last_clue() {
    let after_clue = p4v0s2_green_line_branch(1);
    let after_clue_view = after_clue
        .view_for(PlayerId::new(0))
        .expect("Alice has a view after the clue");
    let after_clue_deductions =
        LogicalDeductions::new(after_clue_view).expect("Alice's view is logical");
    let after_clue_replay = replay_h_group(&after_clue_deductions, HGroupProfile::Max);
    let clue_turn = after_clue_deductions
        .view()
        .history
        .last()
        .expect("green clue is the latest event")
        .turn;
    let green_clue = after_clue_replay
        .clues
        .iter()
        .find(|clue| clue.turn == clue_turn)
        .expect("the green clue has an interpretation");
    assert_eq!(green_clue.focus, CardId::new(23));
    assert!(
        green_clue
            .play_identities
            .contains(Card::new(Suit::Green, Rank::Five)),
        "Bob's green 5 remains the focus: {green_clue:#?}",
    );
    assert!(
        !after_clue_replay.signals.iter().any(|signal| {
            signal.turn == clue_turn && signal.kind == HGroupMoveKind::FocusInversion
        }),
        "green 3 is the first play in the line; it does not invert focus away from green 5: {:#?}",
        after_clue_replay.signals,
    );
    assert!(
        after_clue_replay.pending_connections.iter().any(|pending| {
            pending.actor == PlayerId::new(0)
                && pending.cards.first() == Some(&CardId::new(39))
                && pending.expected == Card::new(Suit::Green, Rank::Four)
        }),
        "the green clue must initially schedule Alice's green 4: {:#?}",
        after_clue_replay.pending_connections,
    );
    let state = p4v0s2_green_line_branch(4);
    let view = state
        .view_for(state.current_player())
        .expect("Donald has a view");
    let team = TeamConventionSnapshot::new(view, HGroupProfile::Max);
    let alice = team
        .projection(PlayerId::new(0))
        .expect("Alice has a projection");
    let bob = team
        .projection(PlayerId::new(1))
        .expect("Bob has a projection");

    assert!(
        alice.replay.pending_connections.iter().any(|pending| {
            pending.actor == PlayerId::new(0)
                && pending.cards.first() == Some(&CardId::new(39))
                && pending.expected == Card::new(Suit::Green, Rank::Four)
        }),
        "Alice's executable green-4 connection must survive the later-layer discard: {:#?}",
        alice.replay.pending_connections,
    );
    assert!(
        alice.inferred.signals.iter().any(|signal| {
            signal.target == Some(PlayerId::new(0))
                && signal.cards.contains(&CardId::new(39))
                && signal.identity == Some(Card::new(Suit::Green, Rank::Four))
                && signal.kind == HGroupMoveKind::LayeredFinesse
        }),
        "Alice still owes green 4: {:#?}",
        alice.inferred,
    );
    assert!(
        bob.inferred.clues.iter().any(|clue| {
            clue.focus == CardId::new(23)
                && matches!(clue.kind, HGroupClueKind::Play | HGroupClueKind::PlayOrSave)
                && clue
                    .play_identities
                    .contains(Card::new(Suit::Green, Rank::Five))
        }),
        "Bob still owns the green-5 focus: {:#?}",
        bob.inferred,
    );
}

#[test]
fn third_replay_move_two_keeps_the_valid_but_stalled_purple_line() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(1).expect("fixture prefix is legal");
    let action = Action::Clue {
        target: PlayerId::new(0),
        clue: Clue::Suit(Suit::Purple),
    };
    let view = state
        .view_for(state.current_player())
        .expect("current player has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let bob_inferences = infer_h_group(&deductions, HGroupProfile::Max);
    let green_focus = bob_inferences
        .cards
        .iter()
        .find(|card| card.card == CardId::new(7))
        .expect("Bob retains Alice's opening green focus");
    assert!(
        green_focus
            .identities
            .contains(Card::new(Suit::Green, Rank::One))
            && green_focus
                .identities
                .contains(Card::new(Suit::Green, Rank::Two)),
        "Bob retains the correlated green-1/green-2 promise from Alice's opening clue",
    );
    let hazard = prospective_clue_hazard(
        deductions.view(),
        HGroupProfile::Max,
        PlayerId::new(0),
        CardId::new(0),
        Clue::Suit(Suit::Purple),
        &[CardId::new(0)],
        false,
    );
    assert_eq!(
        hazard, None,
        "purple to Alice is a convention-valid Layered Finesse",
    );
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let rank_two_hazard = prospective_clue_hazard(
        deductions.view(),
        HGroupProfile::Max,
        PlayerId::new(3),
        CardId::new(13),
        Clue::Rank(Rank::Two),
        &[CardId::new(13)],
        false,
    );
    let mut rank_two_state = state.clone();
    rank_two_state
        .apply(Action::Clue {
            target: PlayerId::new(3),
            clue: Clue::Rank(Rank::Two),
        })
        .expect("rank 2 is game-legal");
    let donald = LogicalDeductions::new(
        rank_two_state
            .view_for(PlayerId::new(3))
            .expect("Donald has a view"),
    )
    .expect("logical view");
    let donald_inferred = infer_h_group(&donald, HGroupProfile::Max);
    assert_eq!(
        rank_two_hazard, None,
        "rank 2 to Donald remains safe: {donald_inferred:#?}"
    );
    let purple_candidate = candidates
        .iter()
        .find(|candidate| candidate.action == action)
        .expect("purple to Alice remains a candidate");
    let rank_two_to_donald = candidates
        .iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: PlayerId::new(3),
                    clue: Clue::Rank(Rank::Two),
                }
        })
        .expect("rank 2 to Donald remains a candidate");
    let mut after = state;
    after.apply(action).expect("purple clue is game-legal");
    assert!(
        purple_candidate.score() < rank_two_to_donald.score(),
        "the valid but stalled purple line must lose to a line that advances: purple={purple_candidate:#?}, rank two={rank_two_to_donald:#?}",
    );

    let cathy_view = after.view_for(PlayerId::new(2)).expect("Cathy has a view");
    let cathy_deductions = LogicalDeductions::new(cathy_view).expect("logical view");
    let cathy_inferences = infer_h_group(&cathy_deductions, HGroupProfile::Max);
    assert!(
        !cathy_inferences.playable_now.contains(&CardId::new(11)),
        "Cathy sees Donald's purple 1 and must pass rather than blind-play her duplicate",
    );
    let donald_view = after.view_for(PlayerId::new(3)).expect("Donald has a view");
    let donald_deductions = LogicalDeductions::new(donald_view).expect("logical view");
    let donald_inferences = infer_h_group(&donald_deductions, HGroupProfile::Max);
    assert!(
        !donald_inferences.playable_now.contains(&CardId::new(14)),
        "Donald must not treat his purple 1 as the immediate continuation",
    );
}

#[test]
fn third_replay_move_two_distinguishes_bluff_from_clandestine_finesse() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(1).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("current player has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let red = Action::Clue {
        target: PlayerId::new(3),
        clue: Clue::Suit(Suit::Red),
    };
    let two = Action::Clue {
        target: PlayerId::new(3),
        clue: Clue::Rank(Rank::Two),
    };
    let blue = Action::Clue {
        target: PlayerId::new(3),
        clue: Clue::Suit(Suit::Blue),
    };
    let signal_kinds = |action| {
        let Action::Clue { target, clue } = action else {
            unreachable!();
        };
        let touched = deductions.view().hands[target.index()]
            .iter()
            .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
            .map(|card| card.id)
            .collect::<Vec<_>>();
        prospective_team_clue_signal_kinds(
            deductions.view(),
            HGroupProfile::Max,
            target,
            clue,
            &touched,
        )
    };
    let red_signals = signal_kinds(red);
    let two_signals = signal_kinds(two);
    assert!(
        red_signals.contains(&HGroupMoveKind::Bluff),
        "red to Donald is a Bluff on Cathy's purple 1: {red_signals:?}",
    );
    assert!(
        two_signals.contains(&HGroupMoveKind::ClandestineFinesse),
        "rank 2 to Donald is a Clandestine Finesse through Cathy's purple 1 and red 1: {two_signals:?}",
    );
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let candidate = |action| {
        candidates
            .iter()
            .find(|candidate| candidate.action == action)
            .expect("candidate remains convention-valid")
    };
    assert_eq!(
        (
            candidate(red).convention_connection_steps(),
            candidate(two).convention_connection_steps(),
        ),
        (Some(1), Some(2)),
        "the Bluff must supply one connector and the Clandestine Finesse two; red signals: {red_signals:?}; rank-2 signals: {two_signals:?}; candidates: {candidates:#?}",
    );
    assert_eq!(
        (
            candidate(red).convention_action_count(),
            candidate(two).convention_action_count(),
        ),
        (Some(2), Some(3)),
        "the engine must compare the Bluff as a 2-for-1 and the Clandestine Finesse as a 3-for-1",
    );
    assert!(
        candidate(two).score() > candidate(red).score(),
        "the 3-for-1 Clandestine Finesse must beat the 2-for-1 Bluff: red={:#?}; two={:#?}",
        candidate(red),
        candidate(two),
    );
    assert_eq!(
        (
            candidate(blue).convention_action_count(),
            candidate(blue).convention_connection_steps(),
        ),
        (Some(1), Some(1)),
        "the Stacked Ejection secures one blind play; protecting blue 5 does not establish blue 1-4",
    );
    assert!(
        !candidate(blue).is_urgent_save(),
        "Donald's existing green-1 obligation prevents him from discarding the blue 5",
    );
    assert!(
        candidate(two).score() > candidate(blue).score(),
        "the 3-for-1 Clandestine Finesse must beat the one-play Stacked Ejection: blue={:#?}; two={:#?}",
        candidate(blue),
        candidate(two),
    );
}

#[test]
fn third_replay_move_two_scores_rank_three_as_a_bluff_not_a_delayed_play() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(1).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("current player has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let rank_three = Action::Clue {
        target: PlayerId::new(0),
        clue: Clue::Rank(Rank::Three),
    };
    let candidate = h_group_clue_candidates(&deductions, HGroupProfile::Max)
        .into_iter()
        .find(|candidate| candidate.action == rank_three)
        .expect("rank 3 remains a legal 3 Bluff");

    assert_eq!(candidate.purpose(), CluePurpose::Advanced);
    assert_eq!(candidate.connection_steps(), 0);
    assert_eq!(candidate.convention_connection_steps(), Some(1));
    // User-reviewed: one blind play plus protection of the focused 3 is
    // 2-for-1 efficiency, not two immediately executable plays.
    assert_eq!(candidate.convention_action_count(), Some(2));
    let clandestine = h_group_clue_candidates(&deductions, HGroupProfile::Max)
        .into_iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: PlayerId::new(3),
                    clue: Clue::Rank(Rank::Two),
                }
        })
        .expect("the reviewed Reverse Clandestine Finesse remains valid");
    assert!(
        clandestine.score() > candidate.score(),
        "the 3-for-1 must beat the 2-for-1 without invented coverage or a false blue-5 deadline"
    );
    assert!(
        candidate.score() < 400,
        "a 3 Bluff gets Cathy's immediate blind play but does not promise purple 2 or make Alice's purple 3 playable: {candidate:#?}",
    );
}

#[test]
fn third_replay_yellow_to_bob_must_not_expose_critical_chop() {
    // User-reviewed p4v0s2 turn 25: y2 through Donald's y1 is still
    // possible, so Alice cannot rely on Bob playing the focused y1.
    let state = expert_replay_p4v0s2().state_at_turn(24).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let after = prospective_clue_view(
        &view,
        PlayerId::new(1),
        Clue::Suit(Suit::Yellow),
        &[CardId::new(5), CardId::new(28)],
    );
    let (d, r) = projected_h_group_replay(&after, HGroupProfile::Max, PlayerId::new(1)).unwrap();
    let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
    assert_eq!(
        inferred
            .cards
            .iter()
            .find(|card| card.card == CardId::new(5))
            .unwrap()
            .identities,
        IdentitySet::singleton(Card::new(Suit::Yellow, Rank::One))
            .union(IdentitySet::singleton(Card::new(Suit::Yellow, Rank::Two)))
    );
    assert!(!inferred.playable_now.contains(&CardId::new(5)));
    let deductions = LogicalDeductions::new(view).unwrap();
    assert!(
        !h_group_clue_candidates(&deductions, HGroupProfile::Max)
            .iter()
            .any(|c| c.action
                == Action::Clue {
                    target: PlayerId::new(1),
                    clue: Clue::Suit(Suit::Yellow)
                })
    );
}

#[test]
fn third_replay_turn_six_blue_is_a_five_color_ejection() {
    // User-reviewed p4v0s2 turn 6: Cathy ejects p2 #9 and Donald saves b5 #12.
    // https://hanabi.github.io/level-16/#the-5-color-ejection-5ce
    let state = expert_replay_p4v0s2().state_at_turn(5).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let deductions = LogicalDeductions::new(view.clone()).unwrap();
    let after = prospective_clue_view(
        &view,
        PlayerId::new(3),
        Clue::Suit(Suit::Blue),
        &[CardId::new(12)],
    );
    let (cathy, _) =
        projected_h_group_replay(&after, HGroupProfile::Max, PlayerId::new(2)).unwrap();
    assert_eq!(
        select_h_group_action(&cathy, HGroupProfile::Max),
        Some(Action::Play(CardId::new(9)))
    );
    let action = Action::Clue {
        target: PlayerId::new(3),
        clue: Clue::Suit(Suit::Blue),
    };
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    assert!(
        candidates
            .iter()
            .any(|candidate| candidate.action == action),
        "{candidates:#?}"
    );
    let admitted = candidates
        .iter()
        .find(|candidate| candidate.action == action)
        .unwrap();
    assert_eq!(
        admitted.checks().minimum_clue_value.new_cards,
        2,
        "the old layered alternatives did not already secure Cathy's p2 and Donald's b5"
    );
    let analysis = analyze_h_group_convention(&deductions, HGroupProfile::Max);
    assert!(
        analysis
            .actions
            .iter()
            .any(|candidate| candidate.action == action),
        "{:?}",
        analysis.actions
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(action)
    );
    let after_play = expert_replay_p4v0s2().state_at_turn(7).unwrap();
    let donald = LogicalDeductions::new(after_play.view_for(PlayerId::new(3)).unwrap()).unwrap();
    let knowledge = infer_h_group(&donald, HGroupProfile::Max);
    assert_eq!(
        knowledge
            .cards
            .iter()
            .find(|card| card.card == CardId::new(12))
            .unwrap()
            .identities,
        IdentitySet::singleton(Card::new(Suit::Blue, Rank::Five))
    );
}

#[test]
fn cathy_does_not_stomp_donalds_pending_purple_finesse() {
    // User-reviewed p4v0s2 turn 3 after Bob's hypothetical purple to Alice.
    // Project Cathy from Bob's view, without revealing Bob's own cards.
    let state = expert_replay_p4v0s2().state_at_turn(1).unwrap();
    let source = state.view_for(PlayerId::new(1)).unwrap();
    let after = ProspectiveTransition::clue_by(
        &source,
        PlayerId::new(1),
        PlayerId::new(0),
        Clue::Suit(Suit::Purple),
        &[CardId::new(0)],
    );
    let (deductions, replay) = PerspectiveProjector::new(&after, HGroupProfile::Max)
        .project(PlayerId::new(2), PerspectiveDepth::NestedRecipients)
        .unwrap();
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let analysis = analyze_h_group_convention(&deductions, HGroupProfile::Max);
    assert!(replay.clues.iter().any(|prior| {
        prior.focus == CardId::new(0)
            && prior.unresolved_visible_prefix.iter().any(|step| {
                step.actor == PlayerId::new(3)
                    && step.cards == [CardId::new(14)]
                    && step.expected == Card::new(Suit::Purple, Rank::One)
            })
    }));
    let stomp = Action::Clue {
        target: PlayerId::new(3),
        clue: Clue::Suit(Suit::Purple),
    };
    assert!(
        !candidates.iter().any(|candidate| candidate.action == stomp),
        "{candidates:#?}"
    );
    assert!(
        analysis
            .rejected_actions
            .iter()
            .any(|rejected| rejected.action == stomp
                && rejected.reason == ConventionRejectionReason::RedundantOutcome)
    );
    assert!(
        !candidates.iter().any(|candidate| candidate.action
            == Action::Clue {
                target: PlayerId::new(3),
                clue: Clue::Rank(Rank::One)
            }),
        "the rank-1 clue only names the same pending g1 and p1"
    );
    assert!(
        !replay
            .pending_connections
            .iter()
            .any(|step| step.actor == PlayerId::new(2)
                && step.expected == Card::new(Suit::Purple, Rank::Two)),
        "the visible prefix must not commit Cathy's unknown follow-up as purple 2"
    );
    assert!(candidates.iter().any(|candidate| candidate.action
        == Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Suit(Suit::Blue)
        }));
    let save = candidates
        .iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: PlayerId::new(3),
                    clue: Clue::Rank(Rank::Five),
                }
        })
        .unwrap();
    assert!(!save.is_urgent_save(), "{save:#?}");
    assert!(
        analysis.actions.iter().any(|candidate| {
            candidate.action == save.action
                && candidate.preference.policy_tier() == crate::ConventionPolicyTier::Deferred
        }),
        "the Early Save stays admitted, but must not displace the playable-chop clue"
    );
    assert_eq!(
        crate::h_group::choose_follow_up(
            deductions.view(),
            &deductions,
            HGroupProfile::Max,
            &crate::AnalysisControl::default(),
            &[],
        )
        .unwrap(),
        Some(Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Suit(Suit::Blue)
        }),
        "{candidates:#?}"
    );
}

#[test]
fn reviewed_ambiguous_purple_line_passes_back_instead_of_duplicating() {
    // Human-reviewed counterfactual from p4v0s2 turn 2. Cathy defers to
    // Donald, and Donald must not make her duplicate p1 as the next rank.
    // The extra 5 Save only supplies Cathy's unrelated intervening action.
    let mut state = expert_replay_p4v0s2().state_at_turn(1).unwrap();
    for action in [
        Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Suit(Suit::Purple),
        },
        Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Suit(Suit::Blue),
        },
        Action::Play(CardId::new(15)),
        Action::Play(CardId::new(1)),
        Action::Play(CardId::new(7)),
        Action::Clue {
            target: PlayerId::new(3),
            clue: Clue::Rank(Rank::Five),
        },
    ] {
        state.apply(action).unwrap();
    }
    let d = LogicalDeductions::new(state.view_for(PlayerId::new(3)).unwrap()).unwrap();
    assert!(
        super::super::prospective::assumed_play_has_unsafe_inference(
            d.view(),
            HGroupProfile::Max,
            CardId::new(14),
            Card::new(Suit::Purple, Rank::One)
        )
    );
    assert!(
        !ordered_h_group_actions(&d, HGroupProfile::Max).contains(&Action::Play(CardId::new(14)))
    );
}

#[test]
fn third_replay_save_does_not_preempt_an_arriving_promised_play() {
    // p4v0s2 turn 5: Cathy's promised r1 makes Donald's r2 playable before
    // his next turn. His b5 is not an urgent Save merely because r1 is
    // absent from the stack at Alice's current turn.
    let state = expert_replay_p4v0s2().state_at_turn(4).unwrap();
    let d = LogicalDeductions::new(state.view_for(PlayerId::new(0)).unwrap()).unwrap();
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let save = candidates
        .iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: PlayerId::new(3),
                    clue: Clue::Rank(Rank::Five),
                }
        })
        .unwrap();
    assert!(!save.is_urgent_save(), "{save:#?}");
}

#[test]
fn third_replay_move_sixteen_does_not_reinterpret_an_already_promised_play_as_a_bluff() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(16).expect("fixture prefix is legal");
    let view = state.view_for(PlayerId::new(0)).expect("Alice has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let inferences = infer_h_group(&deductions, HGroupProfile::Max);
    let blue_one = Card::new(Suit::Blue, Rank::One);
    let note = inferences
        .cards
        .iter()
        .find(|note| note.card == CardId::new(1))
        .expect("Alice retains her focused blue card");

    assert_eq!(note.identities, IdentitySet::singleton(blue_one));
    assert!(
        !inferences.signals.iter().any(|signal| {
            signal.kind == HGroupMoveKind::Bluff
                && signal.cards == [CardId::new(17), CardId::new(1)]
        }),
        "Donald's already-promised red 3 must not resolve Cathy's later blue clue as a Bluff",
    );
}

#[test]
fn third_replay_move_sixteen_keeps_donalds_promised_red_three_due() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(15).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Donald has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    let inferences = infer_h_group_from_replay(&deductions, replay.clone(), HGroupProfile::Max);

    assert!(
        inferences.playable_now.contains(&CardId::new(17)),
        "the earlier red connection remains due after red 1 and red 2 play; pending={:#?}; signals={:#?}",
        replay.pending_connections,
        replay.signals
    );
}

#[test]
fn third_replay_move_twenty_three_keeps_cathys_red_four_after_the_connection() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(22).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Cathy has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let inferences = infer_h_group(&deductions, HGroupProfile::Max);

    assert!(
        inferences.playable_now.contains(&CardId::new(8)),
        "completing red 1 through red 3 must leave the original red-4 focus due"
    );
}

#[test]
fn third_replay_move_six_admits_the_blue_stacked_ejection() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(5).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Bob has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let action = Action::Clue {
        target: PlayerId::new(3),
        clue: Clue::Suit(Suit::Blue),
    };
    let touched = vec![CardId::new(12)];
    let signals = prospective_team_clue_signal_kinds(
        deductions.view(),
        HGroupProfile::Max,
        PlayerId::new(3),
        Clue::Suit(Suit::Blue),
        &touched,
    );
    let hazard = prospective_clue_hazard(
        deductions.view(),
        HGroupProfile::Max,
        PlayerId::new(3),
        CardId::new(12),
        Clue::Suit(Suit::Blue),
        &touched,
        false,
    );

    assert!(
        signals.contains(&HGroupMoveKind::StackedEjection),
        "blue to Donald must be recognized as a Stacked Ejection: {signals:?}",
    );
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let candidate = candidates
        .iter()
        .find(|candidate| candidate.action == action)
        .unwrap_or_else(|| {
            panic!(
                "the recognized Stacked Ejection must survive candidate admission: signals={signals:?}; ordinary-play hazard={hazard:?}"
            )
        });
    assert!(
        candidate.is_urgent_save(),
        "the recognized Stacked Ejection must survive candidate admission: signals={signals:?}; ordinary-play hazard={hazard:?}",
    );
}

#[test]
fn third_replay_move_seven_has_a_consistent_stacked_ejection_belief() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(6).expect("fixture prefix is legal");
    let view = state.view_for(PlayerId::new(2)).expect("Cathy has a view");
    let deductions = LogicalDeductions::new(view.clone()).expect("logical view");
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    let analysis = crate::SupportedConvention::HGroup(HGroupProfile::Max).analyze(&deductions);
    let information = crate::InformationSet::new(&view).expect("information set is valid");

    assert!(
        inferred.playable_now.contains(&CardId::new(9)),
        "the Stacked Ejection must instruct Cathy to play her purple 2: {inferred:#?}",
    );
    assert!(
        !inferred.discard_now.contains(&CardId::new(10)),
        "Cathy cannot be required to discard her still-active red-1 connector",
    );
    assert_eq!(
        inferred
            .cards
            .iter()
            .find(|card| card.card == CardId::new(10))
            .map(|card| card.identities),
        Some(IdentitySet::singleton(Card::new(Suit::Red, Rank::One))),
        "the red clue must preserve the identity of Cathy's active red-1 connector",
    );
    assert!(
        information
            .world_count_up_to(&analysis.belief_constraints, 1)
            .worlds()
            > 0,
        "the Stacked Ejection constraints must admit Cathy's actual information set: constraints={:#?}; inferences={:#?}",
        analysis.belief_constraints,
        inferred,
    );
}

#[test]
fn third_replay_move_eight_resolves_the_blue_focus_as_blue_five() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(7).expect("fixture prefix is legal");
    let view = state.view_for(PlayerId::new(3)).expect("Donald has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    let blue_five = Card::new(Suit::Blue, Rank::Five);

    assert_eq!(
        inferred
            .cards
            .iter()
            .find(|card| card.card == CardId::new(12))
            .map(|card| card.identities),
        Some(IdentitySet::singleton(blue_five)),
        "the resolved 5 Color Ejection must replace the apparent blue-1 interpretation",
    );
    assert!(
        !inferred.playable_now.contains(&CardId::new(12)),
        "blue 5 is saved but cannot play on an empty blue stack",
    );
}

#[test]
fn third_replay_move_eight_admits_purple_to_alice() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(7).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Donald has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let action = Action::Clue {
        target: PlayerId::new(0),
        clue: Clue::Suit(Suit::Purple),
    };
    let convention = crate::SupportedConvention::HGroup(HGroupProfile::Max).analyze(&deductions);
    assert!(
        convention
            .actions
            .iter()
            .any(|candidate| candidate.action == action),
        "purple directly plays Alice's purple 3; rejected={:#?}",
        convention.rejected_actions
    );
}

#[test]
fn third_replay_move_ten_preserves_the_visible_red_continuation() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(9).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Bob has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let rank_four = Action::Clue {
        target: PlayerId::new(0),
        clue: Clue::Rank(Rank::Four),
    };
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let candidate = candidates
        .iter()
        .find(|candidate| candidate.action == rank_four)
        .expect("rank 4 to Alice is convention-valid");
    assert!(
        candidate.preserves_visible_continuation(),
        "cluing now preserves Donald's red 2, which unlocks the visible red 3"
    );
    let analysis = crate::analyze_position(
        deductions.view(),
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig {
            objective: crate::PlanningObjective::PerfectScore,
            ..crate::PlannerConfig::default()
        },
    )
    .expect("move-10 position is analyzable");
    assert_eq!(analysis.planner.best_action, rank_four);
}

#[test]
fn third_replay_move_thirteen_uses_the_actors_gentlemans_discard_perspective() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(12).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Alice has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let analysis = crate::analyze_position(
        deductions.view(),
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig {
            objective: crate::PlanningObjective::PerfectScore,
            ..crate::PlannerConfig::default()
        },
    )
    .expect("move-13 position is analyzable");

    assert_eq!(
        analysis.planner.best_action,
        Action::Discard(CardId::new(19)),
        "Alice sees Bob's matching purple 4 on Finesse Position and transfers her promised copy"
    );
}

#[test]
fn third_replay_gentlemans_discard_transfers_from_the_recipients_perspective() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture
        .state_at_turn(13)
        .expect("fixture through Alice's Gentleman's Discard is legal");
    let view = state.view_for(PlayerId::new(1)).expect("Bob has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    let purple_four = Card::new(Suit::Purple, Rank::Four);
    let note = inferred
        .cards
        .iter()
        .find(|note| note.card == CardId::new(6))
        .expect("Bob tracks his Finesse-position card");

    assert_eq!(note.identities, IdentitySet::singleton(purple_four));
    assert!(
        inferred.playable_now.contains(&CardId::new(6))
            && inferred.connection.is_none()
            && !note.finessed
            && note.play_obligation.is_none(),
        "the recipient must project the transferred purple-4 play without seeing his own card: {inferred:#?}",
    );

    let later = fixture
        .state_at_turn(24)
        .expect("fixture through the turn before the yellow clue is legal");
    let later_view = later.view_for(PlayerId::new(1)).expect("Bob has a view");
    let later_deductions = LogicalDeductions::new(later_view).expect("logical view");
    let later_inferred = infer_h_group(&later_deductions, HGroupProfile::Max);
    assert!(
        later_inferred.cards.iter().any(|note| {
            note.card == CardId::new(6) && note.identities == IdentitySet::singleton(purple_four)
        }) && (later_inferred.playable_now.contains(&CardId::new(6))
            || later_inferred
                .connection
                .is_some_and(|connection| connection.card == CardId::new(6))),
        "Bob's projected purple-4 action must remain live until he performs it: {later_inferred:#?}",
    );
}

#[test]
fn fourth_replay_gentlemans_discard_is_not_a_self_created_sacrifice() {
    // Reviewed p4v0s3 turns 16–18: Donald transfers p2 to Bob's #18.
    let fixture = expert_replay_p4v0s3();
    for (turn, observer) in [(16, 0), (16, 1), (17, 1)] {
        let state = fixture
            .state_at_turn(turn)
            .expect("reviewed prefix is legal");
        let view = state
            .view_for(PlayerId::new(observer))
            .expect("player view");
        let deductions = LogicalDeductions::new(view).expect("logical view");
        let inferred = infer_h_group(&deductions, HGroupProfile::Max);
        if observer == 1 {
            assert!(
                inferred.cards.iter().any(|note| {
                    note.card == CardId::new(18)
                        && note.identities
                            == IdentitySet::singleton(Card::new(Suit::Purple, Rank::Two))
                }),
                "Bob must receive the transfer: {inferred:#?}"
            );
            assert!(inferred.playable_now.contains(&CardId::new(18)));
        }
        assert!(inferred.signals.iter().any(|signal| {
            signal.turn == 15
                && signal.kind == HGroupMoveKind::GentlemansDiscard
                && signal.target == Some(PlayerId::new(1))
                && signal.cards.contains(&CardId::new(18))
        }));
        assert!(!inferred.signals.iter().any(|signal| {
            signal.turn == 15 && signal.kind == HGroupMoveKind::SacrificeDiscard
        }));
    }
}

#[test]
fn fourth_replay_projects_the_received_purple_two() {
    let state = expert_replay_p4v0s3().state_at_turn(16).unwrap();
    let source = state.view_for(PlayerId::new(0)).unwrap();
    let source = ProspectiveTransition::clue_by(
        &source,
        PlayerId::new(0),
        PlayerId::new(1),
        Clue::Suit(Suit::Green),
        &[CardId::new(7)],
    );
    let (deductions, replay) = PerspectiveProjector::new(&source, HGroupProfile::Max)
        .project(PlayerId::new(1), PerspectiveDepth::NestedRecipients)
        .unwrap();
    let inferred = infer_h_group_from_replay(&deductions, replay, HGroupProfile::Max);
    assert!(
        inferred.playable_now.contains(&CardId::new(18)),
        "{inferred:#?}"
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(18)))
    );
}

#[test]
fn fourth_replay_possible_prompt_waits_for_visible_finesse() {
    // User-reviewed turn 17: Donald must let Cathy demonstrate g3; g2 is
    // its prerequisite, not a decline of the visible Finesse.
    for turn in [17, 19, 23] {
        let state = expert_replay_p4v0s3().state_at_turn(turn).unwrap();
        let d = LogicalDeductions::new(state.view_for(PlayerId::new(3)).unwrap()).unwrap();
        let inferred = infer_h_group(&d, HGroupProfile::Max);
        assert!(
            !inferred.playable_now.contains(&CardId::new(17)),
            "turn {turn}: {inferred:#?}"
        );
        if turn == 19 {
            assert_eq!(
                select_h_group_action(&d, HGroupProfile::Max),
                Some(Action::Play(CardId::new(14)))
            );
        }
    }
}

#[test]
fn third_replay_move_fourteen_applies_normal_priority_to_the_transferred_card() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(13).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Bob has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");

    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(7))),
        "the exact Gentleman's-Discard note counts as clued for Priority, so green 2 precedes purple 4",
    );
}

#[test]
fn third_replay_move_eighteen_can_park_the_transferred_play_for_a_multi_action_clue() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(17).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Bob has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");

    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Clue {
            target: PlayerId::new(2),
            clue: Clue::Suit(Suit::Blue),
        }),
        "the blue clue schedules two team actions while the exact purple 4 remains safely parked",
    );
}

#[test]
fn third_replay_move_fifteen_admits_the_blue_layered_play_clue() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(14).expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("Cathy has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let blue_to_alice = Action::Clue {
        target: PlayerId::new(0),
        clue: Clue::Suit(Suit::Blue),
    };
    let convention = crate::SupportedConvention::HGroup(HGroupProfile::Max).analyze(&deductions);

    assert!(
        convention
            .actions
            .iter()
            .any(|candidate| candidate.action == blue_to_alice),
        "the clue must establish Alice's blue 1, Cathy's blue 2, and Alice's blue 3; rejected={:#?}",
        convention.rejected_actions
    );
}

#[test]
fn third_replay_move_twenty_six_does_not_reinterpret_a_transferred_play_as_a_bluff() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(26).expect("fixture prefix is legal");
    let view = state.view_for(PlayerId::new(3)).expect("Donald has a view");
    let deductions = LogicalDeductions::new(view).expect("logical view");
    let inferences = infer_h_group(&deductions, HGroupProfile::Max);
    let yellow_one = Card::new(Suit::Yellow, Rank::One);
    let note = inferences
        .cards
        .iter()
        .find(|note| note.card == CardId::new(30))
        .expect("Donald retains his focused yellow card");

    assert_eq!(note.identities, IdentitySet::singleton(yellow_one));
    assert!(
        !inferences.signals.iter().any(|signal| {
            signal.kind == HGroupMoveKind::Bluff
                && signal.cards == [CardId::new(6), CardId::new(30)]
        }),
        "Bob's transferred purple 4 must not resolve Alice's later yellow clue as a Bluff",
    );
}

#[test]
fn third_replay_move_two_keeps_but_penalizes_rank_two_to_cathy() {
    let fixture = expert_replay_p4v0s2();
    let mut state = fixture.state_at_turn(1).expect("fixture prefix is legal");
    let action = Action::Clue {
        target: PlayerId::new(2),
        clue: Clue::Rank(Rank::Two),
    };
    let giver_view = state
        .view_for(state.current_player())
        .expect("current player has a view");
    let giver = LogicalDeductions::new(giver_view).expect("logical view");
    state.apply(action).expect("rank 2 is game-legal");
    let recipient_view = state.view_for(PlayerId::new(2)).expect("Cathy has a view");
    let recipient = LogicalDeductions::new(recipient_view).expect("logical view");
    let inferred = infer_h_group(&recipient, HGroupProfile::Max);
    let focus = inferred
        .cards
        .iter()
        .find(|note| note.card == CardId::new(9))
        .expect("Cathy's focused 2 has a convention note");
    assert!(
        focus.identities.contains(Card::new(Suit::Green, Rank::Two)),
        "the clue retains green 2 through the visible green-1 Reverse Finesse routes: {inferred:#?}",
    );
    assert!(
        focus
            .identities
            .contains(Card::new(Suit::Purple, Rank::Two)),
        "the clue also retains purple 2 through Donald's purple 1: {inferred:#?}",
    );
    let candidates = h_group_clue_candidates(&giver, HGroupProfile::Max);
    let cathy = candidates
        .iter()
        .find(|candidate| candidate.action == action)
        .expect("rank 2 to Cathy remains convention-readable");
    let donald = candidates
        .iter()
        .find(|candidate| {
            candidate.action
                == Action::Clue {
                    target: PlayerId::new(3),
                    clue: Clue::Rank(Rank::Two),
                }
        })
        .expect("rank 2 to Donald remains a candidate");
    assert!(
        cathy.score() < donald.score(),
        "Cathy retains several delayed branches but acquires no executable action: cathy={cathy:#?}; donald={donald:#?}",
    );
}

#[test]
fn third_replay_rank_one_play_connects_to_rank_two_instead_of_becoming_a_bluff() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(3).expect("fixture prefix is legal");
    let alice = PlayerId::new(0);
    let deductions = LogicalDeductions::new(state.view_for(alice).expect("Alice has a view"))
        .expect("logical view");
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    assert!(
        !inferred
            .signals
            .iter()
            .any(|signal| signal.turn == 1 && signal.kind == HGroupMoveKind::Bluff),
        "any rank 1 connects to a rank-2 clue under Cathy's Connecting Principle: {inferred:#?}",
    );
}

#[test]
fn third_replay_donald_resolves_the_ambiguous_layer_by_playing_green_one() {
    let fixture = expert_replay_p4v0s2();
    let state = fixture.state_at_turn(3).expect("fixture prefix is legal");
    let donald = state.current_player();
    let deductions = LogicalDeductions::new(state.view_for(donald).expect("Donald has a view"))
        .expect("logical view");
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(15))),
        "Cathy's off-suit layer transfers the ambiguous green-1 obligation to Donald",
    );
}
#[test]
fn first_seed_projected_purple_retains_critical_save_alternative() {
    // Reviewed p4v0s1 turn-11 Stall hypothetical: after y2, b3, and
    // Bob's p4 discard, Cathy's purple clue must retain the critical p4
    // alternative, not force Donald to play it as p2. Future draws stay blank.
    let state = historical_replay_p4v0s1().state_at_turn(10).unwrap();
    let mut view = state.view_for(state.current_player()).unwrap();
    for action in [
        Action::Clue {
            target: PlayerId::new(1),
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
        view = super::super::symbolic_line::apply_symbolic_action(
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
        target: PlayerId::new(3),
        clue: Clue::Suit(Suit::Purple),
    };
    let admitted = h_group_clue_candidates(&d, HGroupProfile::Max)
        .iter()
        .any(|c| c.action == purple);
    assert_eq!(
        crate::h_group::choose_follow_up(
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
    let after = super::super::symbolic_line::apply_symbolic_action(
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
fn current_turn_twenty_one_purple_bluffs_bobs_green_two() {
    // User-reviewed current p4v0s1 turns 21–22: purple to Donald gets Bob's
    // g2 through Donald's already-clued p3. The fictitious p2 connection
    // need not be truthful: Bob immediately demonstrates the Bluff.
    // https://hanabi.github.io/level-11/#bluffs-through-already-clued-cards
    let replay = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn19-revision.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(20).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    assert!(view.hands[0].iter().all(|card| card.identity.is_none()));
    let action = Action::Clue {
        target: PlayerId::new(3),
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
    let (line, evidence) = super::super::symbolic_line::project_h_group_projection(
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

fn reviewed_turn_twenty_seven_projection() -> (LogicalDeductions, super::super::HGroupState) {
    // User-reviewed branch of the pre-#19-revision p4v0s1: Bob discards p4 at turn26.
    // The reveal is a conditional outcome; his replacement draw stays unknown.
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn19-revision.json"
    ))
    .unwrap();
    let state = fixture.state_at_turn(25).unwrap();
    let source = state.view_for(state.current_player()).unwrap();
    let after = super::super::ProspectiveTransition::discard(
        &source,
        PlayerId::new(1),
        CardId::new(5),
        Card::new(Suit::Purple, Rank::Four),
    );
    PerspectiveProjector::new(&after, HGroupProfile::Max)
        .project(PlayerId::new(2), PerspectiveDepth::NestedRecipients)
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
        target: PlayerId::new(0),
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
    let team = super::super::compiled_baseline_team(d.view(), HGroupProfile::Max);
    let mut baselines = (0..4)
        .map(|p| {
            super::super::line_state::projected_line_state(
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
    let compiled = super::super::compiled_prospective_clue(
        d.view(),
        HGroupProfile::Max,
        PlayerId::new(0),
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
        baselines[2].epistemic = super::super::epistemic::EpistemicState::from_analysis(&d, &prior);
        assert_eq!(
            baselines[2]
                .epistemic
                .belief(CardId::new(18))
                .unwrap()
                .known_identity()
                .is_some(),
            knows
        );
        let outcome = super::super::clue_outcome::compile_uncached(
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
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn27-revision.json"
    ))
    .unwrap();
    for (turn, target, clue, admitted) in [
        (32, PlayerId::new(2), Clue::Suit(Suit::Green), false),
        // Filling in r4's rank obtains no new card either.
        (32, PlayerId::new(2), Clue::Rank(Rank::Four), false),
        (18, PlayerId::new(0), Clue::Rank(Rank::Four), true),
        (20, PlayerId::new(3), Clue::Suit(Suit::Purple), true),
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
                    super::super::admission::minimum_clue_value(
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
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn26-purple-revision.json"
    ))
    .unwrap();
    let state = fixture.state_at_turn(29).unwrap();
    for hide_draws in [false, true] {
        let mut view = state.view_for(PlayerId::new(1)).unwrap();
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
            target: PlayerId::new(2),
            clue: Clue::Suit(Suit::Purple),
        };
        assert!(
            h_group_clue_candidates(&d, HGroupProfile::Max)
                .iter()
                .any(|candidate| candidate.action == action),
            "known trash permits the reviewed purple clue; hidden draws: {hide_draws}"
        );
        let after = super::super::ProspectiveTransition::clue_by(
            &view,
            PlayerId::new(1),
            PlayerId::new(2),
            Clue::Suit(Suit::Purple),
            &[CardId::new(22)],
        );
        let (recipient, replay) = PerspectiveProjector::new(&after, HGroupProfile::Max)
            .project(PlayerId::new(2), PerspectiveDepth::NestedRecipients)
            .unwrap();
        let inferred =
            super::super::infer_h_group_from_replay(&recipient, replay, HGroupProfile::Max);
        assert_eq!(
            super::super::decision::convention_known_trash_discard(recipient.view(), &inferred),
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
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn19-revision.json"
    ))
    .unwrap();
    let state = fixture.state_at_turn(29).unwrap();
    let root = fixture
        .state_at_turn(28)
        .unwrap()
        .view_for(PlayerId::new(0))
        .unwrap();
    let after_play = ProspectiveTransition::successful_play(
        &root,
        PlayerId::new(0),
        CardId::new(24),
        Card::new(Suit::Purple, Rank::Two),
    );
    let (projected, _) = PerspectiveProjector::new(&after_play, HGroupProfile::Max)
        .project(PlayerId::new(1), PerspectiveDepth::NestedRecipients)
        .unwrap();
    for view in [
        state.view_for(PlayerId::new(1)).unwrap(),
        projected.view().clone(),
    ] {
        let clue = Clue::Suit(Suit::Purple);
        let compiled = super::super::compiled_prospective_clue(
            &view,
            HGroupProfile::Max,
            PlayerId::new(2),
            clue,
            &[CardId::new(22), CardId::new(30)],
        )
        .unwrap();
        let d = LogicalDeductions::new(view).unwrap();
        let replay = replay_h_group(&d, HGroupProfile::Max);
        assert!(
            compiled
                .projection(PlayerId::new(2))
                .unwrap()
                .knows_trash(CardId::new(30), &replay.promptable())
        );
        let recipient = compiled.projection(PlayerId::new(2)).unwrap();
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
                        target: PlayerId::new(2),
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
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn19-revision.json"
    ))
    .unwrap();
    let state = fixture.state_at_turn(28).unwrap();
    let root = state.view_for(PlayerId::new(0)).unwrap();
    let after_play = ProspectiveTransition::successful_play(
        &root,
        PlayerId::new(0),
        CardId::new(24),
        Card::new(Suit::Purple, Rank::Two),
    );
    let after_clue = ProspectiveTransition::clue_by(
        &after_play,
        PlayerId::new(1),
        PlayerId::new(2),
        Clue::Suit(Suit::Purple),
        &[CardId::new(22), CardId::new(30)],
    );
    let after_discard = ProspectiveTransition::discard(
        &after_clue,
        PlayerId::new(2),
        CardId::new(30),
        Card::new(Suit::Purple, Rank::Three),
    );
    for (played, identity) in [
        (13, Card::new(Suit::Red, Rank::Three)),
        (14, Card::new(Suit::Purple, Rank::Three)),
    ] {
        let after = ProspectiveTransition::successful_play(
            &after_discard,
            PlayerId::new(3),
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
            .map(|reveal| {
                ProspectiveTransition::discard(&after, PlayerId::new(0), CardId::new(21), reveal)
            }),
        );
        for position in &positions {
            let (d, replay) = PerspectiveProjector::new(position, HGroupProfile::Max)
                .project(PlayerId::new(3), PerspectiveDepth::NestedRecipients)
                .unwrap();
            assert!(!replay.signals.iter().any(
                |signal| signal.turn == 29 && signal.kind == HGroupMoveKind::FiveColorEjection
            ));
            let missing = |view: &PlayerView| {
                super::super::recognition::unassigned_finesse_ranks(
                    view,
                    PlayerId::new(1),
                    PlayerId::new(2),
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
                let value = super::super::frontier_value::evaluate(
                    &root,
                    position,
                    HGroupProfile::Max,
                    Action::Play(CardId::new(24)),
                )
                .unwrap();
                assert!(value.committed_future_plays >= 3, "{value:?}");
            }
            let inferred = super::super::infer_h_group_from_replay(&d, replay, HGroupProfile::Max);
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
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn19-revision.json"
    ))
    .unwrap();
    for turn in [29, 31] {
        let state = fixture.state_at_turn(turn).unwrap();
        let d = LogicalDeductions::new(state.view_for(PlayerId::new(3)).unwrap()).unwrap();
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
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn19-revision.json"
    ))
    .unwrap();
    let state = fixture.state_at_turn(31).unwrap();
    let d = LogicalDeductions::new(state.view_for(PlayerId::new(3)).unwrap()).unwrap();
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    let first = |view: &PlayerView| {
        super::super::play_order::ordered_playable_cards(view, &inferred, HGroupProfile::Max)[0]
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
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn19-revision.json"
    ))
    .unwrap();
    let state = fixture.state_at_turn(32).unwrap();
    let d = LogicalDeductions::new(state.view_for(PlayerId::new(0)).unwrap()).unwrap();
    let notes = infer_h_group(&d, HGroupProfile::Max);
    let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
    let save = candidates
        .iter()
        .find(|c| {
            c.action
                == Action::Clue {
                    target: PlayerId::new(2),
                    clue: Clue::Rank(Rank::Five),
                }
        })
        .unwrap();
    assert!(super::super::draw_distribution::unloaded_hand_handoff(
        &d,
        &notes,
        HGroupProfile::Max,
        save,
        CardId::new(21)
    ));
    assert!(
        super::super::draw_distribution::discard_priority(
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
        assert!(!super::super::draw_distribution::unloaded_hand_handoff(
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
    let f = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn19-revision.json"
    ))
    .unwrap();
    for observer in [1, 2, 3] {
        let state = f.state_at_turn(33).unwrap();
        let d = LogicalDeductions::new(state.view_for(PlayerId::new(observer)).unwrap()).unwrap();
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
    let f = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn19-revision.json"
    ))
    .unwrap();
    let state = f.state_at_turn(33).unwrap();
    let view = state.view_for(PlayerId::new(1)).unwrap();
    let after = ProspectiveTransition::clue_by(
        &view,
        PlayerId::new(1),
        PlayerId::new(2),
        Clue::Rank(Rank::Five),
        &[CardId::new(22), CardId::new(33)],
    );
    for (source, should_depend) in [(&view, true), (&after, false)] {
        let (d, r) = PerspectiveProjector::new(source, HGroupProfile::Max)
            .project(PlayerId::new(2), PerspectiveDepth::NestedRecipients)
            .unwrap();
        let notes = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
        let dependencies = super::super::projection_requirements::compile(d.view(), &notes);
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
    let f = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn19-revision.json"
    ))
    .unwrap();
    let state = f.state_at_turn(42).unwrap();
    let view = state.view_for(PlayerId::new(2)).unwrap();
    let saved = ProspectiveTransition::clue_by(
        &view,
        PlayerId::new(2),
        PlayerId::new(1),
        Clue::Rank(Rank::Five),
        &[CardId::new(19), CardId::new(27)],
    );
    let clued = ProspectiveTransition::clue_by(
        &saved,
        PlayerId::new(3),
        PlayerId::new(1),
        Clue::Suit(Suit::Green),
        &[CardId::new(19)],
    );
    let after = ProspectiveTransition::successful_play(
        &clued,
        PlayerId::new(0),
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
    type IdentityConsumerCase = (u32, u8, usize, Card, fn());
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn19-revision.json"
    ))
    .unwrap();
    let cases: [IdentityConsumerCase; 2] = [
        (
            31,
            3,
            13,
            Card::new(Suit::Red, Rank::Three),
            reviewed_red_three_priority_prompt_reaches_cathy,
        ),
        (
            42,
            2,
            10,
            Card::new(Suit::Green, Rank::Four),
            reviewed_turn_forty_three_bluff_retracts_the_hidden_green_finesse,
        ),
    ];
    for (turn, observer, card, identity, downstream) in cases {
        let state = fixture.state_at_turn(turn).unwrap();
        let d = LogicalDeductions::new(state.view_for(PlayerId::new(observer)).unwrap()).unwrap();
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
        // The same public identity must reach its convention consumer and
        // downstream action/export checks; recognition cannot require a face.
        downstream();
    }
}

#[test]
fn reviewed_yellow_clue_cannot_duplicate_its_own_new_finesse() {
    // Hypothetical continuation of reviewed p4v0s1 turn43. A Promise
    // Clue needs an earlier Finesse; this yellow clue creates Alice's y3.
    let f = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn19-revision.json"
    ))
    .unwrap();
    let state = f.state_at_turn(42).unwrap();
    let view = state.view_for(PlayerId::new(2)).unwrap();
    let played = ProspectiveTransition::successful_play(
        &view,
        PlayerId::new(2),
        CardId::new(22),
        Card::new(Suit::Purple, Rank::Five),
    );
    let clued = ProspectiveTransition::clue_by(
        &played,
        PlayerId::new(3),
        PlayerId::new(1),
        Clue::Suit(Suit::Yellow),
        &[CardId::new(27), CardId::new(39), CardId::new(43)],
    );
    let (d, r) = PerspectiveProjector::new(&clued, HGroupProfile::Max)
        .project(PlayerId::new(0), PerspectiveDepth::NestedRecipients)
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
            target: PlayerId::new(1),
            clue: Clue::Rank(Rank::Five),
        })
    );
}

#[test]
fn reviewed_yellow_out_of_order_fix_uses_bobs_connector() {
    let f = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn19-revision.json"
    ))
    .unwrap();
    let state = f.state_at_turn(42).unwrap();
    let view = state.view_for(PlayerId::new(2)).unwrap();
    let played = ProspectiveTransition::successful_play(
        &view,
        PlayerId::new(2),
        CardId::new(22),
        Card::new(Suit::Purple, Rank::Five),
    );
    let clued = ProspectiveTransition::clue_by(
        &played,
        PlayerId::new(3),
        PlayerId::new(1),
        Clue::Suit(Suit::Yellow),
        &[CardId::new(27), CardId::new(39), CardId::new(43)],
    );
    let fixed = ProspectiveTransition::clue_by(
        &clued,
        PlayerId::new(0),
        PlayerId::new(1),
        Clue::Rank(Rank::Five),
        &[CardId::new(19), CardId::new(27)],
    );
    let (before_d, before_r) = PerspectiveProjector::new(&clued, HGroupProfile::Max)
        .project(PlayerId::new(1), PerspectiveDepth::NestedRecipients)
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
            r.pending_connections
                .iter()
                .any(|c| c.actor == PlayerId::new(1)
                    && c.cards == [CardId::new(43)]
                    && c.expected == Card::new(Suit::Yellow, Rank::Three)),
            "observer {observer}"
        );
        assert!(
            !r.pending_connections
                .iter()
                .any(|c| c.focus == CardId::new(27)
                    && c.actor == PlayerId::new(0)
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
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "fixtures/game-p4v0s1-before-turn19-revision.json"
    ))
    .unwrap();
    // Both successful plays and discards retire the obligation. Discarding
    // p5 here tests lifecycle cleanup only, not a recommended game move.
    for action in [
        Action::Play(CardId::new(22)),
        Action::Discard(CardId::new(22)),
    ] {
        let mut before = fixture.state_at_turn(42).unwrap();
        let d = LogicalDeductions::new(before.view_for(PlayerId::new(3)).unwrap()).unwrap();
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
        let d = LogicalDeductions::new(before.view_for(PlayerId::new(3)).unwrap()).unwrap();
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
    let state = fixture.state_at_turn(51).unwrap();
    let d = LogicalDeductions::new(state.view_for(state.current_player()).unwrap()).unwrap();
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
        target: PlayerId::new(1),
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
        let d = LogicalDeductions::new(after.view_for(PlayerId::new(observer)).unwrap()).unwrap();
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

// Reviewed p4v0s415 T7 is a Fix of Alice's promised r1 (#3), not
// a new green Play Clue. A nested observer cannot see Alice's unknown green
// face, but the immediate repair still explains the preceding loaded clue.
#[test]
fn reviewed_hidden_fix_survives_nested_perspectives() {
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    for turn in [7, 12, 13] {
        let state = fixture.state_at_turn(turn).unwrap();
        for source in [PlayerId::new(0), PlayerId::new(3)] {
            let view = state.view_for(source).unwrap();
            let (d, r) = PerspectiveProjector::new(&view, HGroupProfile::Max)
                .project(PlayerId::new(1), PerspectiveDepth::NestedRecipients)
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
            if source == PlayerId::new(0) {
                assert_eq!(
                    d.view().identity(CardId::new(3)),
                    None,
                    "recognizing the Fix must not assign its hypothetical face"
                );
            }
        }
    }
    // A different legal clue after the same loaded clue does not repair #3.
    let mut state = fixture.state_at_turn(6).unwrap();
    state
        .apply(Action::Clue {
            target: PlayerId::new(3),
            clue: Clue::Suit(Suit::Blue),
        })
        .unwrap();
    let view = state.view_for(PlayerId::new(0)).unwrap();
    let (_, r) = PerspectiveProjector::new(&view, HGroupProfile::Max)
        .project(PlayerId::new(1), PerspectiveDepth::NestedRecipients)
        .unwrap();
    assert!(!r.cards.facts.fixed_cards().contains(&CardId::new(3)));
}

#[test]
fn reviewed_load_clue_rewinds_priority_before_good_touch() {
    // T13 Alice loads Bob's off-finesse-position b4 after Donald's paused b3.
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    let state = fixture.state_at_turn(12).unwrap();
    let d = LogicalDeductions::new(state.view_for(state.current_player()).unwrap()).unwrap();
    let target = PlayerId::new(1);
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
        let snapshot = super::super::prospective::compiled_prospective_clue(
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
            super::super::prospective::prospective_clue_hazard(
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
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    let mut state = fixture.state_at_turn(9).unwrap();
    state
        .apply(Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Suit(Suit::Purple),
        })
        .unwrap();
    state.apply(Action::Play(CardId::new(11))).unwrap();
    let d = LogicalDeductions::new(state.view_for(PlayerId::new(3)).unwrap()).unwrap();
    let notes = infer_h_group(&d, HGroupProfile::Max);
    assert!(
        !notes.signals.iter().any(|s| s.turn == 10
            && matches!(s.kind, HGroupMoveKind::Bluff | HGroupMoveKind::DoubleBluff))
    );
    assert!(!notes.playable_now.contains(&CardId::new(18)));
}

#[test]
fn reviewed_opening_clued_play_is_not_a_bluff_response() {
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    // Cathy already knows g1 from T1. Bob's T2 yellow cannot Bluff that
    // clued card; Donald's actual finesse position remains the truthful line.
    for turn in [2, 3, 12] {
        let state = fixture.state_at_turn(turn).unwrap();
        for observer in 0..4 {
            let d =
                LogicalDeductions::new(state.view_for(PlayerId::new(observer)).unwrap()).unwrap();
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
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    let state = fixture.state_at_turn(15).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let (_, projection) = crate::SupportedConvention::HGroup(HGroupProfile::Max)
        .project_symbolic_projection(
            &view,
            Action::Clue {
                target: PlayerId::new(0),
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
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    let state = fixture.state_at_turn(15).unwrap();
    let source = state.view_for(PlayerId::new(3)).unwrap();
    for finesse in [true, false] {
        let after = if finesse {
            let clue = ProspectiveTransition::clue_by(
                &source,
                PlayerId::new(3),
                PlayerId::new(0),
                Clue::Rank(Rank::Four),
                &[CardId::new(3)],
            );
            ProspectiveTransition::discard(
                &clue,
                PlayerId::new(0),
                CardId::new(0),
                Card::new(Suit::Blue, Rank::One),
            )
        } else {
            let played = ProspectiveTransition::successful_play(
                &source,
                PlayerId::new(3),
                CardId::new(17),
                Card::new(Suit::Red, Rank::Four),
            );
            ProspectiveTransition::clue_by(
                &played,
                PlayerId::new(0),
                PlayerId::new(1),
                Clue::Suit(Suit::Green),
                &[CardId::new(7), CardId::new(22)],
            )
        };
        let after = ProspectiveTransition::successful_play(
            &after,
            PlayerId::new(1),
            CardId::new(22),
            Card::new(Suit::Green, Rank::Two),
        );
        let (d, r) = PerspectiveProjector::new(&after, HGroupProfile::Max)
            .project(PlayerId::new(1), PerspectiveDepth::NestedRecipients)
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
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    let green_four = Card::new(Suit::Green, Rank::Four);
    let source = fixture
        .state_at_turn(27)
        .unwrap()
        .view_for(PlayerId::new(3))
        .unwrap();
    let clued = ProspectiveTransition::clue_by(
        &source,
        PlayerId::new(3),
        PlayerId::new(0),
        Clue::Rank(Rank::Five),
        &[CardId::new(24), CardId::new(27)],
    );
    let discarded =
        ProspectiveTransition::discard(&clued, PlayerId::new(0), CardId::new(3), green_four);
    let projected = ProspectiveTransition::successful_play(
        &discarded,
        PlayerId::new(1),
        CardId::new(28),
        Card::new(Suit::Yellow, Rank::Three),
    );
    for view in [
        fixture
            .state_at_turn(30)
            .unwrap()
            .view_for(PlayerId::new(3))
            .unwrap(),
        projected,
    ] {
        for observer in [PlayerId::new(0), PlayerId::new(2), PlayerId::new(3)] {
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
                        && s.target == Some(PlayerId::new(2))
                        && s.cards == [CardId::new(32)]),
                "{observer:?}: {signals:?}"
            );
            if observer == PlayerId::new(2) {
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
    let fixture = HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    for completed in [35, 37, 41] {
        let view = fixture
            .state_at_turn(completed)
            .unwrap()
            .view_for(PlayerId::new(1))
            .unwrap();
        let d = LogicalDeductions::new(view).unwrap();
        let inferred = infer_h_group(&d, HGroupProfile::Max);
        assert_ne!(
            super::super::decision::convention_known_trash_discard(d.view(), &inferred),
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
                super::super::decision::convention_known_trash_discard(&identified, &inferred),
                Some(CardId::new(34))
            );
        }
    }
    let state = fixture.state_at_turn(41).unwrap();
    let view = state.view_for(PlayerId::new(1)).unwrap();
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
        super::super::preferred_due_play_card(d.view(), &inferred, HGroupProfile::Max),
        Some(CardId::new(34))
    );
    let after = fixture
        .state_at_turn(42)
        .unwrap()
        .view_for(PlayerId::new(1))
        .unwrap();
    let d = LogicalDeductions::new(after).unwrap();
    assert!(
        !infer_h_group(&d, HGroupProfile::Max)
            .playable_now
            .contains(&CardId::new(6))
    );
}

#[test]
fn reviewed_fours_bluff_requires_known_yellow_three_for_collateral() {
    // p4v0s9 turn20 hypothetical: Donald b2, Alice p1 discard, Bob 4s.
    // User review: Bob's unknown 3s cannot establish the y3 needed by y4.
    let state = expert_replay_p4v0s9().state_at_turn(19).unwrap();
    let root = state.view_for(PlayerId::new(3)).unwrap();
    let played = ProspectiveTransition::successful_play(
        &root,
        PlayerId::new(3),
        CardId::new(15),
        Card::new(Suit::Blue, Rank::Two),
    );
    let discarded = ProspectiveTransition::discard(
        &played,
        PlayerId::new(0),
        CardId::new(22),
        Card::new(Suit::Purple, Rank::One),
    );
    let (d, _) = PerspectiveProjector::new(&discarded, HGroupProfile::Max)
        .project(PlayerId::new(1), PerspectiveDepth::NestedRecipients)
        .unwrap();
    let action = Action::Clue {
        target: PlayerId::new(0),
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
    let rejected = h_group_rejected_clues_from_replay(&d, HGroupProfile::Max, &r, &admitted);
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
    let mut bob = actual.view_for(PlayerId::new(1)).unwrap();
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
    let state = expert_replay_p4v0s9().state_at_turn(31).unwrap();
    let root = state.view_for(PlayerId::new(3)).unwrap();
    let after = ProspectiveTransition::discard(
        &root,
        PlayerId::new(3),
        CardId::new(14),
        Card::new(Suit::Red, Rank::Three),
    );
    let draw = after.hands[3].last().unwrap().id;
    let action = Action::Clue {
        target: PlayerId::new(2),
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
            .project(PlayerId::new(0), PerspectiveDepth::NestedRecipients)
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
            PlayerId::new(2),
            Clue::Suit(Suit::Blue),
            &[CardId::new(11)],
        );
        let (bob, _) = PerspectiveProjector::new(&clued, HGroupProfile::Max)
            .project(PlayerId::new(1), PerspectiveDepth::NestedRecipients)
            .unwrap();
        assert_eq!(
            select_h_group_action(&bob, HGroupProfile::Max) == Some(Action::Play(CardId::new(30))),
            ejection,
            "Bob's ordinary response with draw {identity:?}"
        );
    }
}
