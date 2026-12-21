//! Observer inferences derived from one history replay.

use crate::h_group::connection::ConnectionManager;
use crate::h_group::model::ConventionCardState;
use crate::h_group::model::HGroupCardInference;
use crate::h_group::model::HGroupClueInterpretation;
use hanabi_core::PlayerView;

use hanabi_core::{CardId, ObservedEvent};

use super::{build_h_group_analysis, discard::convention_known_trash_discard};
use crate::{
    HGroupProfile, LogicalDeductions,
    h_group::{
        action_schedule::ActionSchedule,
        h_group_phase,
        hand::chop,
        identity::is_playable_now,
        interpretation::{convention_card_inferences, infer_clue_to_self},
        model::{
            CardSet, HGroupClueKind, HGroupConnection, HGroupConnectionKind,
            HGroupConnectionPromise, HGroupIdentityStatus, HGroupInferences, HGroupPlayObligation,
            HGroupState,
        },
        move_kind::HGroupMoveKind,
        rules::{HGroupRuleId, rule_enabled},
    },
};

/// Applies the implemented cumulative H-Group semantics to a logical view.
#[must_use]
pub(in crate::h_group) fn infer_h_group(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
) -> HGroupInferences {
    build_h_group_analysis(deductions, profile).inferences
}

pub(in crate::h_group) fn infer_h_group_from_replay(
    deductions: &LogicalDeductions,
    replay: HGroupState,
    profile: HGroupProfile,
) -> HGroupInferences {
    let view = deductions.view();
    let action_schedule = ActionSchedule::from_replay(view, &replay);
    let promptable = replay.promptable();
    let gotten = replay.gotten_from(&promptable);
    let chops = replay
        .hands
        .iter()
        .map(|hand| chop(hand, &gotten))
        .collect::<Vec<_>>();
    let cards = convention_card_inferences(deductions, &replay);
    let discard_now = own_required_discards(view, &replay, &action_schedule, &cards);
    let held_save_collateral = held_save_collateral(&replay.clues);
    let mut inferred = HGroupInferences {
        clues: replay.clues,
        chops,
        cards,
        early_game: replay.early_game,
        invisibly_clued: replay.cards.invisibly_clued.iter().copied().collect(),
        signals: replay.signals.into_vec(),
        chop_moved: replay.cards.chop_moved.iter().copied().collect(),
        discard_now,
        must_clue: replay.must_clue.iter().copied().collect(),
        unneeded_two_saves: replay.unneeded_two_saves.clone(),
        phase: h_group_phase(view, replay.early_game),
        ..HGroupInferences::default()
    };
    inferred.connection_promises =
        connection_promises(deductions, &replay.pending_connections, &inferred);
    collect_playable_now(
        deductions,
        &replay.cards,
        &action_schedule,
        &held_save_collateral,
        &mut inferred,
    );
    let stacked_preemption = stacked_preemption(view, &replay.cards, &mut inferred);
    if let Some(focus) = action_schedule.preferred_rank_focus(&inferred.playable_now) {
        inferred.priority_plays.push(focus);
    }
    let replay_parts = ReplayParts {
        hands: &replay.hands,
        cards: &replay.cards,
        pending_connections: &replay.pending_connections,
    };
    add_anxiety_play(view, profile, &replay_parts, &gotten, &mut inferred);
    resolve_due_connection(
        deductions,
        profile,
        &replay_parts,
        stacked_preemption,
        &mut inferred,
    );
    if rule_enabled(profile, HGroupRuleId::Priority)
        && inferred
            .connection
            .is_some_and(|connection| action_schedule.connection_layer_demonstrated(connection))
    {
        inferred
            .demonstrated_connections
            .extend(inferred.connection.map(|connection| connection.card));
    }
    inferred.completed_connection_focuses = action_schedule
        .completed_connection_focuses(&inferred.playable_now)
        .iter()
        .copied()
        .collect();
    #[cfg(debug_assertions)]
    check_owner_read_model(deductions, &replay.knowledge, &inferred);
    inferred.projection_requirements =
        crate::h_group::projection_requirements::compile(view, &inferred);
    inferred
}

/// The replay state the later inference phases read after its clues and
/// signals have moved into the inferences.
struct ReplayParts<'a> {
    hands: &'a [Vec<CardId>],
    cards: &'a ConventionCardState,
    pending_connections: &'a ConnectionManager,
}

