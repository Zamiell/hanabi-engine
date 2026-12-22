//! Connection hazards a prospective clue creates for its recipient and the
//! other players.
use super::{
    Action, Card, CardId, ConnectionObligation, HGroupInferences, HGroupMoveKind, HGroupProfile,
    HGroupState, IdentitySet, PerspectiveDepth, PerspectiveProjector, PlayerId, PlayerView,
    ProspectiveTransition, TeamConventionSnapshot, compiled_baseline_team,
    infer_h_group_from_replay, is_playable_now, prospective_baseline_projection,
    prospective_clue_view, replay_identity_is_queued,
};
use crate::h_group::{self, identity::sight_of, prospective::ProspectiveClue};

impl ProspectiveClue<'_> {
    pub(in crate::h_group) fn has_unsafe_connection(
        self,
        focus: CardId,
        expect_immediate_focus: bool,
    ) -> bool {
        let hazard = self.hazard(focus, expect_immediate_focus);
        hazard.is_some()
    }

    /// A clue may create a play by leaving a newly locked recipient at zero
    /// tokens, rather than by immediately promising its focus. Use the ordinary
    /// recipient policy at their actual arrival; never fill unknown draws.
    /// <https://hanabi.github.io/level-9/#the-anxiety-play-forcing-a-locked-player-to-play>
    pub(in crate::h_group) fn anxiety_play(self) -> Option<CardId> {
        let Self {
            source,
            profile,
            target,
            clue,
            touched,
        } = self;

        if source.clue_tokens != 1
            || !h_group::rules::rule_enabled(profile, h_group::rules::HGroupRuleId::Stalling)
        {
            return None;
        }
        let after = prospective_clue_view(source, target, clue, touched);
        let arrival = project_recipient_arrival(&after, profile, target, touched)?;
        let projection = arrival.projection(target)?;
        let Action::Play(card) =
            h_group::decision::select_h_group_action(&projection.deductions, profile)?
        else {
            return None;
        };
        (projection.inferred.card(card).is_some_and(|note| {
            note.play_obligation == Some(h_group::model::HGroupPlayObligation::Anxiety)
        }) && sight_of(source, card)
            .is_seen_as(|identity| is_playable_now(projection.deductions.view(), identity)))
        .then_some(card)
    }

    pub(in crate::h_group) fn hazard(
        self,
        focus: CardId,
        expect_immediate_focus: bool,
    ) -> Option<ProspectiveClueHazard> {
        let Self { source, target, .. } = self;
        let Some(snapshot) = self.compile() else {
            return Some(ProspectiveClueHazard::ProjectionFailed);
        };
        let Some(initial_recipient) = snapshot.team.projection(target) else {
            return Some(ProspectiveClueHazard::ProjectionFailed);
        };
        let Some(baseline) = prospective_baseline_projection(source, self.profile, target) else {
            return Some(ProspectiveClueHazard::ProjectionFailed);
        };
        let arrival = (expect_immediate_focus
            && snapshot.after.current_player != target
            && !initial_recipient.inferred.playable_now.contains(&focus))
        .then(|| project_recipient_arrival(&snapshot.after, self.profile, target, self.touched))
        .flatten();
        let team = arrival.as_ref().unwrap_or(&snapshot.team);
        let after_clue = &team.source;
        let Some(recipient) = team.projection(target) else {
            return Some(ProspectiveClueHazard::ProjectionFailed);
        };
        let replay = &recipient.replay;
        let inferred = &recipient.inferred;
        let intervening_bluff = has_intervening_bluff(source, &snapshot.team, target, focus);
        if let Some(hazard) = recipient_projection_hazard(
            RecipientProjectionComparison {
                source: arrival.as_ref().map_or(source, |_| after_clue),
                replay,
                inferred,
                baseline: &baseline.replay,
                baseline_inferred: &baseline.inferred,
            },
            focus,
            expect_immediate_focus,
            intervening_bluff,
        ) {
            return Some(hazard);
        }
        // Candidate safety must use the recipient's resolved action note, not the
        // raw set of every clue-time branch. A rank clue can initially admit both
        // direct and delayed identities, then settle to its sole direct play after
        // connection validation. Treating a discarded delayed branch as a live
        // Good Touch promise incorrectly rejects the direct clue as duplication.
        let (new_play_identities, new_connection_cards) = prospective_new_good_touch_identities(
            source,
            replay,
            inferred,
            target,
            focus,
            arrival.is_some(),
        );
        let Some(duplicates_existing_promise) = duplicates_good_touch_superposition(
            source,
            self.profile,
            focus,
            new_play_identities,
            &new_connection_cards,
        ) else {
            return Some(ProspectiveClueHazard::ProjectionFailed);
        };
        if duplicates_existing_promise {
            // Good Touch reserves every delayed branch of a clue's convention
            // superposition, not just the focus card's visible face in the
            // giver's hand. Immediate multi-1 alternatives are not independent
            // identity promises. An unresolved promise in the giver's own hand is
            // exempt because the recipient sees its identity and resolves the
            // correlation. Once the giver also knows its exact identity, however,
            // Good Touch forbids creating the same promise in another hand.
            // Source: https://hanabi.github.io/level-1/#good-touch-principle
            return Some(ProspectiveClueHazard::DuplicateGoodTouchPromise);
        }
        if expect_immediate_focus
            && sight_of(source, focus).is_seen_as(|identity| is_playable_now(source, identity))
            && recipient_follow_up_is_unsafe(source, after_clue, self.profile, target, focus)
        {
            return Some(ProspectiveClueHazard::RecipientWrongConnection);
        }
        if other_player_projection_is_unsafe(source, after_clue, self.profile, target, team) {
            return Some(ProspectiveClueHazard::OtherPlayerWrongPromise);
        }
        // Good Touch includes connectors, not only the focused identity. A
        // Finesse must not make one player play a card while this same clue
        // touches a different, useful copy in the recipient's hand.
        // https://hanabi.github.io/beginner/good-touch-principle/
        if replay.pending_connections.iter().any(|connection| {
            connection.focus == focus
                && (arrival.is_none() || new_play_identities.contains(connection.focus_identity))
                && is_new_connection(connection, &baseline.replay)
                && self.touched.iter().any(|card| {
                    !connection.cards.contains(card)
                    && source.identity(*card) == Some(connection.expected)
                    // A collateral card the recipient knows is trash carries
                    // no competing play promise. Keep checking genuinely new
                    // duplicate promises, using pre-clue Good Touch evidence.
                    && !recipient.knows_trash(*card, &baseline.replay.promptable())
                })
        }) {
            return Some(ProspectiveClueHazard::DuplicateGoodTouchPromise);
        }
        if self.touched.len() <= 1 {
            return None;
        }
        replay
            .pending_connections
            .iter()
            .filter(|connection| connection.focus == focus)
            .filter(|connection| {
                arrival.is_none() || new_play_identities.contains(connection.focus_identity)
            })
            .filter(|connection| is_new_connection(connection, &baseline.replay))
            .any(|connection| {
                connection.cards.iter().copied().any(|card| {
                    sight_of(source, card).is_seen_as(|actual| {
                        actual != connection.expected && !is_playable_now(source, actual)
                    })
                })
            })
            .then_some(ProspectiveClueHazard::FalseConnectionIdentity)
    }
}

