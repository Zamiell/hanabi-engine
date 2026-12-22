//! The only construction boundary for convention-admitted clues.

use std::ops::Deref;

use super::{
    candidate::ClueProposal, interpretation::recipient_replay_assessment, model::HGroupState,
    strategic_value::apply_strategic_clue_values,
};
use crate::{HGroupProfile, LogicalDeductions, RejectedConventionAction};

/// Immutable admitted action. Generators can construct only `ClueProposal`.
#[derive(Clone, Copy, Debug)]
pub(super) struct CompiledClueAction {
    proposal: ClueProposal,
    checks: crate::CluePrincipleChecks,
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
        explanation.validation = Some(self.checks);
        explanation
    }
    pub(super) fn conditional(self) -> bool {
        self.checks.any_unresolved()
    }
    pub(super) const fn checks(self) -> crate::CluePrincipleChecks {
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
    touched: &[hanabi_core::CardId],
) -> bool {
    let hanabi_core::Action::Clue { target, clue } = proposal.action else {
        return false;
    };
    let Some(kind) = proposal.move_kind() else {
        return false;
    };
    let tempo_kind = matches!(
        kind,
        super::move_kind::HGroupMoveKind::TempoClue
            | super::move_kind::HGroupMoveKind::TempoClueChopMove
    );
    let Some(record) =
        super::prospective::ProspectiveClue::new(view, profile, target, clue, touched)
            .tempo_reading()
    else {
        return tempo_kind;
    };
    let named = match record.reading {
        super::facts::TempoReading::Valuable | super::facts::TempoReading::Stall => {
            super::move_kind::HGroupMoveKind::TempoClue
        }
        super::facts::TempoReading::ChopMove { .. } => {
            super::move_kind::HGroupMoveKind::TempoClueChopMove
        }
    };
    if tempo_kind {
        return kind != named;
    }
    // The giver's own reading names a Tempo Clue; another kind must be one
    // that same reading records.
    !super::prospective::ProspectiveClue::new(view, profile, target, clue, touched)
        .compile()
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
    kind: super::move_kind::HGroupMoveKind,
) -> bool {
    use super::move_kind::HGroupMoveKind as K;
    let kinds = super::prospective::ProspectiveClue::new(view, profile, target, clue, touched)
        .team_signal_kinds();
    kinds.contains(&kind)
        || match kind {
            K::Ejection => kinds.iter().any(|read| read.is_ejection()),
            K::Discharge => kinds.iter().any(|read| read.is_discharge()),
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
                        super::identity::sight_of(view, *card)
                            .is_seen_as(|identity| super::identity::is_playable_now(view, identity))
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
    touched: &[hanabi_core::CardId],
) -> bool {
    if contradicts_tempo_reading(view, profile, proposal, touched) {
        return true;
    }
    let hanabi_core::Action::Clue { target, clue } = proposal.action else {
        return false;
    };
    let Some(kind) = proposal.move_kind() else {
        return false;
    };
    !reading_names(view, profile, target, clue, touched, kind)
}

/// Generation proposes every save as a generic Save Clue. When the giver's
/// own reading records an 8 Clue Save, the clue is admitted under that name,
/// so that policy and explanations see the convention actually used.
/// <https://hanabi.github.io/level-9/#the-8-clue-save-8cs>
fn name_eight_clue_save(
    view: &hanabi_core::PlayerView,
    profile: HGroupProfile,
    proposal: &mut ClueProposal,
    touched: &[hanabi_core::CardId],
) {
    let hanabi_core::Action::Clue { target, clue } = proposal.action else {
        return;
    };
    if proposal.move_kind() != Some(super::move_kind::HGroupMoveKind::SaveClue) {
        return;
    }
    if super::prospective::ProspectiveClue::new(view, profile, target, clue, touched)
        .team_signal_kinds()
        .contains(&super::move_kind::HGroupMoveKind::EightClueSave)
    {
        proposal.name_specific_kind(super::move_kind::HGroupMoveKind::EightClueSave);
    }
}

fn validate_proposals(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    replay: &HGroupState,
    proposals: Vec<ClueProposal>,
) -> ClueCompilation {
    let mut retained: Vec<CompiledClueAction> = Vec::new();
    let mut rejected = Vec::new();
    for mut proposal in proposals {
        crate::budget::checkpoint();
        debug_assert!(proposal.validate().is_ok(), "malformed clue proposal");
        // The reading checks below share one touched-card computation.
        let touched = match proposal.action {
            hanabi_core::Action::Clue { target, clue } => {
                super::hand::touched_cards(deductions.view(), target, clue)
            }
            _ => Vec::new(),
        };
        if contradicts_giver_reading(deductions.view(), profile, &proposal, &touched) {
            rejected.push(RejectedConventionAction {
                action: proposal.action,
                reason: crate::ConventionRejectionReason::NoConventionMeaning,
                validation: None,
            });
            continue;
        }
        name_eight_clue_save(deductions.view(), profile, &mut proposal, &touched);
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
            let compiled = CompiledClueAction {
                proposal,
                checks: validation.checks,
            };
            if let Some(old) = retained
                .iter_mut()
                .find(|old| old.proposal.action == proposal.action)
            {
                let bluff = proposal.move_kind() == Some(super::move_kind::HGroupMoveKind::Bluff)
                    && compiled.checks.response_safety.verdict == crate::PrincipleVerdict::Pass;
                if super::interpretation_resolution::candidate_replaces(
                    old.proposal,
                    proposal,
                    bluff,
                ) {
                    *old = compiled;
                }
            } else {
                retained.push(compiled);
            }
        }
    }
    enforce_five_stall_precedence(deductions, profile, replay, &mut retained, &mut rejected);
    // Stall precedence is applied only after admission: an invalid proposed
    // alternative cannot suppress the only lawful Burn.
    let is_burn = |compiled: &CompiledClueAction| {
        compiled.move_kind() == Some(super::move_kind::HGroupMoveKind::Burn)
    };
    if !retained.iter().all(is_burn) {
        retained.retain(|compiled| !is_burn(compiled));
    }
    let (mut proposals, evidence): (Vec<_>, Vec<_>) = retained
        .into_iter()
        .map(|compiled| (compiled.proposal, compiled.checks))
        .unzip();
    apply_strategic_clue_values(deductions, profile, &mut proposals);
    ClueCompilation {
        admitted: proposals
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
    retained: &mut Vec<CompiledClueAction>,
    rejected: &mut Vec<RejectedConventionAction>,
) {
    // https://hanabi.github.io/level-9/#5-stalls-are-a-last-resort
    // A normal Save, or a Play Clue that cannot qualify for the Finesse
    // Position Exception, forbids a 5 Stall. This is admission, not a score
    // penalty that a speculative safer forecast can override.
    if super::rules::rule_enabled(profile, super::rules::HGroupRuleId::Stalling)
        && retained.iter().any(|compiled| {
            compiled
                .checks
                .iter()
                .all(|check| check.verdict != crate::PrincipleVerdict::Unresolved)
                && normal_clue_precludes_fpe(deductions, replay, &compiled.proposal)
        })
    {
        retained.retain(|compiled| {
            if compiled.move_kind() == Some(super::move_kind::HGroupMoveKind::FiveStall) {
                rejected.push(RejectedConventionAction {
                    action: compiled.proposal.action,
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
    if proposal.purpose() != super::candidate::CluePurpose::Play {
        return false;
    }
    let view = deductions.view();
    let hanabi_core::Action::Clue { target, clue } = proposal.action else {
        return false;
    };
    let gotten = replay.gotten();
    let touched = super::hand::touched_cards(view, target, clue);
    let hand = &replay.hands[target.index()];
    super::hand::focus(hand, &touched, super::hand::chop(hand, &gotten), &gotten).is_some_and(
        |focus| {
            super::identity::sight_of(view, focus).is_seen_as(|identity| {
                !super::identity::is_playable_now(view, identity)
                    || super::hand::finesse_position(&view.hands[target.index()], &gotten, 0)
                        .is_none_or(|card| card.id != focus)
            })
        },
    )
}

pub(in crate::h_group) fn h_group_clue_candidates(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
) -> Vec<super::candidate_pipeline::CompiledClueAction> {
    let analysis = super::decision::build_h_group_analysis(deductions, profile);
    super::decision::analysis_clue_candidates(deductions, profile, &analysis).to_vec()
}

pub(in crate::h_group) fn h_group_clue_candidates_from_replay(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    replay: &HGroupState,
) -> Vec<super::candidate_pipeline::CompiledClueAction> {
    super::prospective::with_prospective_analysis_cache(deductions.view(), profile, || {
        compile(deductions, profile, replay).admitted
    })
}

#[cfg(test)]
mod tests;