/// The observer's scheduled discards, minus cards that owe a play.
fn own_required_discards(
    view: &PlayerView,
    replay: &HGroupState,
    action_schedule: &ActionSchedule,
    cards: &[HGroupCardInference],
) -> Vec<CardId> {
    let mut own_required_discards: Vec<CardId> = action_schedule
        .required_discards_for(view.observer)
        .collect();
    own_required_discards.retain(|card| {
        !replay.cards.forced_playable.contains(card)
            && cards
                .iter()
                .find(|knowledge| knowledge.card == *card)
                .is_none_or(|knowledge| knowledge.play_obligation.is_none())
    });
    own_required_discards
}

/// Save Clue collateral that no later Play Clue has focused.
fn held_save_collateral(clues: &[HGroupClueInterpretation]) -> CardSet {
    let mut held_save_collateral = CardSet::default();
    for (index, clue) in clues.iter().enumerate() {
        if !matches!(clue.kind, HGroupClueKind::Save(_)) {
            continue;
        }
        for card in &clue.new_non_focus {
            let later_play = clues[index + 1..]
                .iter()
                .any(|later| later.focus == *card && matches!(later.kind, HGroupClueKind::Play));
            if !later_play {
                held_save_collateral.insert(*card);
            }
        }
    }
    held_save_collateral
}

/// The observer's own active connection promises, with their eligible
/// candidate cards.
fn connection_promises(
    deductions: &LogicalDeductions,
    pending_connections: &ConnectionManager,
    inferred: &HGroupInferences,
) -> Vec<HGroupConnectionPromise> {
    let view = deductions.view();
    pending_connections
        .active()
        .filter(|pending| {
            pending.actor == view.observer
                && pending.cards.iter().any(|candidate| {
                    inferred
                        .card(*candidate)
                        .is_some_and(|card| card.identities.contains(pending.expected))
                })
        })
        .map(|pending| HGroupConnectionPromise {
            cards: pending
                .cards
                .iter()
                .copied()
                .filter(|card| {
                    crate::h_group::model::connection_candidate_is_eligible(
                        pending.kind,
                        pending.expected,
                        *card,
                        &pending.cards,
                        &inferred.cards,
                        deductions,
                    )
                })
                .collect(),
            identity: pending.expected,
        })
        .collect()
}

/// Cards the observer may play now on their convention notes.
fn collect_playable_now(
    deductions: &LogicalDeductions,
    replay_cards: &ConventionCardState,
    action_schedule: &ActionSchedule,
    held_save_collateral: &CardSet,
    inferred: &mut HGroupInferences,
) {
    let view = deductions.view();
    let blocked_connection_cards = action_schedule.blocked_cards();
    let fixed_cards = replay_cards.facts.fixed_cards();
    for card in &inferred.cards {
        let logically_playable = logically_playable(deductions, card.card);
        let fixed_before_identity_became_playable = logically_playable
            && action_schedule.fix_predated_playability(card.card, card.identities);
        if (!fixed_cards.contains(&card.card)
            || replay_cards.forced_playable.contains(&card.card)
            || fixed_before_identity_became_playable)
            && !replay_cards.invalidated_focuses.contains(&card.card)
            && !replay_cards.declined_direct_plays.contains(&card.card)
            && (!blocked_connection_cards.contains(&card.card)
                || replay_cards.forced_playable.contains(&card.card))
            && card.identity_status != HGroupIdentityStatus::Provisional
            && (!held_save_collateral.contains(&card.card) || logically_playable)
            && card
                .identities
                .all_nonempty(|identity| is_playable_now(view, identity))
        {
            inferred.playable_now.push(card.card);
        }
    }
}

/// A Stacked Ejection or Discharge on the observer leaves only its forced
/// card due; returns that card.
fn stacked_preemption(
    view: &PlayerView,
    replay_cards: &ConventionCardState,
    inferred: &mut HGroupInferences,
) -> Option<CardId> {
    let stacked_preemption = inferred
        .signals
        .iter()
        .rev()
        .find(|signal| {
            signal.target == Some(view.observer)
                && matches!(
                    signal.kind,
                    HGroupMoveKind::StackedEjection | HGroupMoveKind::StackedDischarge
                )
        })
        .and_then(|signal| signal.cards.first().copied())
        .filter(|card| replay_cards.forced_playable.contains(card));
    if let Some(forced) = stacked_preemption {
        // A Stacked Ejection/Discharge explicitly tells a loaded player to
        // play a different Finesse Position before their existing connector.
        // Keeping both actions due lets ordinary connection priority erase
        // the very precedence communicated by the advanced move.
        inferred.playable_now.retain(|card| *card == forced);
    }
    stacked_preemption
}