thread_local! {
    static CHECKING_RECIPIENT_ARRIVAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Admission may need the next player's response, not a static clue-time
/// note. Reuse the ordinary policy and symbolic transition: all draws stay
/// blank and each actor chooses from their own perspective. Nested candidate
/// checks retain conservative snapshot validation rather than recursively
/// launching another policy search. A missing transition is unknown, not safe.
pub(in crate::h_group) fn project_recipient_arrival(
    after_clue: &PlayerView,
    profile: HGroupProfile,
    target: PlayerId,
    touched: &[CardId],
) -> Option<TeamConventionSnapshot> {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            CHECKING_RECIPIENT_ARRIVAL.with(|active| active.set(false));
        }
    }
    if CHECKING_RECIPIENT_ARRIVAL.with(|active| active.replace(true)) {
        return None;
    }
    let _reset = Reset;
    let mut position = after_clue.clone();
    for _ in 0..position.hands.len() {
        if position.current_player == target {
            return Some(TeamConventionSnapshot::new(position, profile));
        }
        let actor = position.current_player;
        let (deductions, replay) = PerspectiveProjector::new(&position, profile)
            .project(actor, PerspectiveDepth::NestedRecipients)?;
        let inferred = infer_h_group_from_replay(&deductions, replay, profile);
        let action = h_group::decision::select_h_group_action(&deductions, profile)?;
        if let Action::Play(card) = action
            && sight_of(&position, card).is_seen_as(|identity| {
                touched.iter().any(|touched| {
                    *touched != card && position.identity(*touched) == Some(identity)
                })
            })
        {
            // Resolving a branch cannot erase the duplicate blind play
            // it actually executed while the other copy was touched.
            return None;
        }
        let (after, consequence) = h_group::symbolic_line::apply_symbolic_action(
            &position,
            &deductions,
            &inferred,
            actor,
            action,
        )?;
        if consequence.strikes > 0 {
            return None;
        }
        position = after;
    }
    None
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::h_group) enum ProspectiveClueHazard {
    ProjectionFailed,
    RecipientMissingFocusPlay,
    RecipientWrongSave,
    RecipientWrongPlay,
    RecipientWrongConnection,
    OtherPlayerWrongPromise,
    DuplicateGoodTouchPromise,
    FalseConnectionIdentity,
}

