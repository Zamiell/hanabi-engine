use hanabi_core::{Action, CardId, PlayerId};

use super::move_kind::HGroupMoveKind;
use crate::ClueRecognition;

/// Base clue scores that several conventions share or compare against. Higher
/// scores are preferred; [`super::priority::CLUE_BASE`] places them in the
/// action-priority ladder. Kind-specific scores used once stay beside their
/// move kind in `interpretation`.
pub(super) mod clue_score {
    /// A clue establishing one direct play. An Anxiety Play and a delayed
    /// clue that waits a rotation start from the same base so that neither
    /// outranks it.
    pub(in crate::h_group) const DIRECT_PLAY: u16 = 330;
    /// A Bluff's base before its touched-card bonus; Self Color Bluffs share
    /// it.
    pub(in crate::h_group) const BLUFF: u16 = 330;
    /// A delayed Play Clue whose queued connectors all play before its
    /// recipient's turn.
    pub(in crate::h_group) const QUEUED_DELAYED_PLAY: u16 = 390;
    /// A Play meaning reconstructed only by the recipient's replay, before
    /// its informed-card and color bonuses.
    pub(in crate::h_group) const RECIPIENT_REPLAY_PLAY: u16 = 390;
    /// An Ejection; blind-play Extras conventions share it.
    pub(in crate::h_group) const EJECTION: u16 = 290;
    /// An Extra clue; the remaining Extras conventions share it.
    pub(in crate::h_group) const EXTRA: u16 = 145;
    /// A Save without an immediate deadline. A clue flagged as an urgent Save
    /// keeps its urgency only at this strength or above.
    pub(in crate::h_group) const SAVE: u16 = 400;
    /// A Save whose recipient would otherwise lose the card on their next
    /// turn. Clues at this score (protection bonus aside) are urgent for the
    /// next player, and an Ejection that also protects a critical chop is
    /// raised to it.
    pub(in crate::h_group) const URGENT_SAVE: u16 = 450;
}

/// The proposed convention role; this label grants no principle exception.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CluePurpose {
    Fix,
    Play,
    Save,
    Advanced,
    Tempo,
}

/// Scheduling consequences kept together instead of accumulating unrelated
/// booleans on `ClueProposal`.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ClueSchedule {
    urgent_save: bool,
    immediate_play: bool,
    preserves_visible_continuation: bool,
    expiring_multi_card_anchor: Option<CardId>,
}

impl ClueSchedule {
    pub(super) const fn new(urgent_save: bool, immediate_play: bool) -> Self {
        Self {
            urgent_save,
            immediate_play,
            preserves_visible_continuation: false,
            expiring_multi_card_anchor: None,
        }
    }
}

/// Named components of clue utility.
///
/// The total deliberately reproduces the previous integer ordering while the
/// engine migrates comparisons onto semantic outcomes. Keeping adjustments in
/// separate fields prevents an information or clarity rule from silently
/// overwriting an unrelated teamwork adjustment.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct ClueValue {
    base: u16,
    information: u16,
    teamwork_bonus: u16,
    protection_bonus: u16,
    teamwork_penalty: u16,
    delay_penalty: u16,
    complexity_penalty: u16,
    opportunity_penalty: u16,
    owner_knowledge_penalty: u16,
}

impl ClueValue {
    fn components(self) -> Vec<(&'static str, i32)> {
        vec![
            ("base", i32::from(self.base)),
            ("information", i32::from(self.information)),
            ("teamworkBonus", i32::from(self.teamwork_bonus)),
            ("protectionBonus", i32::from(self.protection_bonus)),
            ("teamworkPenalty", -i32::from(self.teamwork_penalty)),
            ("delayPenalty", -i32::from(self.delay_penalty)),
            ("complexityPenalty", -i32::from(self.complexity_penalty)),
            ("opportunityPenalty", -i32::from(self.opportunity_penalty)),
            (
                "ownerKnowledgePenalty",
                -i32::from(self.owner_knowledge_penalty),
            ),
        ]
    }
    pub(super) const fn new(base: u16) -> Self {
        Self {
            base,
            information: 0,
            teamwork_bonus: 0,
            protection_bonus: 0,
            teamwork_penalty: 0,
            delay_penalty: 0,
            complexity_penalty: 0,
            opportunity_penalty: 0,
            owner_knowledge_penalty: 0,
        }
    }

    pub(super) fn total(self) -> u16 {
        self.base
            .saturating_add(self.information)
            .saturating_add(self.teamwork_bonus)
            .saturating_add(self.protection_bonus)
            .saturating_sub(self.teamwork_penalty)
            .saturating_sub(self.delay_penalty)
            .saturating_sub(self.complexity_penalty)
            .saturating_sub(self.opportunity_penalty)
            .saturating_sub(self.owner_knowledge_penalty)
    }

    pub(super) fn semantic_strength(self) -> u16 {
        self.base
            .saturating_add(self.information)
            .saturating_add(self.teamwork_bonus)
    }

    pub(super) fn add_information(&mut self, value: u16) {
        self.information = self.information.saturating_add(value);
    }

