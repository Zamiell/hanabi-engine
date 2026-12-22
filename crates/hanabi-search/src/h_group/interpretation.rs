//! Convention interpretation: observer-relative clue meaning, convention card
//! knowledge, and the generation of convention-admissible clue candidates.
//!
//! - `knowledge` compiles each observer's convention notes from the replay,
//!   and `snapshot` reads a clue as of the moment it was given.
//! - `basic_candidates` proposes Play, Save and Fix Clues; `advanced_candidates`
//!   proposes the named conventions recognition reads; `connection_scoring`
//!   values a Play Clue's Prompt and Finesse connections.
//! - `clue_to_self` applies a clue to its recipient's own focus.
//! - `candidate_validation` explains every legal clue that was not admitted.
//!
//! Public-history reduction and level-specific event recognition live in
//! sibling modules; `candidate_pipeline` routes generation and validation.

use core::{
    cell::OnceCell,
    ops::{Bound, RangeBounds},
};

use hanabi_core::{
    Action, Card, CardId, Clue, ClueFacts, MAX_CLUE_TOKENS, ObservedCard, ObservedEvent, PlayerId,
    PlayerView, Rank,
};

use super::{
    admission::{GoodTouchContext, clue_accounts_for_every_copy, good_touch},
    bluff::BluffTargetKind,
    candidate::{ClueProposal, CluePurpose, ClueSchedule, ClueValue, clue_score},
    claims::IdentityClaims,
    connection::{ConnectionClueMatch, ConnectionManager},
    connection_planning::{pending_card_allows_identity, replay_identity_is_queued},
    decision::infer_h_group_from_replay,
    facts::ConventionFacts,
    hand::{chop, finesse_position, five_chop_moved_card, five_pulled_card, focus, touched_cards},
    identity::{
        card_is_trash, is_convention_trash, is_critical_save_identity, is_eventually_useful,
        is_playable_at, is_playable_now,
    },
    information_value::convention_information_value,
    interpretation_resolution::named_interpretation_replaces_ordinary,
    knowledge_effects::ConventionKnowledge,
    model::{
        CardSet, ClueConnectionStep, FixCondition, HGroupCardInference, HGroupClueInterpretation,
        HGroupClueKind, HGroupConnection, HGroupConnectionKind, HGroupInferences,
        HGroupPlayObligation, HGroupState, PlayerSet, RequiredFix,
    },
    move_kind::HGroupMoveKind,
    prospective::{
        projected_h_group_replay, prospective_clue_has_unsafe_connection,
        prospective_clue_marks_focus_saved, prospective_clue_primary_interpretation,
        prospective_clue_signal_kinds, prospective_team_clue_signal_kinds,
    },
    rules::{HGroupRuleId, rule_enabled},
    transition::MaterializedCardFact,
    turn_context::HistoricalView,
    was_clued_before,
};
use crate::{
    ClueRecognition, ConventionRejectionReason, HGroupProfile, IdentitySet, LogicalDeductions,
    RejectedConventionAction,
};

mod advanced_candidates;
mod basic_candidates;
mod candidate_validation;
mod clue_to_self;
mod connection_scoring;
mod knowledge;
mod snapshot;
use advanced_candidates::advanced_clue_candidates;
pub(super) use advanced_candidates::bluff_focus_is_one_away;
use basic_candidates::{
    burn_clue_score, stomps_unresolved_visible_prefix, unresolved_visible_prefix_steps,
};
pub(super) use basic_candidates::{
    fallback_clue_proposals, h_group_clue_candidates_from_replay_inner,
};
pub(super) use candidate_validation::{
    h_group_rejected_clues_from_replay, recipient_replay_assessment,
};
pub(super) use clue_to_self::infer_clue_to_self;
use connection_scoring::{
    ConnectionScoreContext, delayed_connection_score, finesse_reaches, play_clue_score,
    prompt_reaches,
};
pub(super) use connection_scoring::{
    HistoricalHands, elimination_finesse_card, elimination_finesse_connection, loaded_plan,
    visible_finesse_connects_at,
};
pub(super) use knowledge::{build_convention_knowledge, convention_card_inferences};
use knowledge::{
    delayed_focus_identities, find_prompt, identities_at_distance_at, two_save_allowed,
};
pub(super) use snapshot::{
    SnapshotContext, snapshot_accounted, snapshot_good_touch_identities, snapshot_play_identities,
    snapshot_save_identities,
};