fn prospective_new_good_touch_identities(
    source: &PlayerView,
    replay: &HGroupState,
    inferred: &HGroupInferences,
    target: PlayerId,
    focus: CardId,
    at_decision_turn: bool,
) -> (IdentitySet, Vec<CardId>) {
    let interpretation = replay.clues.iter().rev().find(|interpretation| {
        interpretation.turn == source.turn
            && interpretation.target == target
            && interpretation.focus == focus
    });
    let interpreted_focus = interpretation.map_or_else(IdentitySet::default, |interpretation| {
        interpretation.play_identities
    });
    let focus_identities = if at_decision_turn || inferred.playable_now.contains(&focus) {
        inferred
            .cards
            .iter()
            .find(|card| card.card == focus)
            .map_or(interpreted_focus, |card| {
                interpreted_focus.intersection(card.identities)
            })
    } else {
        interpreted_focus
    };
    let connection_cards = interpretation.map_or_else(Vec::new, |interpretation| {
        interpretation
            .hypotheses
            .iter()
            .filter(|hypothesis| focus_identities.contains(hypothesis.focus_identity))
            .flat_map(|hypothesis| &hypothesis.connection_steps)
            .flat_map(|step| step.cards.iter().copied())
            .collect()
    });
    (focus_identities, connection_cards)
}

