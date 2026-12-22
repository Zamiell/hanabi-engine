//! Advanced clue candidates: each legal clue that a player's own recognition
//! reads as a named convention, with the giver-side safety checks and value.
use super::{
    Action, BluffTargetKind, Card, CardId, CardSet, Clue, ClueProposal, CluePurpose, ClueSchedule,
    ClueValue, ConnectionScoreContext, GoodTouchContext, HGroupCardInference, HGroupClueKind,
    HGroupMoveKind, HGroupProfile, HGroupRuleId, HGroupState, IdentitySet, MAX_CLUE_TOKENS,
    OnceCell, PlayerId, PlayerView, Rank, SubjectiveProjections, burn_clue_score, card_is_trash,
    chop, clue_score, connection_steps_to, delayed_connection_score, finesse_position,
    five_chop_moved_card, five_pulled_card, focus, good_touch, is_convention_trash,
    is_critical_save_identity, is_eventually_useful, is_playable_at, is_playable_now,
    named_interpretation_replaces_ordinary, rule_enabled, touched_cards,
};
use crate::h_group::prospective::ProspectiveClue;

/// What each player would read if one legal clue were given.
///
/// Recognition (the history reducer run on the position after the clue) is
/// the only place a clue's convention meaning is decided. Candidate
/// generation asks it here, then adds only what recognition cannot know: the
/// giver's safety checks and the clue's value.
struct ClueReading {
    compiled: Option<crate::h_group::prospective::CompiledProspectiveClue>,
    /// Each reader's signal kinds, read from their projection on first use.
    kinds: Vec<OnceCell<Vec<HGroupMoveKind>>>,
}

impl ClueReading {
    fn new(
        view: &PlayerView,
        profile: HGroupProfile,
        target: PlayerId,
        clue: Clue,
        touched: &[CardId],
    ) -> Self {
        Self {
            compiled: crate::h_group::prospective::ProspectiveClue::new(
                view, profile, target, clue, touched,
            )
            .compile(),
            kinds: (0..view.hands.len()).map(|_| OnceCell::new()).collect(),
        }
    }

    /// The full prospective analysis, for checks beyond a signal's kind.
    const fn compiled(&self) -> Option<&crate::h_group::prospective::CompiledProspectiveClue> {
        self.compiled.as_ref()
    }

    /// True when `reader` records a signal of `kind` for this clue.
    fn reads(&self, reader: PlayerId, kind: HGroupMoveKind) -> bool {
        self.kinds(reader).contains(&kind)
    }

    /// Every signal `reader` records for this clue.
    fn kinds(&self, reader: PlayerId) -> &[HGroupMoveKind] {
        self.kinds[reader.index()].get_or_init(|| {
            self.compiled
                .as_ref()
                .and_then(|compiled| compiled.signal_kinds(reader))
                .unwrap_or_default()
        })
    }

    /// Every signal any player records for this clue, without repeats.
    fn team_kinds(&self, view: &PlayerView) -> Vec<HGroupMoveKind> {
        let mut kinds = Vec::new();
        for player in 0..view.hands.len() {
            let reader = PlayerId::from_index(player);
            for kind in self.kinds(reader) {
                if !kinds.contains(kind) {
                    kinds.push(*kind);
                }
            }
        }
        kinds
    }

    /// The giver's own Tempo Clue reading of this clue.
    fn tempo(&self, view: &PlayerView) -> Option<crate::h_group::facts::TempoRecord> {
        self.compiled
            .as_ref()?
            .projection(view.current_player)?
            .replay
            .cards
            .facts
            .tempo_reading(view.turn)
    }

    /// True when any player records a signal of `kind` for this clue.
    fn anyone_reads(&self, view: &PlayerView, kind: HGroupMoveKind) -> bool {
        (0..view.hands.len()).any(|player| self.reads(PlayerId::from_index(player), kind))
    }
}

