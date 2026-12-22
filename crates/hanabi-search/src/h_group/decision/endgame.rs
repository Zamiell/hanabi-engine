//! End-game completion: whether the remaining plays finish without a
//! discard, and how much a clue advances them.

use hanabi_core::{Action, Card, CardId, PlayerId, PlayerView, Rank, Suit};

use super::{
    HGroupAnalysis, analysis_clue_candidates,
    discard::{convention_known_trash_discard, scored_discard_candidate},
};
use crate::{
    HGroupProfile, IdentitySet, LogicalDeductions,
    h_group::{
        action_preference::TerminalPlanProgress,
        candidate::CluePurpose,
        candidate_pipeline::CompiledClueAction,
        identity::is_playable_now,
        model::{HGroupClueKind, HGroupState},
        move_kind::HGroupMoveKind,
        prospective::TeamConventionSnapshot,
    },
};

#[derive(Clone, Debug)]
pub(super) struct EndgameCompletionPlan {
    /// In discovery order, which sets the announcement order of
    /// `funded_completion_schedule`.
    unresolved_cards: Vec<CardId>,
    known_plays: Vec<(PlayerId, Card)>,
}

/// Remaining cards whose owners still need a clue to complete the stacks.
/// Every required identity must be visible or exactly known in the observer's
/// own hand. A missing connector disables this completion preference.
pub(super) fn endgame_completion_plan<'analysis>(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    analysis: &'analysis HGroupAnalysis,
) -> Option<&'analysis EndgameCompletionPlan> {
    analysis
        .endgame_completion
        .get_or_init(|| {
            let view = deductions.view();
            let team = TeamConventionSnapshot::new(view.clone(), profile);
            let mut unresolved_cards = Vec::new();
            let mut known_plays = Vec::new();
            for suit in Suit::ALL {
                let height = view.play_stacks[suit.index()].len();
                if height == Rank::ALL.len() {
                    continue;
                }
                for rank in Rank::ALL.iter().copied().skip(height) {
                    let identity = Card::new(suit, rank);
                    let visible_copies = view
                        .hands
                        .iter()
                        .enumerate()
                        .flat_map(|(owner, hand)| {
                            hand.iter()
                                .filter(move |card| {
                                    card.identity == Some(identity)
                                        || (owner == view.observer.index()
                                            && analysis.inferences.card(card.id).is_some_and(
                                                |note| {
                                                    note.identities
                                                        == IdentitySet::singleton(identity)
                                                },
                                            ))
                                })
                                .map(move |card| (owner, card.id))
                        })
                        .collect::<Vec<_>>();
                    if visible_copies.is_empty() {
                        return None;
                    }
                    let committed = visible_copies.iter().find_map(|(owner, card)| {
                        let owner = PlayerId::from_index(*owner);
                        let projection = team.projection(owner)?;
                        let owns_commitment = projection.inferred.playable_now.contains(card)
                            || projection.inferred.card(*card).is_some_and(|note| {
                                note.finessed
                                    || note.play_obligation.is_some()
                                    || note.identities == IdentitySet::singleton(identity)
                            })
                            || projection.inferred.signals.iter().any(|signal| {
                                signal.target == Some(owner)
                                    && signal.cards.contains(card)
                                    && signal.identity == Some(identity)
                                    && signal.kind.is_connection()
                            })
                            || projection.inferred.clues.iter().rev().any(|clue| {
                                clue.focus == *card
                                    && matches!(
                                        clue.kind,
                                        HGroupClueKind::Play | HGroupClueKind::PlayOrSave
                                    )
                                    && clue.play_identities.contains(identity)
                            });
                        owns_commitment.then_some(owner)
                    });
                    if let Some(owner) = committed {
                        known_plays.push((owner, identity));
                    } else {
                        let card = visible_copies[0].1;
                        if !unresolved_cards.contains(&card) {
                            unresolved_cards.push(card);
                        }
                    }
                }
            }
            Some(EndgameCompletionPlan {
                unresolved_cards,
                known_plays,
            })
        })
        .as_ref()
}