fn duplicates_good_touch_superposition(
    source: &PlayerView,
    profile: HGroupProfile,
    focus: CardId,
    new_play_identities: IdentitySet,
    new_connection_cards: &[CardId],
) -> Option<bool> {
    let giver_hand = source.hands[source.observer.index()]
        .iter()
        .map(|card| card.id)
        .collect::<Vec<_>>();
    let baseline_team = compiled_baseline_team(source, profile);
    let mut baseline_possible_promises = IdentitySet::default();
    for player in 0..source.hands.len() {
        let observer = PlayerId::from_index(player);
        let projection = baseline_team.projection(observer)?;
        for interpretation in &projection.replay.clues {
            let focus_is_live = source.hands.iter().flatten().any(|card| {
                card.id == interpretation.focus
                    && !projection
                        .replay
                        .cards
                        .invalidated_focuses
                        .contains(&card.id)
            });
            // A giver can see another owner's card even while that owner
            // still has an ambiguous old note. That note cannot reserve suits
            // the giver knows the card does not have. Hidden source cards
            // retain their uncertainty; this supplies no private face to them.
            let settled_identity = source
                .identity(interpretation.focus)
                .or_else(|| {
                    projection
                        .replay
                        .cards
                        .facts
                        .known_identity(interpretation.focus)
                })
                .or_else(|| {
                    projection
                        .inferred
                        .card(interpretation.focus)
                        .and_then(|card| card.identities.single())
                });
            let interpretation_is_still_possible = settled_identity
                .is_none_or(|identity| interpretation.play_identities.contains(identity));
            if focus_is_live
                && interpretation.focus != focus
                && giver_hand.contains(&interpretation.focus)
                && new_play_identities.len() == 1
                && settled_identity.is_some_and(|identity| new_play_identities.contains(identity))
                && !new_connection_cards.contains(&interpretation.focus)
            {
                return Some(true);
            }
            if focus_is_live
                && interpretation_is_still_possible
                && interpretation.focus != focus
                && !giver_hand.contains(&interpretation.focus)
            {
                // Once later public information settles a clue focus, only
                // that surviving identity remains a Good Touch promise. Raw
                // alternatives from the clue turn are historical branches,
                // not permanent reservations (for example, a fixed Green 4
                // must not continue reserving Yellow 4).
                let live_identities = settled_identity
                    .map_or(interpretation.play_identities, |id| {
                        IdentitySet::singleton(id)
                    });
                let reserved = live_identities.iter().filter(|identity| {
                    live_identities.len() == 1
                        || usize::from(identity.rank.number())
                            > usize::from(interpretation.stack_heights[identity.suit.index()]) + 1
                });
                for identity in reserved {
                    baseline_possible_promises.insert(identity);
                }
            }
        }
    }
    Some(
        new_play_identities
            .iter()
            .any(|identity| baseline_possible_promises.contains(identity)),
    )
}

fn has_intervening_bluff(
    source: &PlayerView,
    team: &TeamConventionSnapshot,
    target: PlayerId,
    focus: CardId,
) -> bool {
    let next = source.current_player.next_player(source.hands.len());
    target != next
        && (0..source.hands.len()).any(|player| {
            let observer = PlayerId::from_index(player);
            team.projection(observer).is_some_and(|projection| {
                projection.replay.signals.iter().any(|signal| {
                    signal.turn == source.turn
                        && signal.kind == HGroupMoveKind::Bluff
                        && signal.target == Some(next)
                        && signal.cards.last() == Some(&focus)
                })
            })
        })
}

/// Checks the deterministic continuation immediately implied by a direct Play
/// clue. Some false Prompts remain dormant until the focus is played, so a
/// snapshot taken only on the clue event cannot observe them.
fn recipient_follow_up_is_unsafe(
    source: &PlayerView,
    after_clue: &PlayerView,
    profile: HGroupProfile,
    target: PlayerId,
    focus: CardId,
) -> bool {
    let Some(identity) = source.identity(focus) else {
        return true;
    };
    let after_play = ProspectiveTransition::successful_play(after_clue, target, focus, identity);
    let Some((deductions, replay)) = PerspectiveProjector::new(&after_play, profile)
        .project(target, PerspectiveDepth::NestedRecipients)
    else {
        return true;
    };
    let inferred = infer_h_group_from_replay(&deductions, replay, profile);
    inferred.playable_now.iter().copied().any(|card| {
        sight_of(source, card).is_seen_as(|actual| !is_playable_now(&after_play, actual))
    }) || inferred.connection.is_some_and(|connection| {
        sight_of(source, connection.card).is_seen_as(|actual| {
            actual != connection.identity && !is_playable_now(&after_play, actual)
        })
    })
}

#[derive(Clone, Copy)]
struct RecipientProjectionComparison<'a> {
    source: &'a PlayerView,
    replay: &'a HGroupState,
    inferred: &'a HGroupInferences,
    baseline: &'a HGroupState,
    baseline_inferred: &'a HGroupInferences,
}

fn focus_is_known_playable(
    source: &PlayerView,
    inferred: &HGroupInferences,
    focus: CardId,
) -> bool {
    inferred.card(focus).is_some_and(|note| {
        note.identities
            .all_nonempty(|identity| is_playable_now(source, identity))
    })
}