    pub(super) const fn set_base(&mut self, value: u16) {
        self.base = value;
    }

    pub(super) fn penalize_teamwork(&mut self, value: u16) {
        self.teamwork_penalty = self.teamwork_penalty.saturating_add(value);
    }

    pub(super) fn reward_teamwork(&mut self, value: u16) {
        self.teamwork_bonus = self.teamwork_bonus.saturating_add(value);
    }

    /// Strategic protection value does not grant permission to interrupt a
    /// promised play or strengthen the clue's convention interpretation.
    pub(super) fn reward_protection(&mut self, value: u16) {
        self.protection_bonus = self.protection_bonus.saturating_add(value);
    }

    pub(super) fn penalize_delay(&mut self, value: u16) {
        self.delay_penalty = self.delay_penalty.saturating_add(value);
    }

    pub(super) fn penalize_complexity(&mut self, value: u16) {
        self.complexity_penalty = self.complexity_penalty.saturating_add(value);
    }

    pub(super) fn penalize_opportunity(&mut self, value: u16) {
        self.opportunity_penalty = self.opportunity_penalty.saturating_add(value);
    }

    pub(super) fn rank_below_owner_refinement(&mut self, better_score: u16) {
        self.owner_knowledge_penalty = self
            .owner_knowledge_penalty
            .saturating_add(self.total().saturating_sub(better_score.saturating_sub(1)));
    }
}

/// Shape of the deterministic line established by a clue. These values are
/// compiled once from the recipient-relative projection and then consumed by
/// policy and strategy; downstream code must not replay the clue to recover
/// them independently.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct CompiledClueLine {
    connection_steps: u8,
    action_coverage: u8,
    convention_action_count: Option<u8>,
    convention_connection_steps: Option<u8>,
}

/// Canonical semantic meaning attached to one admitted clue.
#[derive(Clone, Copy, Debug)]
pub(super) struct CompiledClueSemantics {
    move_kind: Option<HGroupMoveKind>,
    purpose: CluePurpose,
    schedule: ClueSchedule,
    line: CompiledClueLine,
}

/// A proposed meaning and its declared response obligations. Only the common
/// validator can promote it to an admitted action.
#[derive(Clone, Copy, Debug)]
pub(super) struct ClueProposal {
    pub(super) action: Action,
    semantics: CompiledClueSemantics,
    pub(super) value: ClueValue,
    recognition: ClueRecognition,
    required_response: Option<(PlayerId, CardId)>,
    /// Positional opportunity value, recorded by the strategic pass so later
    /// readers of the same compiled candidate do not recompute it.
    positional: Option<super::positional_value::PositionalValue>,
}

impl ClueProposal {
    pub(super) const fn new(
        action: Action,
        move_kind: Option<HGroupMoveKind>,
        value: ClueValue,
        purpose: CluePurpose,
        schedule: ClueSchedule,
        connection_steps: u8,
    ) -> Self {
        debug_assert!(matches!(action, Action::Clue { .. }));
        Self {
            action,
            semantics: CompiledClueSemantics {
                move_kind,
                purpose,
                schedule,
                line: CompiledClueLine {
                    connection_steps,
                    action_coverage: 0,
                    convention_action_count: None,
                    convention_connection_steps: None,
                },
            },
            value,
            recognition: ClueRecognition::GeneratorProof,
            required_response: None,
            positional: None,
        }
    }

    /// The blind play or prompt response this clue's meaning requires, which
    /// the common validator must prove safe from the responder's view.
    pub(super) const fn required_response(self) -> Option<(PlayerId, CardId)> {
        self.required_response
    }

    pub(super) const fn set_required_response(&mut self, response: Option<(PlayerId, CardId)>) {
        self.required_response = response;
    }

    /// The positional value the strategic pass computed for this candidate
    /// from the same deductions, when that pass ran.
    pub(super) const fn positional(self) -> Option<super::positional_value::PositionalValue> {
        self.positional
    }

    pub(super) const fn set_positional(
        &mut self,
        positional: super::positional_value::PositionalValue,
    ) {
        self.positional = Some(positional);
    }

    pub(super) fn score(self) -> u16 {
        self.value.total()
    }