/// A known-trash discard is dominated when it only creates a surplus token
/// while leaving an inevitable final Play Clue for the next teammate to give.
/// A safe Burn can also preserve the drawing clock for already-known plays.
/// <https://hanabi.github.io/level-8/#burning-end-game-stalling>
pub(super) fn completion_without_discard(view: &PlayerView, cards: &[(PlayerId, Card)]) -> bool {
    if view.clue_tokens == 0 || cards.is_empty() {
        return false;
    }
    funded_completion_schedule(view, cards.to_vec(), Vec::new(), None)
}

/// A secured finish permits Burning even before the usual deck/pace threshold.
/// Use public clue facts and focused play promises only: visible faces and unknown draws cannot establish
/// that the owner knows a remaining card. The schedule charges every idle turn.
pub(in crate::h_group) fn secured_finish_without_discard(
    view: &PlayerView,
    replay: &HGroupState,
) -> bool {
    let remaining: Vec<_> = Suit::ALL
        .into_iter()
        .flat_map(|suit| {
            Rank::ALL
                .into_iter()
                .skip(view.play_stacks[suit.index()].len())
                .map(move |rank| Card::new(suit, rank))
        })
        .collect();
    let live_mask = remaining
        .iter()
        .fold(0, |mask, card| mask | (1 << card.index()));
    let plays: Option<Vec<_>> = remaining
        .iter()
        .map(|identity| {
            view.hands.iter().enumerate().find_map(|(owner, hand)| {
                hand.iter()
                    .any(|card| {
                        let accounted = view
                            .hands
                            .iter()
                            .flatten()
                            .filter(|other| {
                                other.id != card.id && other.clues.identity_mask().is_power_of_two()
                            })
                            .fold(0, |mask, other| mask | other.clues.identity_mask());
                        card.clues.identity_mask() & live_mask & !accounted == 1 << identity.index()
                            && (card.clues.pins(*identity)
                                || replay
                                    .clues
                                    .iter()
                                    .rev()
                                    .find(|clue| clue.focus == card.id)
                                    .is_some_and(|clue| {
                                        matches!(
                                            clue.kind,
                                            HGroupClueKind::Play | HGroupClueKind::PlayOrSave
                                        ) && clue.play_identities.contains(*identity)
                                    }))
                    })
                    .then_some((PlayerId::from_index(owner), *identity))
            })
        })
        .collect();
    plays.is_some_and(|plays| completion_without_discard(view, &plays))
}

pub(super) fn burn_progress(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    analysis: &HGroupAnalysis,
    candidate: &CompiledClueAction,
) -> Option<TerminalPlanProgress> {
    let view = deductions.view();
    let plan = endgame_completion_plan(deductions, profile, analysis)?;
    if (view.deck_size > view.hands.len()
        && !secured_finish_without_discard(view, &analysis.replay))
        || !analysis.inferences.playable_now.is_empty()
        || !plan.unresolved_cards.is_empty()
        || !completion_without_discard(view, &plan.known_plays)
    {
        return None;
    }
    let (_, score) = scored_discard_candidate(view, &analysis.inferences, profile)?;
    Some(TerminalPlanProgress::new(
        i32::from(score),
        i32::from(candidate.score()),
    ))
}