fn recipient_projection_hazard(
    comparison: RecipientProjectionComparison<'_>,
    focus: CardId,
    expect_immediate_focus: bool,
    intervening_bluff: bool,
) -> Option<ProspectiveClueHazard> {
    let RecipientProjectionComparison {
        source,
        replay,
        inferred,
        baseline,
        baseline_inferred,
    } = comparison;
    let intervening_predecessor = has_intervening_playable_predecessor(source, replay, focus);
    let focus_known_playable = focus_is_known_playable(source, inferred, focus);
    // The action list may retain only a higher-priority transfer/Finesse.
    // A settled playable focus remains safe even when it is not first in line.
    let missing_focus = expect_immediate_focus
        && sight_of(source, focus).is_seen_as(|actual| is_playable_now(source, actual))
        && !inferred.playable_now.contains(&focus)
        && !focus_known_playable;
    let competing_connection = expect_immediate_focus
        && !focus_known_playable
        && sight_of(source, focus).is_seen_as(|actual| is_playable_now(source, actual))
        && [
            HGroupMoveKind::Prompt,
            HGroupMoveKind::Finesse,
            HGroupMoveKind::ReverseFinesse,
            HGroupMoveKind::SelfFinesse,
            HGroupMoveKind::LayeredFinesse,
            HGroupMoveKind::Bluff,
            HGroupMoveKind::DoubleBluff,
        ]
        .into_iter()
        .any(|kind| {
            replay.signals.of_kind(kind).any(|signal| {
                !baseline.signals.contains(signal) && signal.cards.iter().any(|card| *card != focus)
            })
        });
    let wrong_save = replay
        .implicit_saves
        .iter()
        .filter(|(card, identities)| {
            !baseline
                .implicit_saves
                .iter()
                .any(|(prior_card, prior_identities)| {
                    prior_card == card && prior_identities == identities
                })
        })
        .any(|(card, identities)| {
            sight_of(source, *card).is_seen_as(|actual| !identities.contains(actual))
        });
    // The recipient does not act on their provisional direct interpretation
    // before an intervening Bluff resolves. Evaluating their clue-time note as
    // an immediate move falsely rejects legal lines such as Alice's yellow
    // Bluff to Cathy through Bob's off-suit playable card.
    // https://hanabi.github.io/level-11/#the-bluff
    let wrong_play = !intervening_bluff
        && inferred
            .playable_now
            .iter()
            .copied()
            .filter(|card| {
                if !baseline_inferred.playable_now.contains(card) {
                    return true;
                }
                let after_note = inferred.card(*card);
                let before_note = baseline_inferred.card(*card);
                after_note.map(|note| note.identities) != before_note.map(|note| note.identities)
            })
            .any(|card| {
                sight_of(source, card).is_seen_as(|actual| !is_playable_now(source, actual))
            });
    let wrong_connection = !intervening_predecessor
        && inferred.connection.is_some_and(|connection| {
            sight_of(source, connection.card).is_seen_as(|actual| {
                actual != connection.identity && !is_playable_now(source, actual)
            })
        });
    if missing_focus {
        Some(ProspectiveClueHazard::RecipientMissingFocusPlay)
    } else if competing_connection {
        Some(ProspectiveClueHazard::RecipientWrongConnection)
    } else if wrong_save {
        Some(ProspectiveClueHazard::RecipientWrongSave)
    } else if wrong_play {
        Some(ProspectiveClueHazard::RecipientWrongPlay)
    } else if wrong_connection {
        Some(ProspectiveClueHazard::RecipientWrongConnection)
    } else {
        None
    }
}

fn has_intervening_playable_predecessor(
    source: &PlayerView,
    replay: &HGroupState,
    focus: CardId,
) -> bool {
    source
        .identity(focus)
        .and_then(Card::predecessor)
        .is_some_and(|predecessor| {
            let target = source
                .hands
                .iter()
                .position(|hand| hand.iter().any(|candidate| candidate.id == focus));
            target.is_some_and(|target| {
                source
                    .current_player
                    .players_after(source.hands.len())
                    .map(PlayerId::index)
                    .take_while(|player| *player != target)
                    .any(|player| {
                        replay.hands[player].iter().copied().any(|card| {
                            (replay.cards.already_playing.contains(&card)
                                || replay.cards.explicitly_clued.contains(&card))
                                && source.identity(card) == Some(predecessor)
                                && is_playable_now(source, predecessor)
                        })
                    })
            })
        })
}