/// A locked player with no clue tokens and nothing else to do plays by
/// Anxiety.
fn add_anxiety_play(
    view: &PlayerView,
    profile: HGroupProfile,
    replay: &ReplayParts<'_>,
    gotten: &CardSet,
    inferred: &mut HGroupInferences,
) {
    if rule_enabled(profile, HGroupRuleId::Stalling)
        && view.clue_tokens == 0
        && inferred.playable_now.is_empty()
        // Fully protected is not locked when a known-trash discard exists.
        // Do not turn a Trash Chop Move into an invented blind play.
        && convention_known_trash_discard(view, inferred).is_none()
        && !replay.pending_connections.actor_has_active(view.observer)
    {
        let own_hand = &replay.hands[view.observer.index()];
        if !own_hand.is_empty() && own_hand.iter().all(|card| gotten.contains(card)) {
            let mut best = None::<(CardId, usize, usize)>;
            for card in own_hand.iter().rev().copied() {
                if replay.cards.invalidated_focuses.contains(&card) {
                    continue;
                }
                let Some(note) = inferred.card(card) else {
                    continue;
                };
                let total = note.identities.len();
                let playable = note
                    .identities
                    .iter()
                    .filter(|identity| is_playable_now(view, *identity))
                    .count();
                if total == 0 || playable == 0 {
                    continue;
                }
                // Anxiety explicitly resolves ambiguity by playability,
                // then leftmost position. Overlapping identity domains must
                // not suppress that convention-provided choice.
                // https://hanabi.github.io/level-9/#the-anxiety-play-forcing-a-locked-player-to-play
                if best.is_none_or(|(_, best_playable, best_total)| {
                    playable * best_total > best_playable * total
                }) {
                    best = Some((card, playable, total));
                }
            }
            if let Some((card, _, _)) = best {
                inferred.playable_now.push(card);
                if let Some(note) = inferred.cards.iter_mut().find(|note| note.card == card) {
                    note.play_obligation = Some(HGroupPlayObligation::Anxiety);
                }
            }
        }
    }
}

/// The connection the observer is due to continue, or else an unresolved
/// play promise on their own clued card.
fn resolve_due_connection(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    replay: &ReplayParts<'_>,
    stacked_preemption: Option<CardId>,
    inferred: &mut HGroupInferences,
) {
    let view = deductions.view();
    let connection = stacked_preemption
        .is_none()
        .then(|| {
            replay
                .pending_connections
                .active()
                .filter(|pending| {
                    // A later connection can be established while an earlier card in
                    // the same suit is already promised. It becomes actionable only
                    // after that predecessor reaches the stack; otherwise connection
                    // priority would make the successor misplay first.
                    pending.actor == view.observer
                        && pending.cards.first().is_none_or(|card| {
                            !replay
                                .cards
                                .facts
                                .is_exact_transfer(*card, pending.expected)
                        })
                        && is_playable_now(view, pending.expected)
                })
                .min_by_key(|pending| {
                    // A fresh blind response from Bluff Seat must resolve
                    // immediately, ahead of an ordinary clued Prompt. It
                    // cannot jump an older Finesse (Queued Bluffs are illegal).
                    // https://hanabi.github.io/level-11/#lie-principle
                    let immediate_blind_response = rule_enabled(profile, HGroupRuleId::Bluffs)
                        && pending.kind == HGroupConnectionKind::Finesse
                        && view.history.last().is_some_and(|entry| {
                            matches!(entry.event, ObservedEvent::Clued { giver, .. }
                                if giver.next_player(view.hands.len()) == view.observer)
                                && replay
                                    .pending_connections
                                    .was_created_on(pending, entry.turn)
                        })
                        && !crate::h_group::bluff::bluff_is_queued(
                            replay.pending_connections,
                            view.observer,
                            Some(pending.focus),
                        );
                    if immediate_blind_response {
                        0
                    } else {
                        match pending.kind {
                            HGroupConnectionKind::Prompt => 1,
                            HGroupConnectionKind::Finesse => 2,
                        }
                    }
                })
                .and_then(|pending| {
                    // A disjunctive Prompt is an ordered obligation: play its newest
                    // candidate first, then continue left-to-right if that card was
                    // merely playable. Ambiguous per-card notes cannot safely skip
                    // a candidate because Good Touch creates correlated alternatives
                    // ("if the focus is R1 this card is not R1", and vice versa).
                    // An exact known different identity does rule a candidate out.
                    pending
                        .cards
                        .iter()
                        .copied()
                        .find(|card| {
                            crate::h_group::model::connection_candidate_is_eligible(
                                pending.kind,
                                pending.expected,
                                *card,
                                &pending.cards,
                                &inferred.cards,
                                deductions,
                            )
                        })
                        .map(|card| (pending, card))
                })
        })
        .flatten();
    if let Some((pending, card)) = connection {
        inferred.connection = Some(HGroupConnection {
            card,
            identity: pending.expected,
            kind: pending.kind,
            focus: pending.focus,
        });
    } else {
        resume_unresolved_play_promise(deductions, replay, inferred);
    }
}

