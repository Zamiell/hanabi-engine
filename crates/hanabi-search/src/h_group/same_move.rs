//! Clues that are the same convention move in different words.
//!
//! Two admitted clues to one player can touch exactly the same cards and set
//! up exactly the same convention line for the giver: the same move kind and
//! the same resulting connections. The team then gets the same plays either
//! way; only what the recipient learns about their other cards differs. Long
//! forecasts of the two can still diverge through incidental scheduling, so
//! that noise must not decide between them. What remains is the negative
//! information to the rest of the hand, where negative color is generally
//! better than negative rank, so the color clue wins.
//! <https://hanabi.github.io/beginner/other-general-strategy#prefer-color-clues>
//!
//! User-reviewed p4v0s1 #20: red to Cathy and 2 to Cathy both touch only her
//! red 2 as a Queued Finesse on Alice's red 1. Red also tells her green 4 it is
//! not red, which makes it strictly better.

use std::cell::OnceCell;

use hanabi_core::{Action, CardId, Clue, PlayerView};

use super::{
    decision::{HGroupAnalysis, analysis_clue_candidates},
    prospective::compiled_prospective_clue,
};
use crate::{HGroupProfile, LogicalDeductions};

#[derive(PartialEq, Eq)]
struct LineSignature {
    kind: Option<super::move_kind::HGroupMoveKind>,
    connections: Vec<(usize, Vec<CardId>, usize)>,
}

fn touched_cards(view: &PlayerView, action: Action) -> Option<Vec<CardId>> {
    let Action::Clue { target, clue } = action else {
        return None;
    };
    let mut touched = super::hand::touched_cards(view, target, clue);
    touched.sort_unstable();
    Some(touched)
}

fn line_signature(
    view: &PlayerView,
    profile: HGroupProfile,
    action: Action,
    touched: &[CardId],
    kind: Option<super::move_kind::HGroupMoveKind>,
) -> Option<LineSignature> {
    let Action::Clue { target, clue } = action else {
        return None;
    };
    let compiled = compiled_prospective_clue(view, profile, target, clue, touched)?;
    let giver = compiled.projection(view.observer)?;
    let mut connections = giver
        .replay
        .pending_connections
        .iter()
        .map(|connection| {
            (
                connection.actor.index(),
                connection.cards.clone(),
                connection.expected.index(),
            )
        })
        .collect::<Vec<_>>();
    connections.sort_unstable();
    Some(LineSignature { kind, connections })
}

/// `(better, worse)` pairs among admitted clues that are the same move.
pub(super) fn same_move_preferences(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    analysis: &HGroupAnalysis,
) -> Vec<(Action, Action)> {
    let view = deductions.view();
    let candidates = analysis_clue_candidates(deductions, profile, analysis)
        .iter()
        .filter_map(|candidate| {
            let touched = touched_cards(view, candidate.action)?;
            Some((candidate.action, candidate.move_kind(), touched))
        })
        .collect::<Vec<_>>();
    // Each candidate's line is compiled at most once, and only when some
    // other candidate matches its target, touched cards and move kind.
    let signatures = candidates
        .iter()
        .map(|_| OnceCell::new())
        .collect::<Vec<OnceCell<Option<LineSignature>>>>();
    let signature = |index: usize| {
        signatures[index].get_or_init(|| {
            let (action, kind, touched) = &candidates[index];
            line_signature(view, profile, *action, touched, *kind)
        })
    };
    let mut preferences = Vec::new();
    for (index, (left, left_kind, left_touched)) in candidates.iter().enumerate() {
        for (right_index, (right, right_kind, right_touched)) in
            candidates.iter().enumerate().skip(index + 1)
        {
            let (
                Action::Clue {
                    target: left_target,
                    clue: left_clue,
                },
                Action::Clue {
                    target: right_target,
                    clue: right_clue,
                },
            ) = (*left, *right)
            else {
                continue;
            };
            if left_target != right_target
                || left_touched != right_touched
                || left_touched.is_empty()
                || left_kind != right_kind
            {
                continue;
            }
            let (Some(left_line), Some(right_line)) = (signature(index), signature(right_index))
            else {
                continue;
            };
            if left_line != right_line {
                continue;
            }
            match (left_clue, right_clue) {
                (Clue::Suit(_), Clue::Rank(_)) => preferences.push((*left, *right)),
                (Clue::Rank(_), Clue::Suit(_)) => preferences.push((*right, *left)),
                _ => {}
            }
        }
    }
    preferences
}

/// Admitted clues whose reading, for the giver, Chop Moves a bottom-deck
/// risk: a still-needed card of which the giver knows no other copy, counting
/// the giver's own exactly-clued cards. Such a clue saves that card for good
/// (user ruling, p4v0s3 #7: Cathy's 3 to Bob Chop Moves his green 4).
pub(super) fn bottom_deck_chop_moves(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    analysis: &HGroupAnalysis,
) -> Vec<Action> {
    let view = deductions.view();
    let already = &analysis.inferences().chop_moved;
    let known = |card: &hanabi_core::ObservedCard| {
        card.identity
            .or_else(|| crate::IdentitySet::from_facts(card.clues).single())
    };
    analysis_clue_candidates(deductions, profile, analysis)
        .iter()
        .filter_map(|candidate| {
            let Action::Clue { target, clue } = candidate.action else {
                return None;
            };
            let touched = touched_cards(view, candidate.action)?;
            let compiled = compiled_prospective_clue(view, profile, target, clue, &touched)?;
            let giver = compiled.projection(view.observer)?;
            giver
                .replay
                .cards
                .chop_moved
                .iter()
                .filter(|card| !already.contains(card))
                .any(|moved| {
                    view.hands
                        .iter()
                        .flatten()
                        .find(|card| card.id == *moved)
                        .and_then(|card| card.identity)
                        .is_some_and(|identity| {
                            super::identity::is_eventually_useful(view, identity)
                                && !view
                                    .hands
                                    .iter()
                                    .flatten()
                                    .any(|card| card.id != *moved && known(card) == Some(identity))
                        })
                })
                .then_some(candidate.action)
        })
        .collect()
}