fn other_player_projection_is_unsafe(
    source: &PlayerView,
    after_clue: &PlayerView,
    profile: HGroupProfile,
    target: PlayerId,
    after_team: &TeamConventionSnapshot,
) -> bool {
    let Some(giver_baseline) = prospective_baseline_projection(source, profile, source.observer)
    else {
        return true;
    };
    let giver_promptable = giver_baseline.replay.promptable();
    for player in 0..source.hands.len() {
        let observer = PlayerId::from_index(player);
        if observer == target || observer == source.observer {
            continue;
        }
        let Some(other_baseline) = prospective_baseline_projection(source, profile, observer)
        else {
            return true;
        };
        let Some(other_projection) = after_team.projection(observer) else {
            return true;
        };
        let other_after = &other_projection.inferred;
        let wrong_new_play = other_after
            .playable_now
            .iter()
            .copied()
            .filter(|card| !other_baseline.inferred.playable_now.contains(card))
            .any(|card| {
                sight_of(source, card).is_seen_as(|actual| !is_playable_now(after_clue, actual))
            });
        let wrong_new_connection = other_after.connection.is_some_and(|connection| {
            // Becoming the actor can expose an older Reverse Finesse that
            // was not actionable in the baseline snapshot. Its provenance,
            // not a changed selected-action note, decides whether this clue
            // created a duplicate connection. Actual new misplays are still
            // checked independently by `wrong_new_play` above.
            if other_projection
                .replay
                .pending_connections
                .active()
                .any(|pending| {
                    pending.actor == observer
                        && pending.cards.contains(&connection.card)
                        && pending.expected == connection.identity
                        && other_projection
                            .replay
                            .pending_connections
                            .provenance(pending.promise)
                            .is_some_and(|origin| origin.created_turn < source.turn)
                })
            {
                return false;
            }
            let height = other_projection.deductions.view().stack_heights()
                [connection.identity.suit.index()];
            let connection_is_reachable = connection.identity.connectors(height).all(|connector| {
                replay_identity_is_queued(
                    other_projection.deductions.view(),
                    &other_projection.replay,
                    connector,
                )
            });
            let duplicates_existing_promise = replay_identity_is_queued(
                other_projection.deductions.view(),
                &other_baseline.replay,
                connection.identity,
            );
            let duplicates_possible_giver_promise =
                giver_baseline.inferred.cards.iter().any(|card| {
                    card.card != connection.card
                        && giver_promptable.contains(&card.card)
                        // A layered slot can physically hold another card,
                        // but its shared obligation reserves only the promised
                        // identity. Do not turn slot-location uncertainty into
                        // additional Good Touch promises.
                        && card.promised_identity.map_or_else(
                            || card.identities.contains(connection.identity),
                            |promised| promised == connection.identity,
                        )
                });
            other_baseline
                .inferred
                .connection
                .is_none_or(|prior| prior.card != connection.card)
                && (duplicates_existing_promise
                    || duplicates_possible_giver_promise
                    || sight_of(source, connection.card).is_seen_as(|actual| {
                        (actual != connection.identity || !connection_is_reachable)
                            && !is_playable_now(after_clue, actual)
                    }))
        });
        if wrong_new_play || wrong_new_connection {
            return true;
        }
    }
    false
}

fn is_new_connection(connection: &ConnectionObligation, baseline: &HGroupState) -> bool {
    !replay_contains_connection(baseline, connection)
}

fn replay_contains_connection(replay: &HGroupState, connection: &ConnectionObligation) -> bool {
    replay.pending_connections.iter().any(|prior| {
        prior.actor == connection.actor
            && prior.cards == connection.cards
            && prior.expected == connection.expected
            && prior.focus_identity == connection.focus_identity
            && prior.kind == connection.kind
            && prior.focus == connection.focus
            && prior.step == connection.step
    })
}