    /// Internal consistency check for the compiled semantic boundary. Target
    /// and Save status are derived rather than stored, so contradictory
    /// candidates cannot cross into policy or planning unnoticed.
    pub(super) fn validate(&self) -> Result<(), &'static str> {
        if !matches!(self.action, Action::Clue { .. }) {
            return Err("compiled clue action contains a non-clue action");
        }
        match self.semantics.purpose {
            CluePurpose::Fix if self.semantics.move_kind != Some(HGroupMoveKind::FixClue) => {
                Err("Fix purpose lacks FixClue semantics")
            }
            CluePurpose::Tempo if self.semantics.move_kind != Some(HGroupMoveKind::TempoClue) => {
                Err("Tempo purpose lacks TempoClue semantics")
            }
            _ => Ok(()),
        }
    }

    pub(super) const fn move_kind(self) -> Option<HGroupMoveKind> {
        self.semantics.move_kind
    }

    /// Replaces a generic kind with the specific convention the giver's own
    /// reading records for the clue.
    pub(super) const fn name_specific_kind(&mut self, kind: HGroupMoveKind) {
        self.semantics.move_kind = Some(kind);
    }

    pub(super) fn explanation(self) -> crate::ClueExplanation {
        crate::ClueExplanation {
            safety_continuation: None,
            validation: None,
            interpretation: None,
            recognition: self.recognition,
            connection_steps: self.connection_steps(),
            action_coverage: self.action_coverage(),
            action: self.action,
            kind: self.move_kind(),
            score: self.value.total(),
            score_components: self.value.components(),
        }
    }

    pub(super) const fn purpose(self) -> CluePurpose {
        self.semantics.purpose
    }

    pub(super) fn target(self) -> PlayerId {
        match self.action {
            Action::Clue { target, .. } => target,
            Action::Play(_) | Action::Discard(_) => {
                unreachable!("compiled clue action must contain a clue")
            }
        }
    }

    pub(super) const fn is_save(self) -> bool {
        matches!(self.semantics.purpose, CluePurpose::Save)
    }

    pub(super) const fn connection_steps(self) -> u8 {
        self.semantics.line.connection_steps
    }

    pub(super) const fn action_coverage(self) -> u8 {
        self.semantics.line.action_coverage
    }

    #[cfg(test)]
    pub(super) const fn convention_action_count(self) -> Option<u8> {
        self.semantics.line.convention_action_count
    }

    #[cfg(test)]
    pub(super) const fn convention_connection_steps(self) -> Option<u8> {
        self.semantics.line.convention_connection_steps
    }

    pub(super) fn set_compiled_line(&mut self, outcome: &super::outcome::LineOutcome) {
        self.semantics.line.action_coverage =
            u8::try_from(outcome.action_coverage).unwrap_or(u8::MAX);
        self.semantics.line.convention_action_count = outcome
            .convention_action_count
            .map(|count| u8::try_from(count).unwrap_or(u8::MAX));
        self.semantics.line.convention_connection_steps = outcome
            .convention_connection_steps
            .map(|count| u8::try_from(count).unwrap_or(u8::MAX));
    }

    #[cfg(test)]
    pub(super) const fn recognition(self) -> ClueRecognition {
        self.recognition
    }

    /// A save important enough to preempt a convention-promised play.
    pub(super) fn is_urgent_save(self) -> bool {
        // Comparative Teamwork and delay penalties order otherwise-valid
        // clues; they must not erase the semantic urgency of a critical Save.
        self.semantics.schedule.urgent_save && self.value.semantic_strength() >= clue_score::SAVE
    }

    /// A non-immediate setup clue that may interrupt a demonstrated layer.
    pub(super) fn can_defer_demonstrated_layer(self) -> bool {
        // Comparative penalties order otherwise-valid clues; they must not
        // retroactively make a semantically strong setup clue illegal while
        // a demonstrated connection is parked.
        !self.is_save()
            && !self.semantics.schedule.immediate_play
            && self.value.semantic_strength() >= 365
    }

    /// A long connection line may park an ordinary play while it advances at
    /// least two blind-play steps. Immediate multi-action clues have a
    /// narrower exception for exact transferred plays, evaluated with the
    /// current play obligation in `decision`.
    pub(super) fn can_preempt_ordinary_play(self) -> bool {
        (self.purpose() == CluePurpose::Play
            && self.connection_steps() >= 2
            && self.action_coverage() >= 2)
            || self.semantics.schedule.preserves_visible_continuation
    }

    /// A time-sensitive clue to the next player that may preempt occupancy.
    pub(super) fn is_urgent_for_next_player(self) -> bool {
        self.score().saturating_sub(self.value.protection_bonus) >= clue_score::URGENT_SAVE
            && (self.semantics.schedule.urgent_save || self.semantics.schedule.immediate_play)
    }

    pub(super) const fn set_recognition(&mut self, recognition: ClueRecognition) {
        self.recognition = recognition;
    }

    pub(super) const fn immediate_play(self) -> bool {
        self.semantics.schedule.immediate_play
    }

    pub(super) const fn preserves_visible_continuation(self) -> bool {
        self.semantics.schedule.preserves_visible_continuation
    }

    pub(super) const fn set_preserves_visible_continuation(&mut self, preserves: bool) {
        self.semantics.schedule.preserves_visible_continuation = preserves;
    }

    pub(super) const fn expiring_multi_card_opportunity(self) -> bool {
        self.semantics.schedule.expiring_multi_card_anchor.is_some()
    }

    pub(super) const fn set_expiring_multi_card_opportunity(&mut self, anchor: Option<CardId>) {
        self.semantics.schedule.expiring_multi_card_anchor = anchor;
    }
}

#[cfg(test)]
mod tests {
    use super::ClueValue;

    #[test]
    fn protection_credit_does_not_change_semantic_strength() {
        let mut value = ClueValue::new(333);
        let strength = value.semantic_strength();
        value.reward_protection(80);
        assert_eq!(value.total(), 413);
        assert_eq!(value.semantic_strength(), strength);
    }
}
