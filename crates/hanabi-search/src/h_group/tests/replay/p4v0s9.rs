use hanabi_core::{Card, CardId, Clue, ObservedEvent, Rank, Suit};

use super::*;
use crate::{
    ClueRecognition, HGroupProfile, IdentitySet, LogicalDeductions,
    h_group::{
        decision::{
            analyze_h_group_convention, infer_h_group, infer_h_group_from_replay,
            select_h_group_action,
        },
        hand::{chop, focus},
        interpretation::{
            build_convention_knowledge, convention_card_inferences, h_group_clue_candidates,
            h_group_clue_candidates_from_replay,
        },
        model::{HGroupClueKind, HGroupConnectionKind, PerspectiveDepth, active_invisibly_clued},
        move_kind::HGroupMoveKind,
        perspective::{PerspectiveProjector, ProspectiveTransition},
        prospective::{
            projected_h_group_replay, prospective_clue_hazard, prospective_clue_signal_kinds,
            prospective_clue_view, prospective_play_view, prospective_team_clue_signal_kinds,
        },
        rules::HGroupRuleId,
        transition::MutationDomain,
    },
};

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
        assert!(crate::h_group::identity::sight_of(d.view(), id).is_hidden());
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
    assert!(crate::h_group::identity::sight_of(known.view(), CardId::new(4)).is_hidden());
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
        crate::h_group::symbolic_line::choose_follow_up(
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

#[test]
fn opening_ejection_does_not_count_unconnected_blue_five_as_a_play() {
    // User-reviewed p4v0s9 turn 1: blue to Cathy ejects Bob's g1 (#6)
    // and protects b5 (#11). It does not establish the missing b1-b4.
    let fixture = p4v0s9();
    let state = position(fixture, 1);
    let deductions = actor_deductions(&state);
    let action = Action::Clue {
        target: CATHY,
        clue: Clue::Suit(Suit::Blue),
    };
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let candidate = candidates
        .iter()
        .find(|candidate| candidate.action == action)
        .unwrap();
    assert_eq!(
        candidate.convention_action_count(),
        Some(1),
        "{candidate:#?}"
    );
}

#[test]
fn level_thirteen_admits_the_opening_hard_three_self_bluff() {
    let fixture = p4v0s9();
    let state = position(fixture, 1);
    let actor = state.current_player();
    let deductions = deductions_for(&state, actor);
    let bluff = replay_action_at_turn(fixture, 0);
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    assert!(
        candidates.iter().any(|candidate| candidate.action == bluff),
        "Hard 3 Self-Bluff must be a convention-valid candidate: {candidates:#?}"
    );
    let after = position(fixture, 2);
    let recipient = after.current_player();
    let recipient_deductions = deductions_for(&after, recipient);
    let inferred = infer_h_group(&recipient_deductions, HGroupProfile::Max);
    assert!(
        inferred.playable_now.contains(&CardId::new(7)),
        "Self-Bluff must tell Bob to blind-play his Finesse Position: {inferred:#?}"
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(bluff),
        "the three-card Bluff must beat the ordinary rank-1 clue: {candidates:#?}"
    );

    let after_blind_play = position(fixture, 3);
    let cathy = after_blind_play.current_player();
    let cathy_deductions = deductions_for(&after_blind_play, cathy);
    let cathy_replay = replay_h_group(&cathy_deductions, HGroupProfile::Max);
    assert!(
        cathy_replay.required_fixes.is_empty(),
        "a resolved Bluff must not leave an ordinary-connection Fix obligation"
    );
    let cathy_candidates = h_group_clue_candidates(&cathy_deductions, HGroupProfile::Max);
    assert_eq!(
        select_h_group_action(&cathy_deductions, HGroupProfile::Max),
        Some(replay_action_at_turn(fixture, 2)),
        "Cathy should give the efficient rank-1 clue after the Bluff resolves: {cathy_candidates:#?}"
    );

    let after_multi_one = position(fixture, 4);
    let donald = after_multi_one.current_player();
    let donald_deductions = deductions_for(&after_multi_one, donald);
    let donald_replay = replay_h_group(&donald_deductions, HGroupProfile::Max);
    let donald_inferences = infer_h_group_from_replay(
        &donald_deductions,
        donald_replay.clone(),
        HGroupProfile::Max,
    );
    assert!(donald_inferences.playable_now.contains(&CardId::new(12)));
    assert!(donald_inferences.playable_now.contains(&CardId::new(13)));
    assert_eq!(
        select_h_group_action(&donald_deductions, HGroupProfile::Max),
        Some(replay_action_at_turn(fixture, 3)),
        "Donald should prefer the playable 1 that advances the opening line"
    );
}

#[test]
fn order_chop_move_protects_alices_red_two() {
    let fixture = p4v0s9();
    let after_skip = position(fixture, 5);
    let alice = after_skip.current_player();
    let deductions = deductions_for(&after_skip, alice);
    let replay = replay_h_group(&deductions, HGroupProfile::Max);

    assert!(
        replay.cards.chop_moved.contains(&CardId::new(0)),
        "signals: {:#?}",
        replay.signals
    );
    assert!(replay.signals.iter().any(|signal| {
        signal.turn == 3
            && signal.actor == DONALD
            && signal.target == Some(ALICE)
            && signal.kind == HGroupMoveKind::OrderChopMove
            && signal.cards == [CardId::new(0)]
    }));
    let order_chop_proposal = replay
        .transitions
        .iter()
        .find(|transition| transition.turn == 3)
        .and_then(|transition| {
            transition.proposals.iter().find(|proposal| {
                replay
                    .signals
                    .get(proposal.signal_range.clone())
                    .is_some_and(|signals| {
                        signals
                            .iter()
                            .any(|signal| signal.kind == HGroupMoveKind::OrderChopMove)
                    })
            })
        })
        .expect("the OCM has a causal rule proposal");
    assert_eq!(order_chop_proposal.rule, HGroupRuleId::ChopMoves);
    assert!(
        order_chop_proposal
            .mutations
            .contains(MutationDomain::ChopMovement)
    );
    let alice_candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(replay_action_at_turn(fixture, 4)),
        "Alice must extinguish the available Play Clue before ending the Early Game: {alice_candidates:#?}",
    );

    let bob_turn = position(fixture, 6);
    let bob = bob_turn.current_player();
    let bob_deductions = deductions_for(&bob_turn, bob);
    let bob_candidates = h_group_clue_candidates(&bob_deductions, HGroupProfile::Max);
    assert_eq!(
        select_h_group_action(&bob_deductions, HGroupProfile::Max),
        Some(replay_action_at_turn(fixture, 5)),
        "the rank-2 clue must load Alice's green 2 behind Donald's promised green 1; candidates: {bob_candidates:#?}",
    );
}

