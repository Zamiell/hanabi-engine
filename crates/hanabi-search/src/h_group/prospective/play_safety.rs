//! Whether a prospective play or Save leaves an observer with an unsafe or
//! misleading inference.
use super::{
    Card, CardId, Clue, HGroupClueKind, HGroupProfile, HGroupSaveKind, HandAssignmentVisitEnd,
    IdentitySet, LogicalDeductions, PerspectiveProjector, PlayerId, PlayerView, ProspectiveClueKey,
    ProspectiveSaveKey, Rank, cache_save_validation, cached_save_validation, infer_h_group,
    infer_h_group_from_replay, is_playable_now, projected_h_group_replay, prospective_clue_view,
    prospective_play_view,
};
use crate::{h_group, h_group::prospective::ProspectiveClue};

/// The most source-hand worlds a contextual Save validation enumerates. An
/// incomplete enumeration proves nothing safe.
const MAX_SAVE_VALIDATION_WORLDS: usize = 256;

pub(super) const fn exhaustive_world_validation_is_safe(
    end: HandAssignmentVisitEnd,
    unsafe_world_found: bool,
) -> bool {
    !unsafe_world_found && matches!(end, HandAssignmentVisitEnd::Exhausted)
}

pub(in crate::h_group) fn prospective_play_has_unsafe_inference(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    card: CardId,
) -> bool {
    let source = deductions.view();
    let inferred = infer_h_group(deductions, profile);
    let identity = deductions
        .possible_identities(card)
        .and_then(IdentitySet::single)
        .or_else(|| {
            inferred
                .card(card)
                .and_then(|note| note.identities.single())
        });
    let Some(identity) = identity else {
        return false;
    };
    assumed_play_has_unsafe_inference(source, profile, card, identity)
}

/// Conditional consequence check: `identity` is the promised play, not a
/// revelation of the actor's hidden card. AFPB must check every teammate, not
/// merely the player immediately after the actor.
/// <https://hanabi.github.io/extras/special-finesses/#the-ambiguous-finesse-pass-back-afpb>
pub(in crate::h_group) fn assumed_play_has_unsafe_inference(
    source: &PlayerView,
    profile: HGroupProfile,
    card: CardId,
    identity: Card,
) -> bool {
    (0..source.hands.len()).any(|index| {
        let following = PlayerId::from_index(index);
        following != source.observer
            && assumed_play_misleads_observer(source, profile, card, identity, following)
    })
}

fn assumed_play_misleads_observer(
    source: &PlayerView,
    profile: HGroupProfile,
    card: CardId,
    identity: Card,
    following: PlayerId,
) -> bool {
    let Some((baseline_deductions, baseline_replay)) =
        projected_h_group_replay(source, profile, following)
    else {
        return true;
    };
    let baseline = infer_h_group_from_replay(&baseline_deductions, baseline_replay, profile);
    let after_play = prospective_play_view(source, source.observer, card, identity);
    let Some((after_deductions, after_replay)) =
        projected_h_group_replay(&after_play, profile, following)
    else {
        return true;
    };
    let causal_cards = after_replay
        .signals
        .iter()
        .filter(|signal| signal.turn == source.turn)
        .flat_map(|signal| signal.cards.iter().copied())
        .collect::<h_group::model::CardSet>();
    let after = infer_h_group_from_replay(&after_deductions, after_replay, profile);
    let mut newly_promised = after
        .playable_now
        .iter()
        .copied()
        .filter(|candidate| !baseline.playable_now.contains(candidate))
        .chain(
            after
                .connection
                .map(|connection| connection.card)
                .filter(|candidate| {
                    baseline.connection.is_none_or(|prior| {
                        prior.card != *candidate
                            || after
                                .connection
                                .is_some_and(|next| next.identity != prior.identity)
                    })
                }),
        );

    // A play into a successor visible outside the misled player's Finesse
    // Position turns Priority off: a teammate acting before them is committed
    // to a Load Clue on that card, so the apparent Priority Finesse is not a
    // misplay the actor causes.
    // <https://hanabi.github.io/level-25/#the-load-clue>
    let load_clue_committed = |candidate: CardId| {
        let player_count = source.hands.len();
        let distance = source.observer.seat_distance(following, player_count);
        let Some(successor) = identity.successor() else {
            return false;
        };
        distance >= 2
            && source.clue_tokens > 0
            && source.hands[following.index()]
                .iter()
                .any(|card| card.id != candidate && card.identity == Some(successor))
    };
    newly_promised.any(|candidate| {
        h_group::identity::sight_of(source, candidate).is_seen_as(|actual| {
            if load_clue_committed(candidate) {
                return false;
            }
            let caused_by_play = causal_cards.contains(&candidate)
                || (actual.suit == identity.suit
                    && (actual.rank.number() > identity.rank.number()
                        || after.connection.is_some_and(|connection| {
                            connection.card == candidate
                                && connection.identity.suit == identity.suit
                                && connection.identity.rank.number() > identity.rank.number()
                        })));
            caused_by_play && !is_playable_now(&after_play, actual)
        })
    })
}