pub(super) use super::candidate_pipeline::{
    h_group_clue_candidates, h_group_clue_candidates_from_replay,
};

/// The proposal shapes the clue generators build.
impl ClueProposal {
    /// A Fix Clue: it repairs a promise and may make the fixed card playable.
    fn fix(action: Action, score: u16, immediate_play: bool) -> Self {
        Self::new(
            action,
            Some(HGroupMoveKind::FixClue),
            ClueValue::new(score),
            CluePurpose::Fix,
            ClueSchedule::new(false, immediate_play),
            0,
        )
    }

    /// A Play Clue whose focus waits behind `connection_steps` connectors.
    fn play(
        action: Action,
        kind: HGroupMoveKind,
        score: u16,
        immediate_play: bool,
        connection_steps: u8,
    ) -> Self {
        Self::new(
            action,
            Some(kind),
            ClueValue::new(score),
            CluePurpose::Play,
            ClueSchedule::new(false, immediate_play),
            connection_steps,
        )
    }

    /// A Save Clue, `urgent` when it must preempt a promised play.
    fn save(action: Action, score: u16, urgent: bool) -> Self {
        Self::new(
            action,
            Some(HGroupMoveKind::SaveClue),
            ClueValue::new(score),
            CluePurpose::Save,
            ClueSchedule::new(urgent, false),
            0,
        )
    }

    /// An advanced convention that schedules no play of its own.
    fn advanced(action: Action, kind: HGroupMoveKind, score: u16) -> Self {
        Self::new(
            action,
            Some(kind),
            ClueValue::new(score),
            CluePurpose::Advanced,
            ClueSchedule::new(false, false),
            0,
        )
    }
}

/// Whether `identity` reached its stack during `turns`.
fn played_during(view: &PlayerView, turns: impl RangeBounds<u32>, identity: Card) -> bool {
    view.history.iter().any(|entry| {
        turns.contains(&entry.turn)
            && matches!(
                entry.event,
                ObservedEvent::Played {
                    identity: played,
                    successful: true,
                    ..
                } if played == identity
            )
    })
}

/// Whether `identity` reached its stack after `turn`.
fn played_after(view: &PlayerView, turn: u32, identity: Card) -> bool {
    played_during(view, (Bound::Excluded(turn), Bound::Unbounded), identity)
}

/// How many connectors must play before `identity` is playable.
fn connection_steps_to(view: &PlayerView, identity: Card) -> u8 {
    identity
        .rank
        .number()
        .saturating_sub(view.stack_heights()[identity.suit.index()] + 1)
}

/// Each player's own reading of one position, projected at most once and only
/// when asked for.
struct SubjectiveProjections<'a> {
    view: &'a PlayerView,
    profile: HGroupProfile,
    players: Vec<SubjectiveProjection>,
}

#[derive(Default)]
struct SubjectiveProjection {
    replay: OnceCell<Option<(LogicalDeductions, HGroupState)>>,
    convention_cards: OnceCell<Option<Vec<HGroupCardInference>>>,
    playable: OnceCell<Option<Vec<CardId>>>,
}

impl<'a> SubjectiveProjections<'a> {
    fn new(view: &'a PlayerView, profile: HGroupProfile) -> Self {
        Self {
            view,
            profile,
            players: (0..view.hands.len())
                .map(|_| SubjectiveProjection::default())
                .collect(),
        }
    }

    fn replay(&self, player: PlayerId) -> Option<&(LogicalDeductions, HGroupState)> {
        self.players[player.index()]
            .replay
            .get_or_init(|| projected_h_group_replay(self.view, self.profile, player))
            .as_ref()
    }

    /// The player's own convention notes.
    fn convention_cards(&self, player: PlayerId) -> Option<&[HGroupCardInference]> {
        self.players[player.index()]
            .convention_cards
            .get_or_init(|| {
                let (deductions, replay) = self.replay(player)?;
                Some(convention_card_inferences(deductions, replay))
            })
            .as_deref()
    }

    /// The cards the player is already convention-bound to play from their
    /// own information.
    fn playable(&self, player: PlayerId) -> Option<&[CardId]> {
        self.players[player.index()]
            .playable
            .get_or_init(|| {
                let (deductions, replay) = self.replay(player)?;
                Some(
                    infer_h_group_from_replay(deductions, replay.clone(), self.profile)
                        .playable_now,
                )
            })
            .as_deref()
    }
}