#[test]
fn move_eight_keeps_the_promised_green_one() {
    let fixture = p4v0s9();
    let state = position(fixture, 8);
    let donald = state.current_player();
    let deductions = deductions_for(&state, donald);
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(12))),
        "an unrelated clue must not preempt Donald's promised green 1: {candidates:#?}"
    );
}

#[test]
fn clue_giver_does_not_prompt_their_own_ambiguous_rank_three() {
    let fixture = p4v0s9();
    let state = position(fixture, 14);
    let bob = state.current_player();
    let deductions = deductions_for(&state, bob);
    let replay = replay_h_group(&deductions, HGroupProfile::Max);

    assert!(
        replay.pending_connections.iter().all(|connection| {
            connection.actor != bob || !connection.cards.contains(&CardId::new(5))
        }),
        "Bob cannot knowingly use his merely-compatible rank 3 as his own Prompt: {:#?}",
        replay.pending_connections
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(replay_action_at_turn(fixture, 13))
    );
}

#[test]
fn direct_blue_two_play_clue_persists_until_played() {
    let fixture = p4v0s9();
    let donald = DONALD;
    let blue_two = Card::new(Suit::Blue, Rank::Two);
    let exact_blue_two = IdentitySet::singleton(blue_two);

    let after_clue = position(fixture, 15);
    let clue_deductions = deductions_for(&after_clue, donald);
    let clue_replay = replay_h_group(&clue_deductions, HGroupProfile::Max);
    assert!(
        !clue_replay.signals.has_at_turn(13, HGroupMoveKind::FixClue),
        "a fresh blue clue on Donald's blue 2 is a direct Play Clue, not a Fix: {:#?}",
        clue_replay.signals
    );
    let clue_inferences = infer_h_group(&clue_deductions, HGroupProfile::Max);
    let direct_clue = clue_inferences
        .clues
        .iter()
        .find(|clue| clue.turn == 13 && clue.target == donald)
        .expect("move 14 has a recipient-visible clue interpretation");
    assert_eq!(direct_clue.kind, HGroupClueKind::Play, "{direct_clue:#?}");
    assert_eq!(direct_clue.focus, CardId::new(15));
    assert_eq!(direct_clue.focus_identities, exact_blue_two);
    assert_eq!(
        clue_inferences
            .cards
            .iter()
            .find(|card| card.card == CardId::new(15))
            .map(|card| card.identities),
        Some(exact_blue_two),
        "the recipient must immediately record the direct Play Clue as blue 2: {clue_inferences:#?}"
    );

    let play_turn = position(fixture, 28);
    assert_eq!(play_turn.current_player(), donald);
    let play_deductions = deductions_for(&play_turn, donald);
    let play_inferences = infer_h_group(&play_deductions, HGroupProfile::Max);
    assert_eq!(
        play_inferences
            .cards
            .iter()
            .find(|card| card.card == CardId::new(15))
            .map(|card| card.identities),
        Some(exact_blue_two),
        "later clues must not widen the exact blue-2 Play promise: {play_inferences:#?}"
    );
    assert!(play_inferences.playable_now.contains(&CardId::new(15)));
    assert_eq!(
        select_h_group_action(&play_deductions, HGroupProfile::Max),
        Some(replay_action_at_turn(fixture, 27))
    );
}

#[test]
fn reviewed_cancelled_identity_cannot_turn_a_fresh_clue_into_a_fix() {
    // p4v0s9: the opening y2 layer was cancelled after the y1 Bluff.
    // Later, the p3 layer includes the same older cards as conditional
    // suffixes. Neither membership nor the old y2 claim revives a Fix.
    let fixture = p4v0s9();
    for (clue, card) in [
        (Clue::Suit(Suit::Blue), CardId::new(15)),
        (Clue::Suit(Suit::Red), CardId::new(14)),
    ] {
        let mut state = position(fixture, 14);
        state
            .apply(Action::Clue {
                target: DONALD,
                clue,
            })
            .unwrap();
        for observer in [BOB, DONALD] {
            let d = deductions_for(&state, observer);
            let replay = replay_h_group(&d, HGroupProfile::Max);
            assert!(
                !replay.signals.has_at_turn(13, HGroupMoveKind::FixClue),
                "{clue:?}, {observer:?}"
            );
            assert!(
                replay
                    .pending_connections
                    .iter()
                    .any(|c| c.expected == Card::new(Suit::Purple, Rank::Three)
                        && c.cards.first() == Some(&CardId::new(17)))
            );
            assert!(
                !active_invisibly_clued(&replay.cards.invisibly_clued, &replay.pending_connections)
                    .contains(&card)
            );
        }
    }
    // The original blue promise remains a playable singleton at the audited
    // turn20; the owner's hidden face cannot supply that knowledge.
    let state = position(fixture, 20);
    let d = deductions_for(&state, DONALD);
    assert!(d.view().hands[3].iter().all(|c| c.identity.is_none()));
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    assert!(inferred.playable_now.contains(&CardId::new(15)));
    assert_eq!(
        inferred
            .cards
            .iter()
            .find(|c| c.card == CardId::new(15))
            .unwrap()
            .identities,
        IdentitySet::singleton(Card::new(Suit::Blue, Rank::Two))
    );
}