/// Self-Prompts and unresolved play promises survive intervening turns.
fn resume_unresolved_play_promise(
    deductions: &LogicalDeductions,
    replay: &ReplayParts<'_>,
    inferred: &mut HGroupInferences,
) {
    let view = deductions.view();
    let fixed_cards = replay.cards.facts.fixed_cards();
    // Self-Prompt and unresolved play promises survive intervening turns.
    // A promise its owner has explicitly declined is excluded: replay
    // already recorded that lifecycle transition in `invalidated_focuses`.
    let own_cards = replay.hands[view.observer.index()]
        .iter()
        .copied()
        .collect::<CardSet>();
    let mut seen_focus = CardSet::default();
    let unresolved = inferred
        .clues
        .iter()
        .rev()
        .filter(|clue| {
            clue.target == view.observer
                && matches!(clue.kind, HGroupClueKind::Play | HGroupClueKind::PlayOrSave)
                && own_cards.contains(&clue.focus)
                && !fixed_cards.contains(&clue.focus)
                && !replay.cards.invalidated_focuses.contains(&clue.focus)
                && !replay.cards.declined_direct_plays.contains(&clue.focus)
                && seen_focus.insert(clue.focus)
        })
        .cloned()
        .collect::<Vec<_>>();
    for clue in unresolved {
        let waiting_on_other_player = replay
            .pending_connections
            .active()
            .any(|pending| pending.focus == clue.focus && pending.actor != view.observer);
        if waiting_on_other_player {
            continue;
        }
        let previously_gotten = clue.previously_gotten.iter().copied().collect();
        infer_clue_to_self(deductions, &clue, &previously_gotten, inferred);
        if inferred.connection.is_some() {
            break;
        }
    }
}

/// Checks that the public convenience collections agree with the canonical
/// owner read model, so they cannot drift from per-card knowledge. The read
/// model feeds nothing else.
#[cfg(debug_assertions)]
fn check_owner_read_model(
    deductions: &LogicalDeductions,
    knowledge: &crate::h_group::knowledge_effects::ConventionKnowledge,
    inferred: &HGroupInferences,
) {
    let view = deductions.view();
    debug_assert!(
        crate::h_group::owner_knowledge_read_model(deductions, knowledge, inferred)
            .iter()
            .all(|card| {
                let note = inferred.card(card.card);
                note.is_some_and(|note| {
                    note.play_obligation == card.play_obligation
                        && note.focused == card.facts.focused
                        && note.saved == card.facts.saved
                        && note.finessed == card.facts.finessed
                        && card.classifications.playable
                            == (inferred.playable_now.contains(&card.card)
                                || inferred
                                    .connection
                                    .is_some_and(|connection| connection.card == card.card))
                        && card.position.chop
                            == (inferred.chops[view.observer.index()] == Some(card.card))
                        && card.position.chop_moved == inferred.chop_moved.contains(&card.card)
                        && card.classifications.discard_now
                            == inferred.discard_now.contains(&card.card)
                        && (card.sources.is_empty()
                            || card.sources.iter().all(|source| source.turn() <= view.turn))
                })
            })
    );
}

/// Whether every identity the logical deductions allow for `card` is
/// playable now.
pub(super) fn logically_playable(deductions: &LogicalDeductions, card: CardId) -> bool {
    let view = deductions.view();
    deductions
        .possible_identities(card)
        .is_some_and(|identities| {
            identities.all_nonempty(|identity| is_playable_now(view, identity))
        })
}