#[expect(clippy::too_many_lines)]
pub(super) fn advanced_clue_candidates(
    view: &PlayerView,
    replay: &HGroupState,
    gotten: &CardSet,
    giver_has_playable_now: bool,
    convention_cards: &[HGroupCardInference],
    profile: HGroupProfile,
    subjective: &SubjectiveProjections<'_>,
) -> Vec<ClueProposal> {
    if view.clue_tokens == 0 {
        return Vec::new();
    }
    let actor_locked = replay.hands[view.observer.index()]
        .iter()
        .all(|card| gotten.contains(card) || replay.cards.chop_moved.contains(card));
    let secured_finish = crate::h_group::decision::secured_finish_without_discard(view, replay);
    let endgame_stalling = view.deck_size <= view.hands.len() || secured_finish;
    // Severity 2: a Double Discard situation permits the same stalls.
    let double_discard = crate::h_group::hand::double_discard_identity(
        view,
        chop(&replay.hands[view.observer.index()], gotten),
    )
    .is_some();
    let stalling = replay.early_game
        || double_discard
        || actor_locked
        || view.clue_tokens == MAX_CLUE_TOKENS
        || endgame_stalling;
    let promptable = replay.promptable();
    let previously_fixed = replay.cards.facts.fixed_cards();
    let mut candidates = Vec::new();
    for action in view.legal_actions() {
        let Action::Clue { target, clue } = action else {
            continue;
        };
        let hand = &view.hands[target.index()];
        let layout = &replay.hands[target.index()];
        let touched = touched_cards(view, target, clue);
        if touched.is_empty() {
            continue;
        }
        let reading = ClueReading::new(view, profile, target, clue, &touched);
        let newly_touched = touched
            .iter()
            .copied()
            .filter(|card| !gotten.contains(card) && !replay.cards.chop_moved.contains(card))
            .collect::<Vec<_>>();
        let newly_informed = touched
            .iter()
            .copied()
            .filter(|card| !promptable.contains(card))
            .collect::<Vec<_>>();
        let only_confirms_existing_connections =
            only_confirms_existing_connections(replay, target, clue, &touched);
        if only_confirms_existing_connections {
            // Every touched card already has the same identity promise, and
            // at least one is the active connection step. Naming that due
            // card directly neither creates a play nor repairs a
            // contradiction, so the clue cannot acquire a second life as
            // Out-of-Order Play, Tempo, or another advanced label. A clue
            // that touches only a later layer is different: it can be a
            // continuation that tells the recipient to demonstrate the
            // active connector now.
            // Source: https://hanabi.github.io/level-1/#minimum-clue-value-principle
            continue;
        }
        let identities = touched
            .iter()
            .filter_map(|card| view.identity(*card))
            .collect::<Vec<_>>();
        let playable = touched
            .iter()
            .filter(|card| !previously_fixed.contains(card))
            .filter(|card| {
                crate::h_group::identity::sight_of(view, **card)
                    .is_seen_as(|identity| is_playable_now(view, identity))
            })
            .count();
        let off_chop_five = clue == Clue::Rank(Rank::Five)
            && identities
                .iter()
                .any(|identity| identity.rank == Rank::Five)
            && chop(layout, gotten).is_none_or(|card| !touched.contains(&card));
        let five_chop_moved = (rule_enabled(profile, HGroupRuleId::ChopMoves)
            && clue == Clue::Rank(Rank::Five))
        .then(|| five_chop_moved_card(layout, &touched, gotten))
        .flatten();
        // The classification below asks for the readings it reaches.
        let five_chop_move = || {
            five_chop_moved.is_some()
                && !stalling
                && reading.anyone_reads(view, HGroupMoveKind::FiveChopMove)
        };
        let five_chop_move_has_value = five_chop_moved
            .and_then(|moved| view.identity(moved).map(|identity| (moved, identity)))
            .is_some_and(|(moved, identity)| {
                is_eventually_useful(view, identity)
                    && !view.hands.iter().flatten().any(|card| {
                        card.id != moved
                            && promptable.contains(&card.id)
                            && (card.identity == Some(identity)
                                || convention_cards.iter().any(|note| {
                                    note.card == card.id && note.identities.contains(identity)
                                }))
                    })
            });
        let five_pulled = off_chop_five
            .then(|| five_pulled_card(layout, &touched, gotten))
            .flatten();
        // Recognition decides which 5 technique an off-chop 5 clue is; the
        // generator only nominates the clue and scores it.
        // https://hanabi.github.io/level-19/
        let five_tech_kind = || {
            five_pulled?;
            [
                HGroupMoveKind::FiveNumberDischarge,
                HGroupMoveKind::FivePull,
                HGroupMoveKind::FiveNumberEjection,
            ]
            .into_iter()
            .find(|kind| reading.anyone_reads(view, *kind))
        };
        let clue_focus = focus(layout, &touched, chop(layout, gotten), gotten);
        let recipient_known_playable =
            subjective
                .convention_cards(target)
                .map_or_else(CardSet::default, |cards| {
                    cards
                        .iter()
                        .filter(|card| {
                            !card.identities.is_empty()
                                && card
                                    .identities
                                    .iter()
                                    .all(|identity| is_playable_now(view, identity))
                        })
                        .map(|card| card.card)
                        .collect()
                });
        let mut recipient_playing = subjective.playable(target).map_or_else(
            || replay.cards.already_playing.materialized().clone(),
            |cards| cards.iter().copied().collect::<CardSet>(),
        );
        recipient_playing.extend(replay.clues.iter().filter_map(|prior| {
            (prior.target == target
                && matches!(
                    prior.kind,
                    HGroupClueKind::Play | HGroupClueKind::PlayOrSave
                )
                && prior.focus_identities.len() == 1
                && layout.contains(&prior.focus))
            .then_some(prior.focus)
        }));
        // A first clue on a Chop-Moved card is a normal Play Clue, not
        // Tempo. Protection alone does not establish a future play.
        // https://hanabi.github.io/level-6/#chop-moves--tempo-clues
        let tempo = newly_informed.is_empty()
            && touched.iter().any(|card| {
                !previously_fixed.contains(card)
                    && !recipient_playing.contains(card)
                    && !recipient_known_playable.contains(card)
                    && !replay.cards.forced_playable.contains(card)
                    && !replay.pending_connections.iter().any(|connection| {
                        connection.actor == target && connection.cards.contains(card)
                    })
                    && crate::h_group::identity::sight_of(view, *card)
                        .is_seen_as(|identity| is_playable_now(view, identity))
            });
        // Cheap pre-filter only; recognition decides whether this is a Tempo
        // Clue and what it means.
        let tempo_reading = (rule_enabled(profile, HGroupRuleId::TempoCluesAndClarity) && tempo)
            .then(|| reading.tempo(view))
            .flatten();
        let fills_in = touched.iter().copied().any(|card| {
            hand.iter()
                .find(|candidate| candidate.id == card)
                .is_some_and(|card| !card.clues.has_positive_clue(clue))
        });
        let false_two_save_on_five =
            false_two_save_on_five(view, replay, gotten, target, clue, &touched);
        if false_two_save_on_five {
            // A repeated 5 transfers the identity of a previously lost saved
            // 2 onto the recipient's chop. The giver sees that chop and must
            // not use the clue as a generic stall when the promise is false.
            continue;
        }
        let ejection_actor = view.current_player.next_player(view.hands.len());
        let unresolved_same_clue_connector = target == ejection_actor
            && clue_focus
                .and_then(|focus| view.identity(focus).map(|identity| (focus, identity)))
                .is_some_and(|(focus, identity)| {
                    let height = view.play_stacks[identity.suit.index()].len();
                    usize::from(identity.rank.number()) > height + 1
                        && touched.iter().copied().any(|card| {
                            card != focus
                                && !promptable.contains(&card)
                                && crate::h_group::identity::sight_of(view, card).is_seen_as(
                                    |connector| {
                                        connector.suit == identity.suit
                                            && usize::from(connector.rank.number()) > height
                                            && connector.rank.number() < identity.rank.number()
                                    },
                                )
                        })
                });
        if unresolved_same_clue_connector {
            // A connector introduced by this clue is not Promptable yet. If
            // the recipient acts next, nobody can give the Out-of-Order Fix
            // needed to distinguish it from the delayed focus.
            continue;
        }
        let no_information_one_fix = clue == Clue::Rank(Rank::One)
            && newly_touched.is_empty()
            && !fills_in
            && touched
                .iter()
                .all(|card| replay.cards.explicitly_clued.contains(card));
        if no_information_one_fix
            && clue_focus
                .and_then(|focus| view.identity(focus))
                .is_some_and(|identity| !card_is_trash(view, identity))
        {
            // Re-cluing remaining 1s tells the recipient to skip the next
            // one as a no-information Fix. The giver can see that card and
            // must not send this signal when it is still useful.
            continue;
        }
        let fix = || {
            newly_touched.is_empty()
                && touched
                    .iter()
                    .all(|card| replay.cards.explicitly_clued.contains(card))
                // Recognition names a Fix.
                && reading.anyone_reads(view, HGroupMoveKind::FixClue)
        };
        // The reactor, not the giver, counts their own assigned blind steps.
        // Use the same owner projection as execution rather than counting
        // missing ranks across the team a second time here.
        // https://hanabi.github.io/level-16/#the-5-color-ejection-5ce
        let five_ejection = matches!(clue, Clue::Suit(_))
            && reading.reads(ejection_actor, HGroupMoveKind::FiveColorEjection);
        let ejection_playable = finesse_position(
            &view.hands[ejection_actor.index()],
            &replay.cards.explicitly_clued,
            1,
        )
        .and_then(|card| card.identity)
        .is_some_and(|identity| is_playable_now(view, identity));
        if rule_enabled(profile, HGroupRuleId::EjectionsAndDischarges)
            && five_ejection
            && !ejection_playable
        {
            // The clue still means Ejection to its recipient even when the
            // intended second-position blind play would strike. It cannot be
            // rescued by classifying the same clue as an 8 Clue Save or Stall.
            continue;
        }
        // Touching multiple *known* trash cards is not an Unknown Trash
        // Discharge. Its blind response must be established by the reactor's
        // interpretation, not invented by candidate admission from touch count.
        // https://hanabi.github.io/level-16/#the-unknown-trash-discharge-1-for-1-form-utd
        let unknown_discharge = reading
            .reads(ejection_actor, HGroupMoveKind::UnknownTrashDischarge)
            || reading.reads(ejection_actor, HGroupMoveKind::UnknownDupeDischarge);
        let all_touched_trash = identities.len() == touched.len()
            && identities
                .iter()
                .all(|identity| card_is_trash(view, *identity));
        let trash_ignition = !newly_touched.is_empty()
            && all_touched_trash
            && view.deck_size <= view.hands.len()
            && layout
                .iter()
                .copied()
                .find(|card| !gotten.contains(card) && !touched.contains(card))
                .is_none_or(|card| {
                    crate::h_group::identity::sight_of(view, card).is_seen_as(|identity| {
                        card_is_trash(view, identity) || is_playable_now(view, identity)
                    })
                });
        let double_ignition_available = view
            .current_player
            .players_after(view.hands.len())
            .filter_map(|player| {
                finesse_position(&view.hands[player.index()], gotten, 0)
                    .and_then(|card| card.identity)
                    .filter(|identity| is_playable_now(view, *identity))
            })
            .count()
            >= 2;
        let unnecessary_ignition = rule_enabled(profile, HGroupRuleId::UnnecessaryMoves)
            && !identities.is_empty()
            && identities
                .iter()
                .all(|identity| !is_eventually_useful(view, *identity))
            && reading.reads(view.observer, HGroupMoveKind::UnnecessaryIgnition);
        if unnecessary_ignition
            && reading
                .compiled()
                .is_some_and(|compiled| compiled.unnecessary_ignition_duplicates_play(view))
        {
            // Recognition still describes what an illegal clue would promise.
            // Admission must not use a forced duplicate as the efficiency
            // benchmark against which safe clues are penalized.
            continue;
        }
        let discharge_playable = finesse_position(
            &view.hands[ejection_actor.index()],
            &replay.cards.explicitly_clued,
            2,
        )
        .and_then(|card| card.identity)
        .is_some_and(|identity| is_playable_now(view, identity));
        if rule_enabled(profile, HGroupRuleId::EjectionsAndDischarges)
            && unknown_discharge
            && !discharge_playable
            && !unnecessary_ignition
            && !(rule_enabled(profile, HGroupRuleId::Ignition)
                && trash_ignition
                && double_ignition_available)
        {
            // A Discharge is a promise that the next player's Third Finesse
            // Position will play. The clue giver can see that card and must
            // not create a forced misplay.
            continue;
        }
        let has_elimination_notes = replay.cards.facts.identity_claims().iter().any(|claim| {
            claim.source == HGroupMoveKind::Elimination && claim.target == Some(target)
        });
        let safe_generic_play = generic_play_is_safe(
            view,
            replay,
            convention_cards,
            profile,
            target,
            clue,
            &touched,
            clue_focus,
        );
        let elimination = has_elimination_notes
            && touched.len() == 1
            && replay.cards.explicitly_clued.contains(&touched[0])
            && fills_in
            && !replay
                .pending_connections
                .iter()
                .any(|connection| connection.focus == touched[0])
            && safe_generic_play;
        let delayed = identities.iter().find(|identity| {
            usize::from(identity.rank.number()) > view.play_stacks[identity.suit.index()].len() + 1
        });
        let respects_good_touch = good_touch(GoodTouchContext {
            view,
            newly_touched: &newly_informed,
            clue: None,
            explicitly_clued: &promptable,
            fixed_cards: previously_fixed,
            convention_cards,
        });
        let out_of_order = out_of_order_shape(
            view,
            replay,
            gotten,
            target,
            clue,
            &touched,
            clue_focus,
            safe_generic_play && respects_good_touch,
        );
        // The giver sees the card the next player would blind-play, so the
        // giver's own reading says whether the clue is a Bluff and which.
        let bluff_kind = {
            let giver = view.current_player;
            if reading.reads(giver, HGroupMoveKind::ThreeBluff) {
                Some(BluffTargetKind::Three)
            } else if reading.reads(giver, HGroupMoveKind::Bluff) {
                Some(BluffTargetKind::Ordinary)
            } else {
                None
            }
        };
        let distinct_touched_identities = identities.iter().copied().collect::<IdentitySet>();
        let every_touched_card_is_playable = identities.len() == touched.len()
            && playable == identities.len()
            && distinct_touched_identities.len() == identities.len();
        // The Charmed player's reading names a 4 Charm; the giver adds only
        // that their Fourth Finesse Position card really plays.
        // <https://hanabi.github.io/level-23/#the-4-charm>
        let charm = || {
            let actor = view.current_player.next_player(view.hands.len());
            rule_enabled(profile, HGroupRuleId::Charms)
                && reading.reads(actor, HGroupMoveKind::Charm)
                && finesse_position(&view.hands[actor.index()], gotten, 3)
                    .and_then(|card| card.identity)
                    .is_some_and(|identity| is_playable_now(view, identity))
        };
        // Recognition decides whether this is an 8 Clue Save; the generator
        // keeps no test of its own.
        // <https://hanabi.github.io/level-9/#the-8-clue-save-8cs>
        let eight_clue_save = || reading.anyone_reads(view, HGroupMoveKind::EightClueSave);
        let trash_chop_move = || {
            rule_enabled(profile, HGroupRuleId::ChopMoves)
                && reading.reads(target, HGroupMoveKind::TrashChopMove)
        };
        let max_signal = named_extra_signal(view, profile, &reading, target);

        if max_signal == Some(HGroupMoveKind::TrashPushDischarge) {
            // Recognition from the blind player's perspective is not proof
            // that the giver can safely discharge that card. In a forecast,
            // the root observer's hidden hand must stay hidden to planning;
            // a receiver's hypothetical y3 cannot supply its own evidence.
            // https://hanabi.github.io/extras/discharges/#the-trash-push-discharge-tpd
            let actor = view.observer.next_player(view.hands.len());
            let safe = reading
                .compiled()
                .and_then(|compiled| compiled.projection(actor))
                .is_some_and(|projection| {
                    projection.replay.signals.iter().any(|signal| {
                        signal.turn == view.turn
                            && signal.kind == HGroupMoveKind::TrashPushDischarge
                            && signal.target == Some(actor)
                            && signal
                                .cards
                                .first()
                                .and_then(|card| view.identity(*card))
                                .is_some_and(|identity| is_playable_now(view, identity))
                    })
                });
            if !safe {
                continue;
            }
        }

        if max_signal == Some(HGroupMoveKind::LieComponentFinesse)
            && clue_focus
                .and_then(|focus| view.identity(focus))
                .is_none_or(|identity| !is_eventually_useful(view, identity))
        {
            // Recipient-side uncertainty cannot make a lie-component line
            // legal when the giver can see that its promised focus is already
            // trash. Reject the whole clue rather than falling through to a
            // lower-precedence advanced meaning.
            // Source: https://hanabi.github.io/extras/special-finesses/#finesses-with-a-lie-component
            continue;
        }

        let all_previously_touched = newly_touched.is_empty();
        // The shape tests below only nominate; a Double Ignition is one only
        // when a player reads it.
        let replay_ignition = || {
            all_previously_touched
                && every_touched_card_is_playable
                && !stalling
                && reading.anyone_reads(view, HGroupMoveKind::ReplayDoubleIgnition)
        };
        let poke_ignition = || {
            all_previously_touched
                && all_touched_trash
                && !stalling
                && reading.anyone_reads(view, HGroupMoveKind::PokeDoubleIgnition)
        };
        let distribution = || {
            rule_enabled(profile, HGroupRuleId::EndGame)
                && view.deck_size <= view.hands.len()
                && reading.reads(view.observer, HGroupMoveKind::DistributionClue)
        };
        let double_bluff = double_bluff_is_safe(view, replay, profile, &reading);
        // A Chop Move Ignition is read by the giver's next player, who sees
        // that the Chop Moved card was playable and could have been Play
        // Clued directly. It replaces the apparent Bluff on that player.
        // It promises that player an immediate blind-play, so (as in its
        // recognizer) it has no value when they already owe a play.
        // Source: https://hanabi.github.io/level-21/#the-chop-move-ignition-cmi-with-1-card-chop-moved
        let ignited = view.current_player.next_player(view.hands.len());
        let ignited_is_occupied = replay.has_due_play(ignited);
        let chop_move_ignition = !ignited_is_occupied
            && rule_enabled(profile, HGroupRuleId::Ignition)
            && reading.reads(ignited, HGroupMoveKind::ChopMoveIgnition);
        let classification = if double_bluff {
            Some((HGroupMoveKind::DoubleBluff, 336))
        } else if chop_move_ignition {
            Some((HGroupMoveKind::ChopMoveIgnition, 360))
        } else if unnecessary_ignition {
            Some((HGroupMoveKind::UnnecessaryIgnition, 360))
        } else if rule_enabled(profile, HGroupRuleId::Ignition)
            && (replay_ignition()
                || poke_ignition()
                || (trash_ignition
                    && reading.anyone_reads(view, HGroupMoveKind::TrashDoubleIgnition)))
            && double_ignition_available
        {
            Some((
                if replay_ignition() {
                    HGroupMoveKind::ReplayDoubleIgnition
                } else if poke_ignition() {
                    HGroupMoveKind::PokeDoubleIgnition
                } else {
                    HGroupMoveKind::TrashDoubleIgnition
                },
                360,
            ))
        } else if distribution() {
            Some((HGroupMoveKind::DistributionClue, 350))
        } else if max_signal == Some(HGroupMoveKind::JustInTimeFix) {
            Some((HGroupMoveKind::JustInTimeFix, 500))
        } else if max_signal == Some(HGroupMoveKind::FakeSave) {
            Some((HGroupMoveKind::FakeSave, 450))
        } else if max_signal == Some(HGroupMoveKind::LieComponentFinesse) {
            // This line is intentionally below every equally efficient
            // truthful Finesse. Whole-line action coverage can still make it
            // beat an unrelated one-for-one play.
            // Source: https://hanabi.github.io/extras/special-finesses/#finesses-with-a-lie-component
            Some((HGroupMoveKind::LieComponentFinesse, 300))
        } else if rule_enabled(profile, HGroupRuleId::BasicStrategy) && fix() {
            Some((HGroupMoveKind::FixClue, 500))
        } else if rule_enabled(profile, HGroupRuleId::EjectionsAndDischarges) && five_ejection {
            Some((HGroupMoveKind::Ejection, clue_score::EJECTION))
        } else if rule_enabled(profile, HGroupRuleId::EjectionsAndDischarges) && unknown_discharge {
            Some((HGroupMoveKind::Discharge, 285))
        } else if rule_enabled(profile, HGroupRuleId::Elimination) && elimination {
            Some((HGroupMoveKind::Elimination, 230))
        } else if rule_enabled(profile, HGroupRuleId::OutOfOrderPlay)
            && out_of_order
            && reading.anyone_reads(view, HGroupMoveKind::OccupiedPlay)
        {
            // The structural shape is not enough: an Out-of-Order Play Clue
            // must add a physical clue fact to the wrongly focused card. A
            // literal repeat creates no new play or protection and therefore
            // fails Minimum Clue Value. Keep this as an explicit terminal
            // classification so the same clue cannot fall through to a
            // lower-precedence advanced label.
            // Sources:
            // - https://hanabi.github.io/level-1/#minimum-clue-value-principle
            // - https://hanabi.github.io/level-20/#the-out-of-order-play-clue-triple-o--ooo
            fills_in.then_some((HGroupMoveKind::OccupiedPlay, 220))
        } else if let Some(kind) = max_signal {
            let score = named_extra_score(kind);
            Some((kind, score))
        } else if let Some(reading) = tempo_reading {
            // The giver's own recognition decides valuable, Stall or Chop
            // Move; this branch only names it. It precedes Trash Chop Move:
            // Level 6 gives a clue with both appearances the Tempo meaning.
            // - https://hanabi.github.io/level-6/#the-valuable-tempo-clue
            // - https://hanabi.github.io/level-6/#the-tempo-clue-stall-a-non-valuable-tempo-clue
            // - https://hanabi.github.io/level-6/#the-tempo-clue-chop-move-tccm
            Some(match reading.reading {
                crate::h_group::facts::TempoReading::Valuable => (HGroupMoveKind::TempoClue, 205),
                crate::h_group::facts::TempoReading::Stall => (HGroupMoveKind::TempoClue, 90),
                crate::h_group::facts::TempoReading::ChopMove { .. } => {
                    (HGroupMoveKind::TempoClueChopMove, 180)
                }
            })
        } else if trash_chop_move()
            && !trash_chop_move_saves_a_needed_card(
                view,
                layout,
                &touched,
                gotten,
                convention_cards,
            )
        {
            // A TCM that pseudo-saves nothing has no Minimum Clue Value
            // (user ruling, p4v0s415 reviewed branch #32).
            None
        } else if trash_chop_move() {
            // https://hanabi.github.io/level-4/#the-trash-chop-move-tcm
            // A TCM both protects the cards to the right of its trash focus
            // and gives the recipient a demonstrated safe discard. Spending
            // the token is urgent when it moves a still-useful chop, but not
            // when the nominal chop has already become trash.
            Some((
                HGroupMoveKind::TrashChopMove,
                trash_chop_move_score(view, replay, gotten, convention_cards, target),
            ))
        } else if five_chop_move() {
            // A Chop Move on an identity already secured elsewhere protects
            // only convention trash and has no Minimum Clue Value. Do not let
            // the same physical clue fall through to 5 Pull or Play meaning.
            five_chop_move_has_value.then_some((HGroupMoveKind::FiveChopMove, 210))
        } else if let Some(kind) = rule_enabled(profile, HGroupRuleId::FiveTech)
            .then(five_tech_kind)
            .flatten()
        {
            Some((kind, 150))
        } else if rule_enabled(profile, HGroupRuleId::Extras)
            && respects_good_touch
            && !newly_touched.is_empty()
            && touched.len() > newly_touched.len()
            && delayed.is_none()
            && reading.anyone_reads(view, HGroupMoveKind::Extra)
        {
            Some((HGroupMoveKind::Extra, clue_score::EXTRA))
        } else if off_chop_five
            && stalling
            && playable == 0
            && !newly_touched.is_empty()
            && reading.anyone_reads(view, HGroupMoveKind::FiveStall)
        {
            Some((HGroupMoveKind::FiveStall, 80))
        } else if charm() {
            // A 4 Charm is still a Play Clue on the focused 4, while also
            // producing the next player's Fourth-Finesse-Position play.
            // Value it like an ordinary Play Clue; its named two-action line
            // supplies the efficiency comparison.
            // Source: https://hanabi.github.io/level-23/#the-4-charm
            Some((HGroupMoveKind::Charm, 400))
        } else if eight_clue_save() {
            Some((HGroupMoveKind::EightClueSave, 50))
        } else if rule_enabled(profile, HGroupRuleId::Stalling)
            && newly_touched.is_empty()
            && (actor_locked
                || double_discard
                || view.clue_tokens == MAX_CLUE_TOKENS
                || endgame_stalling)
        {
            if reading.anyone_reads(view, HGroupMoveKind::FillInClue)
                && crate::h_group::prospective::ProspectiveClue::new(
                    view, profile, target, clue, &touched,
                )
                .fill_in_narrows_superposition()
            {
                Some((HGroupMoveKind::FillInClue, 40))
            } else {
                // Level 8 recommends re-cluing already playable cards when
                // Burning. This is clearer than re-cluing a delayed promise.
                // https://hanabi.github.io/level-8/#burning-end-game-stalling
                Some((
                    HGroupMoveKind::Burn,
                    burn_clue_score(view, target, clue, playable > 0),
                ))
            }
        } else {
            None
        };
        let mut classifications = Vec::new();
        if !chop_move_ignition
            && bluff_kind.is_some_and(|kind| {
                rule_enabled(profile, HGroupRuleId::Bluffs)
                    && (kind == BluffTargetKind::Ordinary
                        || rule_enabled(profile, HGroupRuleId::IntermediateBluffs))
            })
        {
            classifications.push((
                HGroupMoveKind::Bluff,
                clue_score::BLUFF
                    + 2 * u16::try_from(newly_touched.len().saturating_add(1)).unwrap_or(u16::MAX),
            ));
        }
        classifications.extend(classification);
        let inputs = AdvancedProposalInputs {
            view,
            replay,
            gotten,
            profile,
            reading: &reading,
            target,
            clue,
            action,
            touched: &touched,
            newly_touched: &newly_touched,
            clue_focus,
            max_signal,
            giver_has_playable_now,
            safe_generic_play,
            playable,
            five_pulled,
            subjective,
        };
        candidates.extend(
            classifications
                .into_iter()
                .filter_map(|(kind, score)| advanced_proposal(&inputs, kind, score)),
        );
    }
    candidates
}