#[test]
fn move_thirty_one_can_defer_to_a_more_efficient_clue() {
    let fixture = p4v0s9();
    let state = position(fixture, 31);
    let cathy = state.current_player();
    let view = state.view_for(cathy).expect("Cathy has a move-31 view");
    let deductions = LogicalDeductions::new(view.clone()).expect("valid Cathy deductions");
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let green = Action::Clue {
        target: ALICE,
        clue: Clue::Suit(Suit::Green),
    };
    assert_eq!(
        candidates
            .iter()
            .find(|candidate| candidate.action == green)
            .map(|candidate| candidate.action_coverage()),
        Some(2),
        "green promises green 3 and green 4: {candidates:#?}"
    );
    let current_rank_four = Action::Clue {
        target: ALICE,
        clue: Clue::Rank(Rank::Four),
    };
    assert_eq!(
        candidates
            .iter()
            .find(|candidate| candidate.action == current_rank_four)
            .map(|candidate| candidate.action_coverage()),
        Some(2),
        "Cathy sees Donald's nearer green 3, so her rank-4 clue is only a two-action line: {candidates:#?}"
    );

    let after_discard = ProspectiveTransition::discard(
        &view,
        cathy,
        CardId::new(8),
        Card::new(Suit::Red, Rank::One),
    );
    let donald = after_discard.current_player;
    let (donald_deductions, donald_replay) =
        PerspectiveProjector::new(&after_discard, HGroupProfile::Max)
            .project(donald, PerspectiveDepth::NestedRecipients)
            .expect("Donald can see the revealed discard");
    let next_candidates =
        h_group_clue_candidates_from_replay(&donald_deductions, HGroupProfile::Max, &donald_replay);
    let admitted = next_candidates
        .iter()
        .map(|candidate| candidate.action)
        .collect::<Vec<_>>();
    let rejected =
        h_group_rejected_clues_from_replay(&donald_deductions, &donald_replay, &admitted);
    let rank_four = Action::Clue {
        target: ALICE,
        clue: Clue::Rank(Rank::Four),
    };
    let touched = after_discard.hands[0]
        .iter()
        .filter(|card| {
            card.identity
                .is_some_and(|identity| Clue::Rank(Rank::Four).matches(identity))
        })
        .map(|card| card.id)
        .collect::<Vec<_>>();
    let after_rank_four = prospective_clue_view(
        donald_deductions.view(),
        ALICE,
        Clue::Rank(Rank::Four),
        &touched,
    );
    let (_, alice_replay) = projected_h_group_replay(&after_rank_four, HGroupProfile::Max, ALICE)
        .expect("Alice can interpret rank 4");
    assert_eq!(
        next_candidates
            .iter()
            .find(|candidate| candidate.action == rank_four)
            .map(|candidate| candidate.action_coverage()),
        Some(3),
        "Donald sees the blue-3, green-3, green-4 Layered Finesse: candidates={next_candidates:#?}; rejected={rejected:#?}; pending={:#?}; signals={:#?}",
        alice_replay.pending_connections,
        alice_replay.signals
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Discard(CardId::new(8))),
        "Cathy should recover the last clue so Donald can give the three-action Layered Finesse"
    );
}

#[test]
fn rank_four_preserves_the_givers_connector() {
    // Reviewed p4v0s9 turn 31: Cathy's line uses Donald's visible green 3,
    // not another observer's alternative Clandestine line through Bob.
    let state = position(p4v0s9(), 31);
    let view = state.view_for(state.current_player()).unwrap();
    let deductions = LogicalDeductions::new(view.clone()).unwrap();
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let action = Action::Clue {
        target: ALICE,
        clue: Clue::Rank(Rank::Four),
    };
    let candidate = candidates
        .iter()
        .find(|candidate| candidate.action == action)
        .unwrap();
    let outcome =
        crate::h_group::clue_outcome::scheduled_clue_outcome(&view, HGroupProfile::Max, candidate)
            .unwrap();
    assert!(
        outcome.public_actions.iter().any(|action| {
            action.card == CardId::new(32)
                && action.identities == IdentitySet::singleton(Card::new(Suit::Green, Rank::Three))
        }),
        "another observer's Clandestine alternative must not erase Donald's green 3"
    );
}

#[test]
fn move_thirty_three_admits_the_rank_five_clue() {
    let fixture = p4v0s9();
    let state = position(fixture, 33);
    let alice = state.current_player();
    let deductions = deductions_for(&state, alice);
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    let candidates = h_group_clue_candidates_from_replay(&deductions, HGroupProfile::Max, &replay);
    let rank_five = Action::Clue {
        target: CATHY,
        clue: Clue::Rank(Rank::Five),
    };
    let admitted = candidates
        .iter()
        .map(|candidate| candidate.action)
        .collect::<Vec<_>>();
    let rejected = h_group_rejected_clues_from_replay(&deductions, &replay, &admitted);
    assert!(
        admitted.contains(&rank_five),
        "rank 5 must be admitted: rejected={rejected:#?}; state={state:#?}; replay={replay:#?}; candidates={candidates:#?}"
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(rank_five),
        "rank 5 should preempt Alice's parked yellow 4: replay={replay:#?}; candidates={candidates:#?}"
    );

    let after_save = position(fixture, 34);
    let bob = after_save.current_player();
    let bob_deductions = deductions_for(&after_save, bob);
    let bob_replay = replay_h_group(&bob_deductions, HGroupProfile::Max);
    let bob_inferences =
        infer_h_group_from_replay(&bob_deductions, bob_replay.clone(), HGroupProfile::Max);
    assert!(
        bob_replay.pending_connections.iter().any(|connection| {
            connection.actor == bob
                && connection
                    .cards
                    .starts_with(&[CardId::new(34), CardId::new(30)])
                && connection.expected == Card::new(Suit::Green, Rank::Three)
        }),
        "Alice's unrelated Save must preserve Bob's layered obligation: {bob_replay:#?}"
    );
    assert!(
        bob_inferences.playable_now.contains(&CardId::new(34)),
        "Bob must play the first layer, blue 3: {bob_inferences:#?}"
    );
}