/// A sufficient (not exhaustive) final schedule with no transfer or speculative
/// draws. Existing commitments play in stack order; unresolved cards require an
/// admitted direct Play Clue, and idle turns after all clues are given burn a
/// token. Charge every clue/burn and honor the final-round drawing clock.
///
/// This proves when a Gentleman's Discard's extra token has no remaining use,
/// so Clarity prefers playing the known card directly. Failure to prove this
/// leaves the transfer's ordinary value intact; it does not predict a loss.
/// <https://hanabi.github.io/level-6/#clarity-principle-part-1>
pub(super) fn direct_play_completes_without_extra_token(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    analysis: &HGroupAnalysis,
    card: CardId,
) -> bool {
    let view = deductions.view();
    if !analysis.inferences.playable_now.contains(&card) {
        return false;
    }
    let Some(identity) = analysis
        .inferences
        .card(card)
        .and_then(|note| note.identities.single())
    else {
        return false;
    };
    let Some(plan) = endgame_completion_plan(deductions, profile, analysis) else {
        return false;
    };
    let mut unannounced = Vec::new();
    for unresolved in &plan.unresolved_cards {
        let Some((owner, held)) = view.hands.iter().enumerate().find_map(|(owner, hand)| {
            hand.iter()
                .find(|held| held.id == *unresolved)
                .map(|held| (owner, held))
        }) else {
            return false;
        };
        let Some(identity) = held.identity else {
            return false;
        };
        // Reuse admission evidence, not the actual face alone, to establish
        // that a simple clue can get this outstanding card played.
        let can_clue = is_playable_now(view, identity) && analysis_clue_candidates(deductions, profile, analysis)
            .iter()
            .any(|candidate| {
                candidate.purpose() == CluePurpose::Play
                    && candidate.immediate_play()
                    && matches!(candidate.action, Action::Clue { target, clue }
                    if target.index() == owner && clue.matches(identity)
                        && crate::h_group::prospective::ProspectiveClue::new(
                            view, profile, target, clue,
                            &crate::h_group::hand::touched_cards(view, target, clue)
                        ).primary_interpretation().is_some_and(|meaning| meaning.focus == *unresolved && meaning.play_identities.contains(identity)))
            });
        if !can_clue {
            return false;
        }
        unannounced.push((PlayerId::from_index(owner), identity));
    }
    funded_completion_schedule(view, plan.known_plays.clone(), unannounced, Some(identity))
}

/// Shared token/drawing-clock simulation for a direct play or an initial Burn.
/// Unknown draws never contribute a card or a clue refund to this certificate.
pub(super) fn funded_completion_schedule(
    view: &PlayerView,
    mut plays: Vec<(PlayerId, Card)>,
    mut unannounced: Vec<(PlayerId, Card)>,
    initial_play: Option<Card>,
) -> bool {
    let mut heights = view.play_stacks.each_ref().map(Vec::len);
    let mut tokens = view.clue_tokens;
    let mut deck = view.deck_size;
    let mut final_turns = view.final_turns_remaining;
    let mut actor = view.current_player;
    let bound = (plays.len() + unannounced.len()) * view.hands.len() + 1;
    for step in 0..bound {
        if final_turns == Some(0) {
            return false;
        }
        let was_final = final_turns.is_some();
        let play = plays.iter().position(|(owner, candidate)| {
            *owner == actor
                && usize::from(candidate.rank.number()) == heights[candidate.suit.index()] + 1
                && (step != 0 || initial_play == Some(*candidate))
        });
        if let Some(index) = play {
            let (_, played) = plays.remove(index);
            heights[played.suit.index()] += 1;
            if plays.is_empty() && unannounced.is_empty() {
                return true;
            }
            if played.rank == Rank::Five {
                tokens = hanabi_core::refunded_clues(tokens);
            }
            if deck > 0 {
                deck -= 1;
                if deck == 0 {
                    final_turns = Some(view.player_count());
                }
            }
        } else {
            if (step == 0 && initial_play.is_some()) || tokens == 0 {
                return false;
            }
            if let Some(index) = unannounced.iter().position(|(owner, _)| *owner != actor) {
                plays.push(unannounced.remove(index));
            } else if !unannounced.is_empty() {
                return false;
            }
            // Once all remaining plays are announced, an idle turn can burn.
            tokens -= 1;
        }
        if was_final {
            final_turns = final_turns.map(|turns| turns.saturating_sub(1));
        }
        actor = actor.next_player(view.hands.len());
    }
    false
}

