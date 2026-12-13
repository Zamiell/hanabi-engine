//! The only construction boundary for convention-admitted clues.
use super::{
    ClueProposal, HGroupProfile, HGroupState, LogicalDeductions, RejectedConventionAction,
    apply_strategic_clue_values, recipient_replay_assessment,
};
use std::ops::Deref;

/// Immutable admitted action. Generators can construct only `ClueProposal`.
#[derive(Clone, Copy, Debug)]
pub(super) struct CompiledClueAction {
    proposal: ClueProposal,
    checks: [crate::CluePrincipleCheck; 3],
}

impl Deref for CompiledClueAction {
    type Target = ClueProposal;
    fn deref(&self) -> &Self::Target {
        &self.proposal
    }
}

impl CompiledClueAction {
    pub(super) fn explanation(self) -> crate::ClueExplanation {
        let mut explanation = self.proposal.explanation();
        explanation.validation = self.checks.to_vec();
        explanation
    }
    pub(super) fn conditional(self) -> bool {
        self.checks
            .iter()
            .any(|check| check.verdict == crate::PrincipleVerdict::Unresolved)
    }
    pub(super) const fn checks(self) -> [crate::CluePrincipleCheck; 3] {
        self.checks
    }
    #[cfg(test)]
    pub(super) const fn proposal(self) -> ClueProposal {
        self.proposal
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct ClueCompilation {
    pub(super) admitted: Vec<CompiledClueAction>,
    pub(super) rejected: Vec<RejectedConventionAction>,
}

pub(super) fn compile(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    replay: &HGroupState,
) -> ClueCompilation {
    let proposals = super::interpretation::h_group_clue_candidates_from_replay_inner(
        deductions, profile, replay,
    );
    let mut compilation = validate_proposals(deductions, profile, replay, proposals);
    if compilation.admitted.is_empty() {
        let fallback = super::interpretation::fallback_clue_proposals(deductions, profile, replay);
        let extra = validate_proposals(deductions, profile, replay, fallback);
        compilation.admitted.extend(extra.admitted);
        compilation.rejected.extend(extra.rejected);
    }
    compilation
}

/// Recognition is the single source of a Tempo Clue's meaning. A proposal may
/// not admit a clue under a kind the giver's own reading contradicts: a clue
/// read as a Tempo Clue carries a Tempo kind (or another kind that reading
/// also records), and a Tempo kind needs that reading.
/// <https://hanabi.github.io/level-6/#the-tempo-clue>
fn contradicts_tempo_reading(
    view: &hanabi_core::PlayerView,
    profile: HGroupProfile,
    proposal: &ClueProposal,
) -> bool {
    let hanabi_core::Action::Clue { target, clue } = proposal.action else {
        return false;
    };
    let Some(kind) = proposal.move_kind() else {
        return false;
    };
    let tempo_kind = matches!(
        kind,
        super::HGroupMoveKind::TempoClue | super::HGroupMoveKind::TempoClueChopMove
    );
    let touched = view.hands[target.index()]
        .iter()
        .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
        .map(|card| card.id)
        .collect::<Vec<_>>();
    let Some(record) =
        super::prospective::prospective_tempo_reading(view, profile, target, clue, &touched)
    else {
        return tempo_kind;
    };
    let named = match record.reading {
        super::facts::TempoReading::Valuable | super::facts::TempoReading::Stall => {
            super::HGroupMoveKind::TempoClue
        }
        super::facts::TempoReading::ChopMove { .. } => super::HGroupMoveKind::TempoClueChopMove,
    };
    if tempo_kind {
        return kind != named;
    }
    // The giver's own reading names a Tempo Clue; another kind must be one
    // that same reading records.
    !super::prospective::compiled_prospective_clue(view, profile, target, clue, &touched)
        .and_then(|compiled| compiled.signal_kinds(view.current_player))
        .is_some_and(|kinds| kinds.contains(&kind))
}

/// Whether the giver's own reading of the clue records `kind`, or the
/// specific convention a generic kind stands for (an Ejection proposal is
/// read as, say, a 5 Color Ejection). Recognition names a clue; generation
/// only proposes it.
pub(in crate::h_group) fn reading_names(
    view: &hanabi_core::PlayerView,
    profile: HGroupProfile,
    target: hanabi_core::PlayerId,
    clue: hanabi_core::Clue,
    touched: &[hanabi_core::CardId],
    kind: super::HGroupMoveKind,
) -> bool {
    use super::HGroupMoveKind as K;
    let kinds = super::prospective::prospective_team_clue_signal_kinds(
        view, profile, target, clue, touched,
    );
    let family = |suffix: &str| {
        kinds
            .iter()
            .any(|read| format!("{read:?}").ends_with(suffix))
    };
    kinds.contains(&kind)
        || match kind {
            K::Ejection => family("Ejection"),
            K::Discharge => family("Discharge"),
            // A Burn is a stall the Level-9 table permits; recognition
            // records the generic Stall when no exact permission applies.
            K::Burn => kinds.contains(&K::Stall),
            // Recognition records an Anxiety Play when the locked player
            // plays, not when the clue is given; the clue itself only needs a
            // reading (p4v0s3 #30: 4 to Alice reads as a Play Clue).
            // https://hanabi.github.io/level-9/#the-anxiety-play-forcing-a-locked-player-to-play
            K::AnxietyPlay => kinds.iter().any(|read| {
                !matches!(
                    read,
                    K::Context
                        | K::Extra
                        | K::SuboptimalConnection
                        | K::FocusInversion
                        | K::Priority
                )
            }),
            // A Save Clue whose touched cards all play now also gets those
            // plays (p4v0s9 #42: 5 to Donald on two playable 5s).
            K::PlayClue => {
                kinds.contains(&K::SaveClue)
                    && touched.iter().all(|card| {
                        super::sight_of(view, *card)
                            .is_seen_as(|identity| super::is_playable_now(view, identity))
                    })
            }
            _ => false,
        }
}

/// Every proposal must carry a kind its giver's own reading records.
fn contradicts_giver_reading(
    view: &hanabi_core::PlayerView,
    profile: HGroupProfile,
    proposal: &ClueProposal,
) -> bool {
    if contradicts_tempo_reading(view, profile, proposal) {
        return true;
    }
    let hanabi_core::Action::Clue { target, clue } = proposal.action else {
        return false;
    };
    let Some(kind) = proposal.move_kind() else {
        return false;
    };
    let touched = view.hands[target.index()]
        .iter()
        .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
        .map(|card| card.id)
        .collect::<Vec<_>>();
    !reading_names(view, profile, target, clue, &touched, kind)
}

/// Generation proposes every save as a generic Save Clue. When the giver's
/// own reading records an 8 Clue Save, the clue is admitted under that name,
/// so that policy and explanations see the convention actually used.
/// <https://hanabi.github.io/level-9/#the-8-clue-save-8cs>
fn name_eight_clue_save(
    view: &hanabi_core::PlayerView,
    profile: HGroupProfile,
    proposal: &mut ClueProposal,
) {
    let hanabi_core::Action::Clue { target, clue } = proposal.action else {
        return;
    };
    if proposal.move_kind() != Some(super::HGroupMoveKind::SaveClue) {
        return;
    }
    let touched = view.hands[target.index()]
        .iter()
        .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
        .map(|card| card.id)
        .collect::<Vec<_>>();
    if super::prospective::prospective_team_clue_signal_kinds(view, profile, target, clue, &touched)
        .contains(&super::HGroupMoveKind::EightClueSave)
    {
        proposal.name_specific_kind(super::HGroupMoveKind::EightClueSave);
    }
}

fn validate_proposals(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    replay: &HGroupState,
    proposals: Vec<ClueProposal>,
) -> ClueCompilation {
    let mut retained = Vec::new();
    let mut evidence = Vec::new();
    let mut rejected = Vec::new();
    for mut proposal in proposals {
        crate::budget::checkpoint();
        assert!(proposal.validate().is_ok(), "malformed clue proposal");
        if contradicts_giver_reading(deductions.view(), profile, &proposal) {
            rejected.push(RejectedConventionAction {
                action: proposal.action,
                reason: crate::ConventionRejectionReason::NoConventionMeaning,
                validation: None,
            });
            continue;
        }
        name_eight_clue_save(deductions.view(), profile, &mut proposal);
        let outcome =
            super::clue_outcome::scheduled_clue_outcome(deductions.view(), profile, &proposal);
        let validation = super::principle_validation::validate(
            deductions,
            profile,
            replay,
            &proposal,
            outcome.as_ref(),
        );
        if let Some(reason) = validation.rejection {
            rejected.push(RejectedConventionAction {
                action: proposal.action,
                reason,
                validation: Some(validation.checks),
            });
        } else {
            proposal.set_recognition(recipient_replay_assessment(
                deductions.view(),
                profile,
                &proposal,
            ));
            if let Some(outcome) = &outcome {
                proposal.set_compiled_line(outcome);
            }
            if let Some(index) = retained
                .iter()
                .position(|old: &ClueProposal| old.action == proposal.action)
            {
                let bluff = proposal.move_kind() == Some(super::HGroupMoveKind::Bluff)
                    && validation.checks[2].verdict == crate::PrincipleVerdict::Pass;
                if super::interpretation_resolution::candidate_replaces(
                    retained[index],
                    proposal,
                    bluff,
                ) {
                    retained[index] = proposal;
                    evidence[index] = validation.checks;
                }
            } else {
                retained.push(proposal);
                evidence.push(validation.checks);
            }
        }
    }
    enforce_five_stall_precedence(
        deductions,
        profile,
        replay,
        &mut retained,
        &mut evidence,
        &mut rejected,
    );
    // Stall precedence is applied only after admission: an invalid proposed
    // alternative cannot suppress the only lawful Burn.
    if retained
        .iter()
        .any(|proposal| proposal.move_kind() != Some(super::HGroupMoveKind::Burn))
    {
        let keep = retained
            .iter()
            .map(|proposal| proposal.move_kind() != Some(super::HGroupMoveKind::Burn))
            .collect::<Vec<_>>();
        let mut index = 0;
        retained.retain(|_| {
            let result = keep[index];
            index += 1;
            result
        });
        let mut index = 0;
        evidence.retain(|_| {
            let result = keep[index];
            index += 1;
            result
        });
    }
    apply_strategic_clue_values(deductions, profile, &mut retained);
    ClueCompilation {
        admitted: retained
            .into_iter()
            .zip(evidence)
            .map(|(proposal, checks)| CompiledClueAction { proposal, checks })
            .collect(),
        rejected,
    }
}

fn enforce_five_stall_precedence(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    replay: &HGroupState,
    retained: &mut Vec<ClueProposal>,
    evidence: &mut Vec<[crate::CluePrincipleCheck; 3]>,
    rejected: &mut Vec<RejectedConventionAction>,
) {
    // https://hanabi.github.io/level-9/#5-stalls-are-a-last-resort
    // A normal Save, or a Play Clue that cannot qualify for the Finesse
    // Position Exception, forbids a 5 Stall. This is admission, not a score
    // penalty that a speculative safer forecast can override.
    if super::rule_enabled(profile, super::HGroupRuleId::Stalling)
        && retained
            .iter()
            .zip(evidence.iter())
            .any(|(proposal, checks)| {
                checks
                    .iter()
                    .all(|check| check.verdict != crate::PrincipleVerdict::Unresolved)
                    && normal_clue_precludes_fpe(deductions, replay, proposal)
            })
    {
        let mut index = 0;
        evidence.retain(|_| {
            let keep = retained[index].move_kind() != Some(super::HGroupMoveKind::FiveStall);
            index += 1;
            keep
        });
        retained.retain(|proposal| {
            if proposal.move_kind() == Some(super::HGroupMoveKind::FiveStall) {
                rejected.push(RejectedConventionAction {
                    action: proposal.action,
                    reason: crate::ConventionRejectionReason::StallPrecedence,
                    validation: None,
                });
                false
            } else {
                true
            }
        });
    }
}

// A potentially finesseable playable focus remains eligible for the documented
// exception. Unknown focus evidence is not proof that the exception is absent.
fn normal_clue_precludes_fpe(
    deductions: &LogicalDeductions,
    replay: &HGroupState,
    proposal: &ClueProposal,
) -> bool {
    if proposal.is_save() {
        return true;
    }
    if proposal.purpose() != super::CluePurpose::Play {
        return false;
    }
    let view = deductions.view();
    let hanabi_core::Action::Clue { target, clue } = proposal.action else {
        return false;
    };
    let gotten = replay.gotten_from(&replay.promptable());
    let touched = view.hands[target.index()]
        .iter()
        .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
        .map(|card| card.id)
        .collect::<Vec<_>>();
    let hand = &replay.hands[target.index()];
    super::focus(hand, &touched, super::chop(hand, &gotten), &gotten).is_some_and(|focus| {
        super::sight_of(view, focus).is_seen_as(|identity| {
            !super::is_playable_now(view, identity)
                || super::finesse_position(&view.hands[target.index()], &gotten, 0)
                    .is_none_or(|card| card.id != focus)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hanabi_core::{Action, Card, CardId, Clue, PlayerId, Rank, Suit};

    #[test]
    fn reviewed_first_replay_five_stall_cannot_override_a_normal_play_clue() {
        // p4v0s415 T5: reviewed yellow to Cathy gets y3 and y5. The
        // alternative 5 Stall cannot use FPE: y3 is not currently playable.
        let fixture = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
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
            assert!(compiled.rejected.iter().any(|c| c.action == five
                && c.reason == crate::ConventionRejectionReason::StallPrecedence));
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
            let mut proposals = vec![normal.proposal(), stall.proposal()];
            let mut checks = vec![normal.checks(), stall.checks()];
            checks[0][2].verdict = crate::PrincipleVerdict::Unresolved;
            enforce_five_stall_precedence(
                &deductions,
                profile,
                &replay,
                &mut proposals,
                &mut checks,
                &mut Vec::new(),
            );
            assert!(proposals.iter().any(|c| c.action == five));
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
            "../../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"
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
        proposal.required_response = Some((PlayerId::new(3), CardId::new(12)));
        let batch =
            super::super::with_prospective_analysis_cache(d.view(), HGroupProfile::Max, || {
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
        proposal.required_response = Some((PlayerId::new(3), CardId::new(15)));
        let proven = validate_proposals(&d, HGroupProfile::Max, &replay, vec![proposal]);
        assert!(
            !proven
                .rejected
                .iter()
                .any(|r| r.reason == crate::ConventionRejectionReason::UnprovenResponse),
            "{proven:#?}"
        );
    }
}
