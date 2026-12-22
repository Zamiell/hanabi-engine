use super::*;
use hanabi_core::{Action, Card, CardId, Clue, PlayerId, Rank, Suit};

#[test]
fn reviewed_first_replay_five_stall_cannot_override_a_normal_play_clue() {
    // p4v0s415 T5: reviewed yellow to Cathy gets y3 and y5. The
    // alternative 5 Stall cannot use FPE: y3 is not currently playable.
    let fixture = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
    ))
    .unwrap();
    let state = fixture.state_at_turn(4).unwrap();
    let view = state.view_for(state.current_player()).unwrap();
    let deductions = LogicalDeductions::new(view.clone()).unwrap();
    let yellow = Action::Clue {
        target: PlayerId::new(2),
        clue: Clue::Suit(Suit::Yellow),
    };
    let five = Action::Clue {
        target: PlayerId::new(2),
        clue: Clue::Rank(Rank::Five),
    };
    for profile in ["9".parse().unwrap(), HGroupProfile::Max] {
        let replay = super::super::replay_h_group(&deductions, profile);
        let compiled = compile(&deductions, profile, &replay);
        assert!(compiled.admitted.iter().any(|c| c.action == yellow));
        assert!(!compiled.admitted.iter().any(|c| c.action == five));
        assert!(
            compiled.rejected.iter().any(|c| c.action == five
                && c.reason == crate::ConventionRejectionReason::StallPrecedence)
        );
        // Removing the competing proposal tests precedence only; this is
        // not an assertion that the Stall is optimal in the real position.
        let stalls = super::super::interpretation::h_group_clue_candidates_from_replay_inner(
            &deductions,
            profile,
            &replay,
        )
        .into_iter()
        .filter(|c| c.action == five)
        .collect();
        let alone = validate_proposals(&deductions, profile, &replay, stalls);
        assert!(alone.admitted.iter().any(|c| c.action == five));
        // A conditional alternative is not proof that a normal clue is
        // available; test this at the shared admission boundary.
        let normal = *compiled
            .admitted
            .iter()
            .find(|c| c.action == yellow)
            .unwrap();
        let stall = *alone.admitted.iter().find(|c| c.action == five).unwrap();
        let mut retained = vec![normal, stall];
        retained[0].checks.response_safety.verdict = crate::PrincipleVerdict::Unresolved;
        enforce_five_stall_precedence(
            &deductions,
            profile,
            &replay,
            &mut retained,
            &mut Vec::new(),
        );
        assert!(retained.iter().any(|c| c.action == five));
    }
    let result = crate::analyze_position(
        &view,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig {
            objective: crate::PlanningObjective::PerfectScore,
            ..crate::PlannerConfig::default()
        },
    )
    .unwrap();
    assert_eq!(result.planner.best_action, yellow);
}

#[test]
fn proposed_bluff_must_prove_its_declared_response() {
    // Counterfactual from recorded p4v0s1 turn 3, not an optimal-move oracle:
    // blue to Bob, 1s to Alice, y1, b1. Unknown draws remain blank.
    let fixture = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "../../../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"
    ))
    .unwrap();
    let state = fixture.state_at_turn(2).unwrap();
    let mut view = state.view_for(PlayerId::new(2)).unwrap();
    for (giver, target, clue, touched) in [
        (
            2,
            1,
            Clue::Suit(Suit::Blue),
            vec![CardId::new(4), CardId::new(6)],
        ),
        (3, 0, Clue::Rank(Rank::One), vec![CardId::new(1)]),
    ] {
        view = super::super::ProspectiveTransition::clue_by(
            &view,
            PlayerId::new(giver),
            PlayerId::new(target),
            clue,
            &touched,
        );
    }
    for (actor, card, identity) in [
        (0, 1, Card::new(Suit::Yellow, Rank::One)),
        (1, 4, Card::new(Suit::Blue, Rank::One)),
    ] {
        view = super::super::ProspectiveTransition::successful_play(
            &view,
            PlayerId::new(actor),
            CardId::new(card),
            identity,
        );
    }
    let (d, replay) = super::super::PerspectiveProjector::new(&view, HGroupProfile::Max)
        .project(
            view.current_player,
            super::super::PerspectiveDepth::NestedRecipients,
        )
        .unwrap();
    let purple = Action::Clue {
        target: PlayerId::new(1),
        clue: Clue::Suit(Suit::Purple),
    };
    // Inject a proposal to test the boundary itself. Generators may stop
    // proposing this meaning, but a future generator must not bypass proof.
    let mut proposal = ClueProposal::new(
        purple,
        Some(super::super::HGroupMoveKind::Bluff),
        super::super::ClueValue::new(334),
        super::super::CluePurpose::Advanced,
        super::super::ClueSchedule::new(false, false),
        0,
    );
    proposal.set_required_response(Some((PlayerId::new(3), CardId::new(12))));
    let batch = super::super::with_prospective_analysis_cache(d.view(), HGroupProfile::Max, || {
        validate_proposals(&d, HGroupProfile::Max, &replay, vec![proposal])
    });
    assert!(
        batch
            .rejected
            .iter()
            .any(|rejected| rejected.action == purple
                && rejected.reason == crate::ConventionRejectionReason::UnprovenResponse),
        "{batch:#?}"
    );
    assert!(
        !batch
            .admitted
            .iter()
            .any(|candidate| candidate.action == purple
                && candidate.move_kind() == Some(super::super::HGroupMoveKind::Bluff))
    );
    // The actual finesse-position card is Donald's own due play. His clued
    // 3 is Prompted as purple 3 (the giver's hidden cards cannot be
    // connectors), so his Finesse plus Prompt complete the connection and
    // he has no pass-back. The response is therefore proven.
    // <https://hanabi.github.io/level-2/#the-prompt>
    proposal.set_required_response(Some((PlayerId::new(3), CardId::new(15))));
    let proven = validate_proposals(&d, HGroupProfile::Max, &replay, vec![proposal]);
    assert!(
        !proven
            .rejected
            .iter()
            .any(|r| r.reason == crate::ConventionRejectionReason::UnprovenResponse),
        "{proven:#?}"
    );
}