pub(super) fn endgame_progress(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    analysis: &HGroupAnalysis,
    candidate: &CompiledClueAction,
) -> Option<TerminalPlanProgress> {
    let view = deductions.view();
    if candidate.move_kind() == Some(HGroupMoveKind::Burn) {
        return burn_progress(deductions, profile, analysis, candidate);
    }
    let is_multi_action_ignition = matches!(
        candidate.move_kind(),
        Some(
            HGroupMoveKind::ReplayDoubleIgnition
                | HGroupMoveKind::TrashDoubleIgnition
                | HGroupMoveKind::PokeDoubleIgnition
                | HGroupMoveKind::ChopMoveIgnition
                | HGroupMoveKind::BombDoubleIgnition
                | HGroupMoveKind::BombTripleIgnition
        )
    ) && candidate.action_coverage() >= 2;
    if !((candidate.purpose() == CluePurpose::Play && candidate.immediate_play())
        || is_multi_action_ignition)
        || convention_known_trash_discard(view, &analysis.inferences).is_none()
        // This override replaces an unnecessary token-generating discard,
        // not an already available play that advances the same final plan.
        // Reviewed p4v0s415 turn 45: playing p4 unlocks Alice's p5; the final
        // g5 clue must not categorically outrank that productive action.
        || !analysis.inferences.playable_now.is_empty()
    {
        return None;
    }
    let plan = endgame_completion_plan(deductions, profile, analysis)?;
    if plan.unresolved_cards.is_empty() || view.clue_tokens == 0 {
        return None;
    }
    // The aggregate Ignition count only certifies independent final 5s;
    // lower-rank dependencies require a move-by-move schedule instead.
    if is_multi_action_ignition
        && plan.unresolved_cards.iter().any(|card| {
            crate::h_group::identity::sight_of(view, *card)
                .may_be(|identity| identity.rank != Rank::Five)
        })
    {
        return None;
    }
    let Action::Clue { target, clue } = candidate.action else {
        return None;
    };
    let advances_plan = (is_multi_action_ignition
        && candidate.action_coverage()
            >= u8::try_from(plan.unresolved_cards.len()).unwrap_or(u8::MAX))
        || view.hands[target.index()].iter().any(|card| {
            plan.unresolved_cards.contains(&card.id)
                && card.identity.is_some_and(|identity| clue.matches(identity))
        });
    if !advances_plan {
        return None;
    }
    // Fund the sequence, not every remaining clue up front. One clue can
    // secure multiple 5s, and each completed 5 refunds a token before the
    // remaining one-for-one clues are needed. Never count an unseen 5.
    let secured_cards = if is_multi_action_ignition {
        plan.unresolved_cards.len()
    } else {
        view.hands[target.index()]
            .iter()
            .filter(|card| {
                plan.unresolved_cards.contains(&card.id)
                    && card.identity.is_some_and(|identity| clue.matches(identity))
            })
            .count()
    };
    let secured_fives = plan
        .unresolved_cards
        .iter()
        .filter(|card| {
            crate::h_group::identity::sight_of(view, **card).is_seen_as(|identity| {
                identity.rank == Rank::Five
                    && (is_multi_action_ignition
                        || (view.hands[target.index()]
                            .iter()
                            .any(|held| held.id == **card)
                            && clue.matches(identity)))
            })
        })
        .count();
    let remaining_clues = plan.unresolved_cards.len().saturating_sub(secured_cards);
    if !crate::h_group::plan::ResourceSchedule::funds_final_fives(
        view.clue_tokens,
        secured_fives,
        remaining_clues,
    ) {
        return None;
    }
    let best_clue_coverage = analysis_clue_candidates(deductions, profile, analysis)
        .iter()
        .map(|candidate| candidate.action_coverage())
        .max()
        .unwrap_or(0);
    if candidate.action_coverage() < best_clue_coverage {
        // The endgame-progress override exists to prefer completing the plan
        // over manufacturing an unnecessary clue token. It must not promote
        // a direct one-for-one 5 clue above an available convention line that
        // deterministically advances more of that same plan (for example, a
        // Trash Double Ignition of two final 5s).
        return None;
    }
    let (_, discard_score) = scored_discard_candidate(view, &analysis.inferences, profile)?;
    Some(TerminalPlanProgress::new(
        i32::from(discard_score),
        i32::from(candidate.score()),
    ))
}