/// Every touched card already carries this clue's identity promise, and at
/// least one is the active connection step.
fn only_confirms_existing_connections(
    replay: &HGroupState,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> bool {
    !touched.is_empty()
        && touched.iter().all(|card| {
            replay.pending_connections.iter().any(|connection| {
                connection.actor == target
                    && connection.cards.contains(card)
                    && clue.matches(connection.expected)
            })
        })
        && touched.iter().any(|card| {
            replay.pending_connections.active().any(|connection| {
                connection.actor == target
                    && connection.cards.contains(card)
                    && clue.matches(connection.expected)
            })
        })
}

/// A repeated 5 clue would move a previously lost 2 Save's identity onto a
/// chop the giver can see is something else.
fn false_two_save_on_five(
    view: &PlayerView,
    replay: &HGroupState,
    gotten: &CardSet,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> bool {
    let layout = &replay.hands[target.index()];
    clue == Clue::Rank(Rank::Five)
        && touched
            .iter()
            .all(|card| replay.cards.explicitly_clued.contains(card))
        && chop(layout, gotten).is_some_and(|target_chop| {
            let saved_twos = replay.clues.iter().rev().find_map(|interpretation| {
                let twos = interpretation
                    .save_identities
                    .iter()
                    .filter(|identity| {
                        identity.rank == Rank::Two && is_eventually_useful(view, *identity)
                    })
                    .collect::<IdentitySet>();
                (!twos.is_empty() && !layout.contains(&interpretation.focus)).then_some(twos)
            });
            saved_twos.is_some_and(|twos| {
                crate::h_group::identity::sight_of(view, target_chop)
                    .may_be(|actual| !twos.contains(actual))
            })
        })
}

/// The clue has the shape of an Out-of-Order Play Clue: a delayed focus
/// whose same-suit connector is touched by the same clue, with a Fix still
/// available.
/// <https://hanabi.github.io/level-20/#the-out-of-order-play-clue-triple-o--ooo>
#[expect(clippy::too_many_arguments)]
fn out_of_order_shape(
    view: &PlayerView,
    replay: &HGroupState,
    gotten: &CardSet,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
    clue_focus: Option<CardId>,
    safe_and_good_touch: bool,
) -> bool {
    let hand = &view.hands[target.index()];
    clue_focus
        .and_then(|focus| view.identity(focus).map(|identity| (focus, identity)))
        .is_some_and(|(focus, identity)| {
            let height = view.play_stacks[identity.suit.index()].len();
            let fix_is_available = hand
                .iter()
                .find(|card| card.id == focus)
                .is_some_and(|card| {
                    let mut prospective = card.clues;
                    prospective.add_positive_clue(clue);
                    !prospective.has_positive_clue(Clue::Suit(identity.suit))
                        || !prospective.has_positive_clue(Clue::Rank(identity.rank))
                });
            safe_and_good_touch
                && fix_is_available
                && target != view.current_player.next_player(view.hands.len())
                && usize::from(identity.rank.number()) > height + 1
                && touched.iter().copied().any(|card| {
                    card != focus
                        && crate::h_group::identity::sight_of(view, card).is_seen_as(|candidate| {
                            candidate.suit == identity.suit
                                && candidate.rank.number() > u8::try_from(height).unwrap_or(0)
                                && candidate.rank.number() < identity.rank.number()
                        })
                })
                && out_of_order_connections_accounted(
                    view,
                    target,
                    focus,
                    identity,
                    touched,
                    gotten,
                    &replay.cards.already_playing,
                )
        })
}

/// The Extras convention some player reads into this clue, if any. A
/// Just-in-Time Fix or lie-component Finesse must be the recipient's own
/// reading, and a Discharge does not replace a Play Clue the recipient reads.
fn named_extra_signal(
    view: &PlayerView,
    profile: HGroupProfile,
    reading: &ClueReading,
    target: PlayerId,
) -> Option<HGroupMoveKind> {
    rule_enabled(profile, HGroupRuleId::Extras)
        .then(|| {
            let recipient_signals = reading.kinds(target);
            reading.team_kinds(view).into_iter().find(|kind| {
                matches!(
                    kind,
                    HGroupMoveKind::JustInTimeFix
                        | HGroupMoveKind::FakeSave
                        | HGroupMoveKind::SelfColorBluff
                        | HGroupMoveKind::SelfColorDoubleBluff
                        | HGroupMoveKind::UnknownTrashCharm
                        | HGroupMoveKind::JunkCharm
                        | HGroupMoveKind::TrashPull
                        | HGroupMoveKind::OutOfPositionEjection
                        | HGroupMoveKind::OutOfPositionDischarge
                        | HGroupMoveKind::StackedEjection
                        | HGroupMoveKind::StackedDischarge
                        | HGroupMoveKind::TrashPushDischarge
                        | HGroupMoveKind::TrashPushEjection
                        | HGroupMoveKind::BadChopMoveEjection
                        | HGroupMoveKind::BadTrashFinesseEjection
                        | HGroupMoveKind::TrashFinessePushEjection
                        | HGroupMoveKind::RankChoiceEjection
                        | HGroupMoveKind::LieComponentFinesse
                        | HGroupMoveKind::TrashEjection
                        | HGroupMoveKind::ReplayEjection
                        | HGroupMoveKind::PokeEjection
                ) && (!matches!(
                    kind,
                    HGroupMoveKind::JustInTimeFix | HGroupMoveKind::LieComponentFinesse
                ) || recipient_signals.contains(kind))
                    && !(recipient_signals.contains(&HGroupMoveKind::PlayClue)
                        && matches!(
                            kind,
                            HGroupMoveKind::OutOfPositionDischarge
                                | HGroupMoveKind::StackedDischarge
                        ))
            })
        })
        .flatten()
}

/// The next player reads a Double Bluff, and both immediate blind plays work
/// from the cards the giver sees.
/// <https://hanabi.github.io/level-15/#the-double-bluff>
fn double_bluff_is_safe(
    view: &PlayerView,
    replay: &HGroupState,
    profile: HGroupProfile,
    reading: &ClueReading,
) -> bool {
    rule_enabled(profile, HGroupRuleId::DoubleBluffs)
        && reading.compiled().is_some_and(|_| {
            // Receiver recognition alone is not giver-side safety:
            // the first reactor cannot see their own finesse card.
            // Both immediate blind plays must work in the giver's
            // view, not merely be imaginable by the receiver.
            // https://hanabi.github.io/level-15/#the-double-bluff
            let first = view.current_player.next_player(view.hands.len());
            let second = first.next_player(view.hands.len());
            let mut heights = view.stack_heights();
            [first, second].into_iter().all(|player| {
                let Some(identity) = finesse_position(
                    &view.hands[player.index()],
                    &replay.cards.explicitly_clued,
                    0,
                )
                .and_then(|card| card.identity) else {
                    return false;
                };
                if !is_playable_at(heights, identity) {
                    return false;
                }
                heights[identity.suit.index()] = identity.rank.number();
                true
            }) && reading.reads(first, HGroupMoveKind::DoubleBluff)
        })
}

/// Base value of an Extras convention: Self Color Bluffs like a Bluff,
/// blind-play conventions like an Ejection, the rest like an Extra.
const fn named_extra_score(kind: HGroupMoveKind) -> u16 {
    if matches!(
        kind,
        HGroupMoveKind::SelfColorBluff | HGroupMoveKind::SelfColorDoubleBluff
    ) {
        clue_score::BLUFF
    } else if matches!(
        kind,
        HGroupMoveKind::OutOfPositionEjection
            | HGroupMoveKind::OutOfPositionDischarge
            | HGroupMoveKind::StackedEjection
            | HGroupMoveKind::StackedDischarge
            | HGroupMoveKind::UnknownTrashCharm
            | HGroupMoveKind::JunkCharm
            | HGroupMoveKind::TrashPushDischarge
            | HGroupMoveKind::TrashPushEjection
            | HGroupMoveKind::BadChopMoveEjection
            | HGroupMoveKind::BadTrashFinesseEjection
            | HGroupMoveKind::TrashFinessePushEjection
            | HGroupMoveKind::RankChoiceEjection
            | HGroupMoveKind::TrashEjection
            | HGroupMoveKind::ReplayEjection
            | HGroupMoveKind::PokeEjection
    ) {
        clue_score::EJECTION
    } else {
        clue_score::EXTRA
    }
}

/// A Trash Chop Move is urgent when it moves a still-useful chop, the giver
/// has no known trash of their own to discard instead, and the recipient
/// acts soon.
/// <https://hanabi.github.io/level-4/#the-trash-chop-move-tcm>
fn trash_chop_move_score(
    view: &PlayerView,
    replay: &HGroupState,
    gotten: &CardSet,
    convention_cards: &[HGroupCardInference],
    target: PlayerId,
) -> u16 {
    let layout = &replay.hands[target.index()];
    let protects_useful_chop = chop(layout, gotten)
        .and_then(|card| view.identity(card))
        .is_some_and(|identity| is_eventually_useful(view, identity));
    let clued_or_promised = replay.promptable();
    let actor_has_known_trash = replay.hands[view.observer.index()].iter().any(|card| {
        convention_cards
            .iter()
            .find(|note| note.card == *card)
            .is_some_and(|note| {
                note.identities.all_nonempty(|identity| {
                    is_convention_trash(view, identity, &clued_or_promised, convention_cards)
                })
            })
    });
    let target_distance = view.current_player.seat_distance(target, view.hands.len());
    if protects_useful_chop && !actor_has_known_trash && target_distance <= 2 {
        310
    } else {
        210
    }
}

/// The focused card is playable now, or its ordinary delayed Play reading is
/// a safe connection.
#[expect(clippy::too_many_arguments)]
fn generic_play_is_safe(
    view: &PlayerView,
    replay: &HGroupState,
    convention_cards: &[HGroupCardInference],
    profile: HGroupProfile,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
    clue_focus: Option<CardId>,
) -> bool {
    let previously_fixed = replay.cards.facts.fixed_cards();
    clue_focus
        .and_then(|focus| view.identity(focus).map(|identity| (focus, identity)))
        .is_none_or(|(focus, identity)| {
            let height = view.play_stacks[identity.suit.index()].len();
            usize::from(identity.rank.number()) == height + 1
                || delayed_connection_score(
                    &ConnectionScoreContext::from_replay(view, profile, replay, convention_cards),
                    target,
                    focus,
                    identity,
                    previously_fixed.contains(&focus)
                        || replay.cards.invalidated_focuses.contains(&focus),
                )
                .is_some()
                    && !ProspectiveClue::new(view, profile, target, clue, touched)
                        .has_unsafe_connection(focus, false)
        })
}

/// What one classified clue needs to become a proposal.
#[derive(Clone, Copy)]
struct AdvancedProposalInputs<'a> {
    view: &'a PlayerView,
    replay: &'a HGroupState,
    gotten: &'a CardSet,
    profile: HGroupProfile,
    reading: &'a ClueReading,
    target: PlayerId,
    clue: Clue,
    action: Action,
    touched: &'a [CardId],
    newly_touched: &'a [CardId],
    clue_focus: Option<CardId>,
    max_signal: Option<HGroupMoveKind>,
    giver_has_playable_now: bool,
    safe_generic_play: bool,
    playable: usize,
    five_pulled: Option<CardId>,
    subjective: &'a SubjectiveProjections<'a>,
}

/// Applies the giver-side safety checks to one classified clue and builds its
/// proposal: value, purpose, urgency and the response it requires. `kind` is
/// one of the classifications `advanced_clue_candidates` makes.
#[expect(clippy::too_many_lines)]
fn advanced_proposal(
    inputs: &AdvancedProposalInputs<'_>,
    kind: HGroupMoveKind,
    mut score: u16,
) -> Option<ClueProposal> {
    let AdvancedProposalInputs {
        view,
        replay,
        gotten,
        profile,
        reading,
        target,
        clue,
        action,
        touched,
        newly_touched,
        clue_focus,
        max_signal,
        giver_has_playable_now,
        safe_generic_play,
        playable,
        five_pulled,
        subjective,
    } = *inputs;
    let layout = &replay.hands[target.index()];
    let ejection_actor = view.current_player.next_player(view.hands.len());
    let replaces_ordinary_play = named_interpretation_replaces_ordinary(kind);
    if matches!(
        kind,
        HGroupMoveKind::OutOfPositionEjection | HGroupMoveKind::StackedEjection
    ) && !reading
        .compiled()
        .is_some_and(|compiled| compiled.ejection_is_demonstrable(view, target, kind))
    {
        return None;
    }
    // A reactor may infer a blind play because they cannot see its face.
    // That is not evidence the giver can safely initiate the move. Named
    // replacement meanings must still respect visible, completed stacks.
    if replaces_ordinary_play
        && reading
            .compiled()
            .is_some_and(|compiled| compiled.forces_visible_trash(view))
    {
        return None;
    }
    let recognized_stacked_ejection = matches!(
        max_signal,
        Some(HGroupMoveKind::StackedEjection | HGroupMoveKind::StackedDischarge)
    );
    let stacked_ejection_card = recognized_stacked_ejection
        .then(|| reading.compiled()?.stacked_ejection_card(view))
        .flatten();
    let protects_critical_chop = clue_focus == chop(layout, gotten)
        && clue_focus
            .and_then(|focus| view.identity(focus))
            .is_some_and(|identity| {
                identity.rank == Rank::Five || is_critical_save_identity(view, identity)
            });
    let target_already_has_a_play = subjective
        .playable(target)
        .is_some_and(|cards| !cards.is_empty())
        || replay.has_visible_due_play(view, target);
    let ejection_actor_already_has_a_play = replay.has_visible_due_play(view, ejection_actor);
    let urgently_protects_critical_chop = protects_critical_chop && !target_already_has_a_play;
    let stacked_ejection_adds_an_action = stacked_ejection_card.is_none_or(|ejected| {
        replay
            .pending_connections
            .iter()
            .find_map(|connection| {
                let position = connection.cards.iter().position(|card| *card == ejected)?;
                if position == 0 {
                    return Some(false);
                }
                Some(
                    connection
                        .cards
                        .first()
                        .and_then(|card| view.identity(*card))
                        == Some(connection.expected),
                )
            })
            .unwrap_or(true)
    });
    let ejection_adds_an_action = if recognized_stacked_ejection {
        // If the loaded connection's first candidate is the promised
        // identity, that candidate would resolve the connection and the
        // second card would never be played. Ejecting the second card
        // therefore adds a real play. If the first candidate is merely a
        // different playable card, ordinary connection continuation was
        // already going to reach the second card, so the Ejection only
        // reorders an existing line.
        stacked_ejection_adds_an_action
    } else {
        !ejection_actor_already_has_a_play
    };
    if replaces_ordinary_play
        && urgently_protects_critical_chop
        && ejection_adds_an_action
        && giver_has_playable_now
    {
        // Ejections and Discharges replace the clue's apparent Play
        // connection. When that move also protects a critical chop from
        // the recipient's next action, it has the urgency of a Save while
        // retaining its advanced meaning. A generic Ejection does not add
        // an action when its blind player was already scheduled to make
        // that same play; in that case Clarity prefers the ordinary
        // Save. A Stacked Ejection is the exception because it explicitly
        // changes which loaded card is due first. This special boost is
        // needed only when the clue must beat the giver's otherwise-due
        // play; without that conflict, Clarity prefers an available
        // ordinary Save over the more complicated Ejection line.
        score = score.max(clue_score::URGENT_SAVE);
    }
    let score_is_low = view.play_stacks.iter().map(Vec::len).sum::<usize>() < 10;
    let unsafe_unsuppressed_play =
        matches!(
            kind,
            HGroupMoveKind::FixClue
                | HGroupMoveKind::Elimination
                | HGroupMoveKind::OccupiedPlay
                | HGroupMoveKind::TempoClue
                | HGroupMoveKind::TempoClueChopMove
                | HGroupMoveKind::Extra
                | HGroupMoveKind::FillInClue
                | HGroupMoveKind::Burn
        ) || (kind == HGroupMoveKind::FiveStall && !replay.early_game && !score_is_low);
    // A Locked giver's stall that every player reads as a stall, and nobody
    // as a play, promises nothing: its focus need not be a valid Play Clue
    // target. https://hanabi.github.io/level-9/#stalling-situations
    let giver_locked = replay.hands[view.observer.index()]
        .iter()
        .all(|card| gotten.contains(card));
    let read_only_as_stall =
        giver_locked && matches!(kind, HGroupMoveKind::FillInClue | HGroupMoveKind::Burn) && {
            let kinds = reading.team_kinds(view);
            kinds.contains(&HGroupMoveKind::Stall)
                && !kinds.iter().any(|kind| {
                    matches!(
                        kind,
                        HGroupMoveKind::PlayClue
                            | HGroupMoveKind::Prompt
                            | HGroupMoveKind::Finesse
                            | HGroupMoveKind::ReverseFinesse
                            | HGroupMoveKind::SelfFinesse
                            | HGroupMoveKind::LayeredFinesse
                            | HGroupMoveKind::Bluff
                    )
                })
        };
    if !safe_generic_play && unsafe_unsuppressed_play && !read_only_as_stall {
        // These moves do not replace a delayed Play interpretation. If
        // the focused card can be read as a Play clue, its ordinary
        // Prompt/Finesse chain must also be valid. Otherwise an advanced
        // stall or chop move can manufacture a false layered finesse.
        return None;
    }
    if !read_only_as_stall
        && (!replaces_ordinary_play || target == view.current_player.next_player(view.hands.len()))
        && clue_focus.is_some_and(|focus| {
            ProspectiveClue::new(view, profile, target, clue, touched)
                .has_unsafe_connection(focus, false)
        })
    {
        // Advanced classifications can create indirect effects (for
        // example, a same-clue chop move followed by a 2 Save on 5) that
        // are not represented by the focused card's generic safety test.
        // Validate the recipient's complete post-clue inference as well.
        // Named blind-play lines can repair a recipient's provisional
        // reading on an intervening turn. When the recipient acts next,
        // no such intervening resolution exists: Ejection recognition by
        // someone else cannot excuse the recipient's immediate misplay.
        return None;
    }
    let efficiency = if matches!(
        kind,
        HGroupMoveKind::ReplayDoubleIgnition
            | HGroupMoveKind::UnnecessaryIgnition
            | HGroupMoveKind::TrashDoubleIgnition
            | HGroupMoveKind::PokeDoubleIgnition
            | HGroupMoveKind::ChopMoveIgnition
    ) {
        2 * u16::try_from(newly_touched.len()).unwrap_or(0)
    } else {
        0
    };
    let mut proposal = ClueProposal::new(
        action,
        Some(kind),
        ClueValue::new(
            score
                + efficiency
                + u16::from(kind != HGroupMoveKind::Burn && matches!(clue, Clue::Suit(_))),
        ),
        if kind == HGroupMoveKind::FakeSave {
            CluePurpose::Save
        } else if kind == HGroupMoveKind::LieComponentFinesse {
            CluePurpose::Play
        } else {
            CluePurpose::Advanced
        },
        ClueSchedule::new(
            kind == HGroupMoveKind::FakeSave || urgently_protects_critical_chop,
            // A Fill-In Stall may touch a playable card, but it does not
            // acquire that play. Do not grant it scheduling credit.
            playable > 0 && !matches!(kind, HGroupMoveKind::FillInClue | HGroupMoveKind::Burn),
        ),
        if kind == HGroupMoveKind::LieComponentFinesse {
            clue_focus
                .and_then(|focus| view.identity(focus))
                .map_or(0, |identity| connection_steps_to(view, identity))
        } else {
            0
        },
    );
    if kind == HGroupMoveKind::Bluff {
        let actor = view.current_player.next_player(view.hands.len());
        proposal.set_required_response(
            view.hands[actor.index()]
                .iter()
                .rev()
                .find(|card| !gotten.contains(&card.id))
                .map(|card| (actor, card.id)),
        );
    }
    if kind == HGroupMoveKind::FivePull {
        // The pull is a behavioral promise, not merely a label on a
        // saved 5. Send its first response through the same owner-view
        // safety check as other blind plays. A connecting pull must
        // first demonstrate the forward Finesse.
        // https://hanabi.github.io/level-19/#the-5-pull-prompt--the-5-pull-finesse
        proposal.set_required_response(five_pulled.and_then(|pulled| {
            let identity = view.identity(pulled)?;
            if is_playable_now(view, identity) {
                Some((target, pulled))
            } else {
                let actor = view.current_player.next_player(view.hands.len());
                finesse_position(&view.hands[actor.index()], gotten, 0).map(|card| (actor, card.id))
            }
        }));
    }
    Some(proposal)
}

/// Level 4: a Trash Chop Move "pseudo-saves" useful cards that cannot be
/// clued directly, or saves several critical cards in a row on chop. It is
/// not for a card the team can simply clue directly: a playable card (Play
/// Clue) or a 2, 5 or critical card (Save Clue). Per the user's p4v0s415
/// branch #32 ruling, chop moving two playable purple 2s is nonsensical: let
/// one be discarded and clue the other directly. A card whose identity is
/// already gotten elsewhere needs no save either (Good Touch).
/// <https://hanabi.github.io/level-4/#the-trash-chop-move-tcm>
fn trash_chop_move_saves_a_needed_card(
    view: &PlayerView,
    layout: &[CardId],
    touched: &[CardId],
    gotten: &CardSet,
    convention_cards: &[HGroupCardInference],
) -> bool {
    let Some(focus) = layout.iter().position(|card| touched.contains(card)) else {
        return true;
    };
    let moved = layout[..focus]
        .iter()
        .filter(|card| !gotten.contains(card))
        .map(|card| (*card, view.identity(*card)))
        .collect::<Vec<_>>();
    let needed = |card: CardId, identity: Card| {
        is_eventually_useful(view, identity)
            && !view.hands.iter().flatten().any(|other| {
                other.id != card
                    && gotten.contains(&other.id)
                    && (other.identity == Some(identity)
                        || convention_cards.iter().any(|note| {
                            note.card == other.id
                                && note.identities == IdentitySet::singleton(identity)
                        }))
            })
    };
    let critical =
        |identity: Card| identity.rank == Rank::Five || is_critical_save_identity(view, identity);
    let pseudo_save = moved.iter().any(|(card, identity)| {
        identity.is_none_or(|identity| {
            needed(*card, identity)
                && !is_playable_now(view, identity)
                && identity.rank != Rank::Two
                && !critical(identity)
        })
    });
    let critical_row = moved
        .iter()
        .filter(|(card, identity)| {
            identity.is_some_and(|identity| needed(*card, identity) && critical(identity))
        })
        .count()
        >= 2;
    pseudo_save || critical_row
}

pub(in crate::h_group) fn bluff_focus_is_one_away(
    view: &PlayerView,
    focus: Card,
    gotten: &CardSet,
    convention_cards: &[HGroupCardInference],
) -> bool {
    let height = view.play_stacks[focus.suit.index()].len();
    crate::h_group::bluff::bluff_through_clued_cards(height, focus, |needed| {
        view.hands.iter().flatten().any(|card| {
            gotten.contains(&card.id)
                && (card.identity == Some(needed)
                    || (card.identity.is_none()
                        && convention_cards.iter().any(|note| {
                            note.card == card.id
                                && note.identities == IdentitySet::singleton(needed)
                        })))
        })
    })
}

fn out_of_order_connections_accounted(
    view: &PlayerView,
    target: PlayerId,
    focus: CardId,
    identity: Card,
    touched: &[CardId],
    gotten: &CardSet,
    already_playing: &CardSet,
) -> bool {
    let height = view.stack_heights()[identity.suit.index()];
    identity.connectors(height).all(|needed| {
        touched
            .iter()
            .copied()
            .any(|card| card != focus && view.identity(card) == Some(needed))
            || view.hands.iter().flatten().any(|card| {
                card.id != focus
                    && (gotten.contains(&card.id) || already_playing.contains(&card.id))
                    && card.identity == Some(needed)
            })
            || view
                .hands
                .iter()
                .enumerate()
                .filter(|(player, _)| *player != view.observer.index() && *player != target.index())
                .any(|(_, hand)| {
                    hand.iter()
                        .rev()
                        .filter(|card| !gotten.contains(&card.id))
                        .take_while(|card| {
                            card.identity
                                .is_some_and(|candidate| is_playable_now(view, candidate))
                        })
                        .any(|card| card.identity == Some(needed))
                })
    })
}