impl ProspectiveClue<'_> {
    pub(in crate::h_group) fn marks_focus_saved(self, focus: CardId) -> bool {
        let Self {
            source,
            profile,
            target,
            clue,
            touched,
        } = self;
        let key = ProspectiveSaveKey {
            clue: ProspectiveClueKey {
                target,
                clue,
                touched: touched.to_vec(),
            },
            focus,
        };
        if let Some(safe) = cached_save_validation(source, profile, &key) {
            return safe;
        }
        let Some(compiled) = self.compile() else {
            return false;
        };
        if !compiled.projection(target).is_some_and(|projection| {
            projection.inferred.is_saved(focus)
                && h_group::identity::sight_of(source, focus).is_seen_as(|actual| {
                    projection
                        .inferred
                        .cards
                        .iter()
                        .any(|note| note.card == focus && note.identities.contains(actual))
                })
        }) {
            cache_save_validation(source, profile, key, false);
            return false;
        }

        // Ordinary Level 1 Save precedence is independent of the giver's hidden
        // hand. Rank 2/5 clues may be represented as `PlayOrSave` when the focus
        // spans both categories, but it remains saved in every branch. A genuinely
        // critical focus is likewise invariant, including a color clue with
        // both a playable identity and a Critical Save alternative. Resolving
        // more of the giver's cards may narrow the recipient's Save identities
        // but cannot turn the focus into a non-Save. Eight-Clue Saves remain contextual and require
        // the exhaustive check below.
        let primary_save_is_hidden_hand_invariant =
            compiled
                .primary_interpretation()
                .is_some_and(|interpretation| {
                    interpretation.focus == focus
                        && (matches!(
                            interpretation.kind,
                            HGroupClueKind::Save(
                                HGroupSaveKind::Five
                                    | HGroupSaveKind::Two
                                    | HGroupSaveKind::Critical
                            )
                        ) || matches!(interpretation.kind, HGroupClueKind::PlayOrSave)
                            && !interpretation.save_identities.is_empty()
                            && (matches!(clue, Clue::Rank(Rank::Two | Rank::Five))
                                || interpretation.save_identities.iter().all(|identity| {
                                    h_group::identity::is_critical_save_identity(source, identity)
                                })))
                });
        if primary_save_is_hidden_hand_invariant {
            cache_save_validation(source, profile, key, true);
            return true;
        }

        // The recipient sees the giver's complete hand even though the giver does
        // not. Stream joint, card-count-consistent giver hands and stop at the
        // first counterexample. A traversal limit is not a proof of safety.
        let mut unsafe_world_found = false;
        let Some(visit) = PerspectiveProjector::new(source, profile).visit_source_hand_worlds(
            MAX_SAVE_VALIDATION_WORLDS,
            |world| {
                let after_clue = prospective_clue_view(world, target, clue, touched);
                let unsafe_world =
                    PerspectiveProjector::project_resolved_owned(after_clue, profile, target)
                        .is_none_or(|(deductions, replay)| {
                            replay.cards.chop_moved.contains(&focus)
                                || !infer_h_group_from_replay(&deductions, replay, profile)
                                    .is_saved(focus)
                        });
                unsafe_world_found = unsafe_world;
                unsafe_world
            },
        ) else {
            cache_save_validation(source, profile, key, false);
            return false;
        };
        let safe = exhaustive_world_validation_is_safe(visit.end, unsafe_world_found);
        cache_save_validation(source, profile, key, safe);
        safe
    }
}