#[test]
fn move_thirty_eight_keeps_the_layered_green_three_consistent() {
    let fixture = p4v0s9();
    let state = position(fixture, 38);
    let bob = state.current_player();
    let view = state.view_for(bob).expect("Bob has a view");
    let information_set = crate::InformationSet::new(&view).expect("valid information set");
    let deductions = information_set.deductions();
    let analysis = crate::SupportedConvention::HGroup(HGroupProfile::Max).analyze(deductions);
    let logical = view.hands[bob.index()]
        .iter()
        .map(|card| (card.id, deductions.possible_identities(card.id)))
        .collect::<Vec<_>>();
    let count = information_set.world_count_up_to(&analysis.belief_constraints, 4_096);
    assert!(
        count.worlds() > 0,
        "the demonstrated blue-3/green-3 layer must have a consistent world: logical={logical:#?}; constraints={:#?}",
        analysis.belief_constraints,
    );
}

#[test]
fn move_forty_one_keeps_the_rank_four_focus_due() {
    let fixture = p4v0s9();
    let state = position(fixture, 41);
    let alice = state.current_player();
    let deductions = deductions_for(&state, alice);
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    let green_four = inferred
        .cards
        .iter()
        .find(|card| card.card == CardId::new(20));

    assert!(
        inferred.playable_now.contains(&CardId::new(20)),
        "Donald's rank-4 clue promised the focused green 4 after yellow 4; note={green_four:#?}; clue={:#?}; pending={:#?}; signals={:#?}",
        replay.clues.iter().find(|clue| clue.turn == 31),
        replay.pending_connections,
        replay
            .signals
            .iter()
            .filter(|signal| signal.turn == 31)
            .collect::<Vec<_>>(),
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(20))),
    );
}

#[test]
fn move_forty_two_prefers_both_playable_fives() {
    let fixture = p4v0s9();
    let state = position(fixture, 42);
    let bob = state.current_player();
    let deductions = deductions_for(&state, bob);
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let rank_five = Action::Clue {
        target: DONALD,
        clue: Clue::Rank(Rank::Five),
    };
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(rank_five),
        "rank 5 directly gives Donald both playable 5s: {candidates:#?}"
    );
}

#[test]
fn move_forty_four_plays_the_chop_focused_five_first() {
    let fixture = p4v0s9();
    let state = position(fixture, 44);
    let donald = state.current_player();
    let deductions = deductions_for(&state, donald);
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(21))),
        "the chop-focused green 5 must precede the collateral red 5: {inferred:#?}"
    );
}

#[test]
fn purple_to_donald_does_not_promise_cathys_ambiguous_purple_four() {
    let fixture = p4v0s9();
    let state = position(fixture, 10);
    let bob = state.current_player();
    let view = state.view_for(bob).expect("Bob has a view");
    let donald = DONALD;
    let purple = Clue::Suit(Suit::Purple);
    let touched = view.hands[donald.index()]
        .iter()
        .filter(|card| {
            card.identity
                .is_some_and(|identity| purple.matches(identity))
        })
        .map(|card| card.id)
        .collect::<Vec<_>>();
    let after = prospective_clue_view(&view, donald, purple, &touched);
    let cathy = CATHY;
    let (cathy_deductions, cathy_replay) =
        projected_h_group_replay(&after, HGroupProfile::Max, cathy)
            .expect("Cathy can interpret the prospective clue");
    let inferred = infer_h_group_from_replay(&cathy_deductions, cathy_replay, HGroupProfile::Max);
    let purple_card = inferred
        .cards
        .iter()
        .find(|note| note.card == CardId::new(9))
        .expect("Cathy retains a note for her purple card");

    assert!(
        purple_card
            .identities
            .contains(Card::new(Suit::Purple, Rank::Four))
    );
    assert!(
        purple_card
            .identities
            .contains(Card::new(Suit::Purple, Rank::Five))
    );
    assert!(!inferred.playable_now.contains(&CardId::new(9)));
}

#[test]
fn rank_four_secures_more_than_purple_to_donald() {
    let fixture = p4v0s9();
    let state = position(fixture, 10);
    let bob = state.current_player();
    let deductions = deductions_for(&state, bob);
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(replay_action_at_turn(fixture, 9)),
        "rank 4 uniquely secures Cathy's purple 4 and must not receive a Clarity penalty: {candidates:#?}"
    );
}

#[test]
fn rank_one_trash_chop_move_is_admitted() {
    let fixture = p4v0s9();
    let state = position(fixture, 15);
    let cathy = state.current_player();
    let deductions = deductions_for(&state, cathy);
    let alice_playable = crate::h_group::prospective::subjective_playable_cards(
        deductions.view(),
        HGroupProfile::Max,
        ALICE,
    )
    .expect("Alice has a subjective convention projection");
    let alice_cards = crate::h_group::prospective::subjective_convention_cards(
        deductions.view(),
        HGroupProfile::Max,
        ALICE,
    )
    .expect("Alice has subjective card notes");
    let alice_two = alice_cards
        .iter()
        .find(|card| card.card == CardId::new(0))
        .expect("Alice retains her rank-2 note");
    assert!(
        !alice_two
            .identities
            .contains(Card::new(Suit::Purple, Rank::Two)),
        "Donald's played purple 2 disproves Alice's provisional purple-2 Prompt: {alice_two:#?}"
    );
    assert!(
        alice_playable.contains(&CardId::new(0)),
        "Alice's rank-2 card is already playing before Cathy acts: playable={alice_playable:?}, cards={alice_cards:#?}"
    );
    let bob_playable = crate::h_group::prospective::subjective_playable_cards(
        deductions.view(),
        HGroupProfile::Max,
        BOB,
    )
    .expect("Bob has a subjective convention projection");
    let bob_cards = crate::h_group::prospective::subjective_convention_cards(
        deductions.view(),
        HGroupProfile::Max,
        BOB,
    )
    .expect("Bob has subjective card notes");
    let bob_three = bob_cards
        .iter()
        .find(|card| card.card == CardId::new(5))
        .expect("Bob retains his red-3 note");
    assert!(
        bob_three
            .identities
            .contains(Card::new(Suit::Red, Rank::Three)),
        "Bob's rank-3 possibilities still include its visible red-3 identity: {bob_three:#?}"
    );
    assert!(
        !bob_playable.contains(&CardId::new(5)),
        "Bob's red 3 is not already playing: {bob_playable:?}"
    );
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let redundant_red_fill_in = Action::Clue {
        target: BOB,
        clue: Clue::Suit(Suit::Red),
    };
    assert!(
        candidates
            .iter()
            .all(|candidate| candidate.action != redundant_red_fill_in),
        "red to Bob cannot manufacture a Prompt from Alice's already-playing red 2: {candidates:#?}"
    );
    assert!(
        candidates.iter().any(|candidate| {
            candidate.action == replay_action_at_turn(fixture, 14)
                && candidate.recognition() == ClueRecognition::RecipientReplay
        }),
        "rank 1 on Alice's trash purple 1 must be admitted as a Trash Chop Move: {candidates:#?}"
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(replay_action_at_turn(fixture, 14)),
        "the Trash Chop Move is the best remaining legal clue: {candidates:#?}"
    );
}

