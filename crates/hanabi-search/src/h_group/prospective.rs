use std::{cell::RefCell, rc::Rc, sync::Arc};

use hanabi_core::{
    Action, Card, CardId, Clue, ClueFacts, GameStatus, MAX_CLUE_TOKENS, ObservedCard,
    ObservedEvent, ObservedHistoryEntry, PlayerId, PlayerView, Rank,
};

use super::{
    connection::ConnectionObligation,
    connection_planning::replay_identity_is_queued,
    decision::{infer_h_group, infer_h_group_from_replay},
    hand::chop,
    identity::is_playable_now,
    interpretation::convention_card_inferences,
    model::{
        HGroupCardInference, HGroupClueInterpretation, HGroupClueKind, HGroupInferences,
        HGroupSaveKind, HGroupState, PerspectiveDepth,
    },
    move_kind::HGroupMoveKind,
    perspective::{PerspectiveProjector, ProspectiveTransition},
    replay_memo::replay_h_group_inner,
};
use crate::{
    HGroupProfile, IdentitySet, LogicalDeductions, information_set::HandAssignmentVisitEnd,
};

mod hazard;
mod play_safety;
mod snapshot;
mod subjective;

pub(super) use hazard::*;
pub(super) use play_safety::*;
pub(super) use snapshot::*;
pub(super) use subjective::*;

#[cfg(test)]
mod tests {
    use hanabi_core::{FullState, standard_deck};

    use super::*;

    #[test]
    fn candidate_consumers_share_one_convention_snapshot() {
        let state = FullState::new_standard(3, standard_deck()).expect("standard game");
        let source = state.view_for(PlayerId::new(0)).expect("observer exists");
        let target = PlayerId::new(1);
        let identity = source.hands[target.index()][0]
            .identity
            .expect("teammate card is visible");
        let clue = Clue::Suit(identity.suit);
        let touched = source.hands[target.index()]
            .iter()
            .filter(|card| card.identity.is_some_and(|card| clue.matches(card)))
            .map(|card| card.id)
            .collect::<Vec<_>>();
        let focus = touched[0];

        with_prospective_analysis_cache(&source, HGroupProfile::Max, || {
            PROSPECTIVE_SNAPSHOT_REDUCTIONS.with(|count| count.set(0));
            let _ =
                prospective_clue_signal_kinds(&source, HGroupProfile::Max, target, clue, &touched);
            let _ = prospective_clue_hazard(
                &source,
                HGroupProfile::Max,
                target,
                focus,
                clue,
                &touched,
                false,
            );
            PROSPECTIVE_SNAPSHOT_REDUCTIONS.with(|count| assert_eq!(count.get(), 1));
            let first =
                compiled_prospective_clue(&source, HGroupProfile::Max, target, clue, &touched)
                    .unwrap();
            let same_position = source.clone();
            let second = compiled_prospective_clue(
                &same_position,
                HGroupProfile::Max,
                target,
                clue,
                &touched,
            )
            .unwrap();
            assert!(Rc::ptr_eq(
                &first.projection(target).unwrap(),
                &second.projection(target).unwrap()
            ));
            let first_line = first.line_evidence(&source, None).unwrap();
            let second_line = second.line_evidence(&same_position, None).unwrap();
            assert!(Rc::ptr_eq(&first_line, &second_line));
            PROSPECTIVE_SNAPSHOT_REDUCTIONS.with(|count| assert_eq!(count.get(), 1));
        });
    }

    #[test]
    fn incomplete_world_traversal_cannot_prove_contextual_save_safety() {
        assert!(exhaustive_world_validation_is_safe(
            HandAssignmentVisitEnd::Exhausted,
            false
        ));
        assert!(!exhaustive_world_validation_is_safe(
            HandAssignmentVisitEnd::Exhausted,
            true
        ));
        assert!(!exhaustive_world_validation_is_safe(
            HandAssignmentVisitEnd::LimitReached,
            false
        ));
        assert!(!exhaustive_world_validation_is_safe(
            HandAssignmentVisitEnd::VisitorStopped,
            true
        ));
    }
}