#[test]
fn off_chop_trash_moves_both_fours_before_move_twenty() {
    let fixture = p4v0s9();
    let state = position(fixture, 20);
    let donald = state.current_player();
    let deductions = deductions_for(&state, donald);
    let replay = replay_h_group(&deductions, HGroupProfile::Max);

    assert!(replay.cards.chop_moved.contains(&CardId::new(2)));
    assert!(replay.cards.chop_moved.contains(&CardId::new(20)));
    assert!(replay.signals.iter().any(|signal| {
        signal.turn == 14
            && signal.kind == HGroupMoveKind::TrashChopMove
            && signal.cards == [CardId::new(20), CardId::new(2)]
    }));
    let gotten = replay.gotten_from(&replay.promptable());
    assert_eq!(
        chop(&replay.hands[0], &gotten),
        Some(CardId::new(24)),
        "Alice's green 1 is chop after both 4s are Chop Moved"
    );
    let rank_four_touched = [CardId::new(2), CardId::new(20)];
    assert_eq!(
        focus(
            &replay.hands[0],
            &rank_four_touched,
            chop(&replay.hands[0], &gotten),
            &gotten,
        ),
        Some(CardId::new(20)),
        "a rank-4 reclue is leftmost-focused on Alice's green 4"
    );
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let illegal_rank_four = Action::Clue {
        target: ALICE,
        clue: Clue::Rank(Rank::Four),
    };
    assert!(
        candidates
            .iter()
            .all(|candidate| candidate.action != illegal_rank_four),
        "rank 4 cannot borrow the Yellow-4 Reverse Finesse when it focuses green 4: {candidates:#?}"
    );
}

#[test]
fn move_twenty_admits_the_visible_reverse_finesse() {
    let fixture = p4v0s9();
    let state = position(fixture, 20);
    let donald = state.current_player();
    let view = state.view_for(donald).expect("Donald has a view");
    let deductions = LogicalDeductions::new(view.clone()).expect("valid deductions");
    let expected = replay_action_at_turn(fixture, 19);
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let touched = view.hands[0]
        .iter()
        .filter(|card| {
            card.identity
                .is_some_and(|identity| Clue::Suit(Suit::Yellow).matches(identity))
        })
        .map(|card| card.id)
        .collect::<Vec<_>>();
    let after = prospective_clue_view(&view, ALICE, Clue::Suit(Suit::Yellow), &touched);
    let (_recipient_deductions, recipient_replay) =
        projected_h_group_replay(&after, HGroupProfile::Max, ALICE)
            .expect("recipient replay succeeds");
    let interpretation = recipient_replay
        .clues
        .last()
        .expect("the prospective clue has an interpretation");
    let yellow_four = Card::new(Suit::Yellow, Rank::Four);
    assert_eq!(interpretation.kind, HGroupClueKind::Play);
    assert_eq!(interpretation.focus, CardId::new(2));
    assert_eq!(
        interpretation.focus_identities,
        IdentitySet::singleton(yellow_four)
    );
    let new_connections = recipient_replay
        .pending_connections
        .iter()
        .filter(|connection| connection.focus == CardId::new(2))
        .map(|connection| {
            (
                connection.actor,
                connection.cards.clone(),
                connection.expected,
                connection.kind,
                connection.focus_identity,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        new_connections,
        vec![
            (
                CATHY,
                vec![CardId::new(26)],
                Card::new(Suit::Yellow, Rank::Two),
                HGroupConnectionKind::Finesse,
                yellow_four,
            ),
            (
                BOB,
                vec![CardId::new(4)],
                Card::new(Suit::Yellow, Rank::Three),
                HGroupConnectionKind::Prompt,
                yellow_four,
            ),
        ]
    );
    assert!(recipient_replay.signals.iter().any(|signal| {
        signal.turn == 19
            && signal.kind == HGroupMoveKind::ReverseFinesse
            && signal.cards == [CardId::new(26)]
    }));
    assert_eq!(
        expected,
        Action::Clue {
            target: ALICE,
            clue: Clue::Suit(Suit::Yellow),
        }
    );
    assert!(
        candidates.iter().any(|candidate| {
            candidate.action == expected
                && candidate.recognition() == ClueRecognition::RecipientReplay
                && candidate.score() == 373
        }),
        "the Yellow-2 Reverse Finesse must retain its full strategic value: {candidates:#?}"
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(expected),
        "the multi-player setup must be allowed to park Donald's blue 2: {candidates:#?}"
    );
}

#[test]
fn move_twenty_two_rejects_a_good_touch_duplicate() {
    let fixture = p4v0s9();
    let state = position(fixture, 22);
    let bob = state.current_player();
    let deductions = deductions_for(&state, bob);
    let inferred = infer_h_group(&deductions, HGroupProfile::Max);
    let existing_red_three = inferred
        .cards
        .iter()
        .find(|card| card.card == CardId::new(5))
        .expect("Bob retains the opening rank-3 card");
    assert!(
        existing_red_three
            .identities
            .contains(Card::new(Suit::Red, Rank::Three)),
        "Bob's own promised 3 can still be red 3, so he may not duplicate it"
    );

    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let duplicate_red = Action::Clue {
        target: DONALD,
        clue: Clue::Suit(Suit::Red),
    };
    assert!(
        candidates
            .iter()
            .all(|candidate| candidate.action != duplicate_red),
        "red to Donald illegally duplicates Bob's promised red 3 ({existing_red_three:?}): {candidates:#?}"
    );

    let redundant_yellow = Action::Clue {
        target: CATHY,
        clue: Clue::Suit(Suit::Yellow),
    };
    let redundant_two = Action::Clue {
        target: CATHY,
        clue: Clue::Rank(Rank::Two),
    };
    assert!(
        candidates.iter().all(|candidate| {
            candidate.action != redundant_yellow && candidate.action != redundant_two
        }),
        "Cathy's yellow 2 is already playing from the move-20 Reverse Finesse, so a direct fill-in has no Minimum Clue Value: {candidates:#?}"
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(replay_action_at_turn(fixture, 21)),
        "purple to Donald is the remaining valuable play clue: {candidates:#?}"
    );

    let after = position(fixture, 23);
    let cathy = after.current_player();
    let cathy_deductions = deductions_for(&after, cathy);
    let cathy_replay = replay_h_group(&cathy_deductions, HGroupProfile::Max);
    assert!(
        cathy_replay.pending_connections.iter().any(|connection| {
            connection.actor == cathy
                && connection.cards == [CardId::new(26)]
                && connection.expected == Card::new(Suit::Yellow, Rank::Two)
                && connection.focus == CardId::new(2)
                && connection.kind == HGroupConnectionKind::Finesse
        }),
        "the unrelated purple clue must preserve Cathy's move-20 Reverse Finesse: {:#?}",
        cathy_replay.pending_connections,
    );
    assert_eq!(
        select_h_group_action(&cathy_deductions, HGroupProfile::Max),
        Some(replay_action_at_turn(fixture, 22)),
        "Cathy must blind-play yellow 2 before taking an unrelated discard",
    );
}

/// <https://hanabi.github.io/level-4/#the-5s-chop-move-5cm>
#[test]
fn move_twenty_five_treats_rank_five_as_a_five_chop_move() {
    let fixture = p4v0s9();
    let state = position(fixture, 25);
    let alice = state.current_player();
    let deductions = deductions_for(&state, alice);
    let rank_five = Action::Clue {
        target: DONALD,
        clue: Clue::Rank(Rank::Five),
    };
    let candidates = h_group_clue_candidates(&deductions, HGroupProfile::Max);
    let kinds = prospective_clue_signal_kinds(
        deductions.view(),
        HGroupProfile::Max,
        DONALD,
        Clue::Rank(Rank::Five),
        &[CardId::new(21), CardId::new(29)],
    );
    let after_five = prospective_clue_view(
        deductions.view(),
        DONALD,
        Clue::Rank(Rank::Five),
        &[CardId::new(21), CardId::new(29)],
    );
    let (_, donald_replay) = projected_h_group_replay(&after_five, HGroupProfile::Max, DONALD)
        .expect("Donald has a prospective replay");
    let five_chop_move = donald_replay
        .signals
        .iter()
        .find(|signal| signal.turn == 24 && signal.kind == HGroupMoveKind::FiveChopMove)
        .expect("Donald must recognize the 5CM");
    assert_eq!(five_chop_move.cards, vec![CardId::new(14)]);
    assert!(
        kinds.contains(&HGroupMoveKind::FiveChopMove),
        "rank 5 to Donald must be interpreted as a 5CM on his red 3: {kinds:?}; candidates={candidates:#?}"
    );
    assert!(
        candidates
            .iter()
            .all(|candidate| candidate.action != rank_five),
        "the 5CM protects a duplicate red 3 that is already promised elsewhere, so it has no Minimum Clue Value: {candidates:#?}"
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(replay_action_at_turn(fixture, 24)),
        "rank 4 to Cathy is the first convention-valid line after rejecting the valueless 5CM: {candidates:#?}",
    );
}

#[test]
fn move_twenty_seven_keeps_the_rank_four_focus_due() {
    let fixture = p4v0s9();
    let state = position(fixture, 27);
    let cathy = state.current_player();
    let deductions = deductions_for(&state, cathy);
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    let inferred = infer_h_group_from_replay(&deductions, replay.clone(), HGroupProfile::Max);

    assert!(
        inferred.playable_now.contains(&CardId::new(28)),
        "Bob's red-3 Prompt demonstrates that the rank-4 focus is red 4 and due: clues={:#?}; pending={:#?}; transitions={:#?}; cards={:#?}",
        replay.clues,
        replay.pending_connections,
        replay.transitions,
        inferred.cards,
    );
}

#[test]
fn move_thirty_keeps_the_parked_yellow_three_prompt() {
    let fixture = p4v0s9();
    let state = position(fixture, 30);
    let bob = state.current_player();
    let deductions = deductions_for(&state, bob);
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    let inferred = infer_h_group_from_replay(&deductions, replay.clone(), HGroupProfile::Max);

    assert!(
        inferred.playable_now.contains(&CardId::new(4)),
        "Bob's original yellow-3 Prompt remains parked while he demonstrates red 3: pending={:#?}; transitions={:#?}; cards={:#?}",
        replay.pending_connections,
        replay.transitions,
        inferred.cards,
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(replay_action_at_turn(fixture, 29)),
        "the parked, physically clued yellow 3 has Priority over an invisible duplicate; excluded={:?}; claims={:#?}; pending={:#?}",
        replay.cards.facts.excluded_identities(CardId::new(4)),
        replay.cards.facts.identity_claims(),
        replay.pending_connections,
    );
}

#[test]
fn reviewed_hard_three_retains_only_the_shared_first_response() {
    // Reviewed p4v0s9 T1: all five possible 3s require Bob's newest
    // card first. The second connector remains ambiguous and is not promised.
    let fixture = p4v0s9();
    let state = position(fixture, 2);
    let deductions = deductions_for(&state, BOB);
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    let notes = convention_card_inferences(&deductions, &replay);
    let first = notes
        .iter()
        .find(|note| note.card == CardId::new(7))
        .unwrap();
    assert!(first.finessed && first.play_obligation.is_some());
    assert!(
        first
            .identities
            .iter()
            .all(|identity| identity.rank == Rank::One)
    );
    assert!(
        notes
            .iter()
            .find(|note| note.card == CardId::new(6))
            .unwrap()
            .play_obligation
            .is_none()
    );
    for control in 0..5 {
        let mut altered = replay.clone();
        let clue = altered.clues.last_mut().unwrap();
        match control {
            0 => {
                clue.hypotheses.pop();
            }
            1 => clue.hypotheses[0].connection_steps[0].cards = vec![CardId::new(6)],
            2 => clue.hypotheses[0].connection_steps.clear(),
            3 => clue.hypotheses[0].connection_steps[0].expected = Card::new(Suit::Red, Rank::Two),
            _ => {
                let mut alternative = clue.hypotheses[0].clone();
                alternative.connection_steps.clear();
                clue.hypotheses.push(alternative);
            }
        }
        let knowledge = build_convention_knowledge(&deductions, &altered);
        let notes = knowledge.project(&deductions);
        assert!(
            notes
                .iter()
                .find(|note| note.card == CardId::new(7))
                .unwrap()
                .play_obligation
                .is_none(),
            "control {control}"
        );
    }
    let before = position(fixture, 1);
    let giver = deductions_for(&before, ALICE);
    assert!(
        h_group_clue_candidates(&giver, HGroupProfile::Max)
            .iter()
            .any(|candidate| candidate.action == replay_action_at_turn(fixture, 0))
    );
    assert_eq!(
        select_h_group_action(&deductions, HGroupProfile::Max),
        Some(Action::Play(CardId::new(7)))
    );
}

#[test]
fn reviewed_projected_twos_respect_givers_ambiguous_good_touch() {
    // p4v0s9 T3 fixture forecast, hypothetical T6: Alice clues Bob's g2
    // at5. Bob knows y2/g2 and cannot safely touch Alice's r2 and g2.
    let mut state = position(p4v0s9(), 5);
    state
        .apply(Action::Clue {
            target: BOB,
            clue: Clue::Rank(Rank::Two),
        })
        .unwrap();
    let action = Action::Clue {
        target: ALICE,
        clue: Clue::Rank(Rank::Two),
    };
    for projected in [false, true] {
        let mut view = state.view_for(BOB).unwrap();
        if projected {
            for (owner, hand) in view.hands.iter_mut().enumerate() {
                for card in hand {
                    if owner == 2 || card.id.index() > 16 {
                        card.identity = None;
                    }
                }
            }
        }
        let d = LogicalDeductions::new(view).unwrap();
        let r = replay_h_group(&d, HGroupProfile::Max);
        let notes = convention_card_inferences(&d, &r);
        let own = notes
            .iter()
            .find(|note| note.card == CardId::new(16))
            .unwrap();
        assert!(own.identities.contains(Card::new(Suit::Green, Rank::Two)));
        assert!(own.identities.contains(Card::new(Suit::Yellow, Rank::Two)));
        let touched = [CardId::new(0), CardId::new(3)];
        let clued = r.promptable();
        let context = crate::h_group::admission::GoodTouchContext {
            view: d.view(),
            newly_touched: &touched,
            clue: Some((Clue::Rank(Rank::Two), &touched)),
            explicitly_clued: &clued,
            fixed_cards: r.cards.facts.fixed_cards(),
            convention_cards: &notes,
        };
        assert!(!crate::h_group::admission::good_touch(context));
        let mut clarified = notes.clone();
        clarified
            .iter_mut()
            .find(|note| note.card == CardId::new(16))
            .unwrap()
            .identities = IdentitySet::singleton(Card::new(Suit::Yellow, Rank::Two));
        assert!(crate::h_group::admission::good_touch(
            crate::h_group::admission::GoodTouchContext {
                convention_cards: &clarified,
                ..context
            }
        ));
        assert!(
            !h_group_clue_candidates(&d, HGroupProfile::Max)
                .iter()
                .any(|candidate| candidate.action == action)
        );
    }
}

#[test]
fn reviewed_five_pull_requires_the_recipients_response() {
    // p4v0s9 T5: 5s to Cathy would physically pull p1 #10, but the shared
    // recipient interpreter reads a Stall. The generator takes the 5
    // technique from that reading, so it never claims a 5 Pull (or its
    // response) that no player reads, and the clue is not admitted.
    let state = position(p4v0s9(), 5);
    let d = deductions_for(&state, ALICE);
    let action = Action::Clue {
        target: CATHY,
        clue: Clue::Rank(Rank::Five),
    };
    let replay = replay_h_group(&d, HGroupProfile::Max);
    let proposals = crate::h_group::interpretation::h_group_clue_candidates_from_replay_inner(
        &d,
        HGroupProfile::Max,
        &replay,
    );
    assert!(
        proposals
            .iter()
            .filter(|candidate| candidate.action == action)
            .all(|candidate| {
                candidate.move_kind() != Some(HGroupMoveKind::FivePull)
                    && candidate.required_response().is_none()
            })
    );
    let clues = h_group_clue_candidates(&d, HGroupProfile::Max);
    assert!(!clues.iter().any(|candidate| candidate.action == action));
    assert!(
        clues
            .iter()
            .any(|candidate| candidate.action == replay_action_at_turn(p4v0s9(), 4))
    );
}

/// The reported (hypothetical) projection from reviewed p4v0s9 #7, after
/// `actions` of its moves: blue to Alice, two plays, blue to Donald, two
/// plays, the play of card 3, then 5s to Cathy.
fn turn_seven_projection(actions: usize) -> FullState {
    let mut state = position(p4v0s9(), 7);
    let line = [
        Action::Clue {
            target: ALICE,
            clue: Clue::Suit(Suit::Blue),
        },
        Action::Play(CardId::new(12)),
        Action::Play(CardId::new(1)),
        Action::Clue {
            target: DONALD,
            clue: Clue::Suit(Suit::Blue),
        },
        Action::Play(CardId::new(10)),
        Action::Play(CardId::new(15)),
        Action::Play(CardId::new(3)),
        Action::Clue {
            target: CATHY,
            clue: Clue::Rank(Rank::Five),
        },
    ];
    for action in &line[..actions] {
        state.apply(*action).expect("legal branch action");
    }
    state
}

#[test]
fn reviewed_first_touch_of_chop_moved_collateral_keeps_good_touch() {
    // p4v0s9 T6: rank2 first touches Alice's OCM-protected r2 #0
    // alongside focus g2 #3. Branch follows the reported T6 projection.
    let before = deductions_for(&position(p4v0s9(), 7), ALICE);
    let replay = replay_h_group(&before, HGroupProfile::Max);
    let clue = replay.clues.iter().find(|clue| clue.turn == 5).unwrap();
    assert!(
        clue.non_focus_identities
            .iter()
            .any(|(card, _)| *card == CardId::new(0))
    );
    let mut state = turn_seven_projection(6);
    let d = deductions_for(&state, ALICE);
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    assert!(
        inferred
            .cards
            .iter()
            .find(|note| note.card == CardId::new(3))
            .unwrap()
            .identities
            .contains(Card::new(Suit::Green, Rank::Two)),
        "the demonstrated g1 before Alice's first turn must not erase delayed g2"
    );
    state.apply(Action::Play(CardId::new(3))).unwrap();
    for masked in [false, true] {
        let mut view = state.view_for(ALICE).unwrap();
        if masked {
            for (owner, hand) in view.hands.iter_mut().enumerate() {
                for card in hand {
                    if owner == 1 || card.id.index() >= 18 {
                        card.identity = None;
                    }
                }
            }
        }
        let d = LogicalDeductions::new(view).unwrap();
        let inferred = infer_h_group(&d, HGroupProfile::Max);
        let note = inferred
            .cards
            .iter()
            .find(|note| note.card == CardId::new(0))
            .unwrap();
        assert!(!note.identities.contains(Card::new(Suit::Green, Rank::Two)));
        assert!(note.identities.contains(Card::new(Suit::Red, Rank::Two)));
        assert!(inferred.playable_now.contains(&CardId::new(0)));
    }
    // The untouched chop-moved card had no such Good Touch promise.
    let untouched = position(p4v0s9(), 6);
    let d = deductions_for(&untouched, ALICE);
    let inferred = infer_h_group(&d, HGroupProfile::Max);
    assert!(!inferred.playable_now.contains(&CardId::new(0)));
}

#[test]
fn reviewed_delayed_red_three_uses_givers_visible_nonduplicate() {
    // Human-reviewed p4v0s9 T6 projection, at Cathy's T15. The alternate
    // identities below explicitly condition on Bob not holding r3; they are
    // not changes to the fixture or identities Bob may assume in his forecast.
    let state = turn_seven_projection(8);
    let red = Action::Clue {
        target: DONALD,
        clue: Clue::Suit(Suit::Red),
    };
    for suit in [Suit::Red, Suit::Blue, Suit::Green, Suit::Purple] {
        let mut view = state.view_for(CATHY).unwrap();
        view.hands[1][1].identity = Some(Card::new(suit, Rank::Three));
        for hand in &mut view.hands {
            for card in hand {
                if card.id.index() >= 18 {
                    card.identity = None;
                }
            }
        }
        let d = LogicalDeductions::new(view.clone()).unwrap();
        let candidates = h_group_clue_candidates(&d, HGroupProfile::Max);
        assert_eq!(
            candidates.iter().any(|c| c.action == red),
            suit != Suit::Red
        );
        if suit == Suit::Red {
            continue;
        }
        assert_eq!(select_h_group_action(&d, HGroupProfile::Max), Some(red));
        let after = prospective_clue_view(&view, DONALD, Clue::Suit(Suit::Red), &[CardId::new(14)]);
        let (donald, replay) =
            projected_h_group_replay(&after, HGroupProfile::Max, DONALD).unwrap();
        let inferred = infer_h_group_from_replay(&donald, replay, HGroupProfile::Max);
        assert!(!inferred.playable_now.contains(&CardId::new(14)));
        assert_ne!(inferred.chops[3], Some(CardId::new(14)));
        let after = perspective::ProspectiveTransition::discard(
            &after,
            DONALD,
            CardId::new(17),
            Card::new(Suit::Purple, Rank::Three),
        );
        let after = prospective_play_view(
            &after,
            ALICE,
            CardId::new(0),
            Card::new(Suit::Red, Rank::Two),
        );
        let (donald, replay) =
            projected_h_group_replay(&after, HGroupProfile::Max, DONALD).unwrap();
        let inferred = infer_h_group_from_replay(&donald, replay, HGroupProfile::Max);
        assert!(
            inferred.playable_now.contains(&CardId::new(14)),
            "{suit:?}: {inferred:#?}"
        );
        // Bob's source view still lacks Cathy's visible nonduplicate evidence.
        for held in &mut view.hands[1] {
            held.identity = None;
        }
        let masked = LogicalDeductions::new(view).unwrap();
        assert!(
            !h_group_clue_candidates(&masked, HGroupProfile::Max)
                .iter()
                .any(|c| c.action == red)
        );
    }
}
