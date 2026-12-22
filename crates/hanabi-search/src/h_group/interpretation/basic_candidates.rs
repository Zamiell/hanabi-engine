//! The basic clue candidates: Play, Save and Fix Clues, the Anxiety Play,
//! End-Game Burns, and the Tempo Clue fallback.

use super::{
    Action, Card, CardId, CardSet, Clue, ClueConnectionStep, ClueProposal, CluePurpose,
    ClueSchedule, ClueValue, ConnectionClueMatch, ConnectionScoreContext, FixCondition,
    HGroupCardInference, HGroupClueKind, HGroupInferences, HGroupMoveKind, HGroupProfile,
    HGroupRuleId, HGroupState, IdentitySet, LogicalDeductions, MAX_CLUE_TOKENS, ObservedCard,
    PlayerId, PlayerSet, PlayerView, Rank, SubjectiveProjections, advanced_clue_candidates,
    card_is_trash, chop, clue_accounts_for_every_copy, clue_score, connection_steps_to,
    convention_card_inferences, convention_information_value, five_chop_moved_card, focus,
    infer_h_group_from_replay, is_critical_save_identity, is_eventually_useful, is_playable_now,
    loaded_plan, play_clue_score, prompt_reaches, prospective_clue_has_unsafe_connection,
    prospective_clue_marks_focus_saved, prospective_clue_primary_interpretation,
    prospective_clue_signal_kinds, prospective_team_clue_signal_kinds, rule_enabled, touched_cards,
    two_save_allowed, was_clued_before,
};

// Prefer filling in a useful known card over repeating its existing clue.
// A card with no clue yet is not known: touching it is a new touch, not a
// fill-in. Trash collateral and color-versus-rank do not improve a Burn.
pub(super) fn burn_clue_score(
    view: &PlayerView,
    target: PlayerId,
    clue: Clue,
    playable: bool,
) -> u16 {
    let fill_in = view.hands[target.index()].iter().any(|card| {
        !card.clues.is_untouched()
            && !card.clues.has_positive_clue(clue)
            && card.identity.is_some_and(|identity| {
                clue.matches(identity)
                    && usize::from(identity.rank.number())
                        > view.play_stacks[identity.suit.index()].len()
            })
    });
    (if playable { 25 } else { 20 }) + u16::from(fill_in)
}

#[expect(clippy::too_many_lines)]
pub(in crate::h_group) fn h_group_clue_candidates_from_replay_inner(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    replay: &HGroupState,
) -> Vec<ClueProposal> {
    let view = deductions.view();
    if view.clue_tokens == 0 {
        return Vec::new();
    }
    if let Some(burns) = fully_clued_endgame_burns(deductions, profile, replay) {
        return burns;
    }
    if let Some(fixes) = required_fix_candidates(deductions, profile, replay) {
        return fixes;
    }
    let promptable = replay.promptable();
    let fixed_cards = replay.cards.facts.fixed_cards();
    let gotten = replay.gotten_from(&promptable);
    let next_player = view.current_player.next_player(view.hands.len());
    let convention_cards = convention_card_inferences(deductions, replay);
    let giver_inferred = infer_h_group_from_replay(deductions, replay.clone(), profile);
    let mut baseline_playing = replay.cards.already_playing.clone();
    let mut promised_play_cards = replay
        .pending_connections
        .iter()
        .flat_map(|connection| connection.cards.iter().copied())
        .collect::<CardSet>();
    // Trash Pushes and Ignitions impose explicit play obligations without a
    // pending Finesse connection. They also cannot be bought a second time
    // by calling a direct clue on the same card a new Play Clue.
    // https://hanabi.github.io/level-6/#the-tempo-clue
    promised_play_cards.extend(replay.cards.forced_playable.iter().copied());
    let active_connection_cards = replay
        .pending_connections
        .active()
        .flat_map(|connection| connection.cards.iter().copied())
        .collect::<CardSet>();
    let conditional_connection_cards = replay
        .pending_connections
        .iter()
        .flat_map(|connection| connection.cards.iter().skip(1).copied())
        .collect::<CardSet>();
    baseline_playing.extend(active_connection_cards.iter().copied());
    let subjective = SubjectiveProjections::new(view, profile);
    let mut giver_has_playable_now = false;
    let mut players_with_current_play = PlayerSet::default();
    for player in 0..view.hands.len() {
        let observer = PlayerId::from_index(player);
        if let Some(cards) = subjective.playable(observer) {
            if !cards.is_empty() {
                players_with_current_play.insert(observer);
            }
            if observer == view.current_player && !cards.is_empty() {
                giver_has_playable_now = true;
            }
            baseline_playing.extend(cards.iter().copied());
        }
    }
    // Save urgency is measured at the recipient's next turn, not at the
    // giver's current stack heights. An already-promised predecessor may
    // give the recipient a play before their chop is endangered.
    let schedule = crate::h_group::action_schedule::ActionSchedule::from_replay(view, replay);
    let mut occupied_on_arrival = players_with_current_play.clone();
    for index in 0..view.hands.len() {
        let player = PlayerId::from_index(index);
        if player == view.current_player {
            continue;
        }
        if schedule.occupied_after_clue(view, player) {
            occupied_on_arrival.insert(player);
        }
    }

    let context = BasicClueContext {
        view,
        profile,
        replay,
        promptable,
        fixed_cards,
        gotten,
        next_player,
        convention_cards,
        giver_inferred,
        baseline_playing,
        promised_play_cards,
        conditional_connection_cards,
        occupied_on_arrival,
        subjective,
    };
    let mut candidates = view
        .legal_actions()
        .into_iter()
        .filter_map(|action| context.proposal(action))
        .collect::<Vec<_>>();
    let BasicClueContext {
        gotten,
        convention_cards,
        occupied_on_arrival,
        subjective,
        ..
    } = context;

    let immediately_endangered_targets = candidates
        .iter()
        .filter(|candidate| {
            candidate.is_save()
                && candidate.target() == next_player
                && !occupied_on_arrival.contains(&next_player)
        })
        .map(|candidate| candidate.target())
        .collect::<PlayerSet>();
    for candidate in &mut candidates {
        if immediately_endangered_targets.contains(&candidate.target()) {
            // Only an unoccupied next player's chop is time-sensitive.
            // A player with a current play can retain their chop; an available
            // Save is not itself evidence of an imminent discard deadline.
            // https://hanabi.github.io/beginner/other-general-strategy/#give-play-clues-over-save-clues
            // This raises the clue's value when the actor is free, but
            // `urgent_save` separately controls whether it may preempt an
            // already-promised play.
            let color_tie_break = u16::from(matches!(
                candidate.action,
                Action::Clue {
                    clue: Clue::Suit(_),
                    ..
                }
            ));
            candidate
                .value
                .set_base(if candidate.immediate_play() { 550 } else { 540 } + color_tie_break);
        }
    }

    if rule_enabled(profile, HGroupRuleId::BasicMoves) {
        for candidate in advanced_clue_candidates(
            view,
            replay,
            &gotten,
            giver_has_playable_now,
            &convention_cards,
            profile,
            &subjective,
        ) {
            candidates.push(candidate);
        }
    }
    if rule_enabled(profile, HGroupRuleId::FiveTech)
        && view.play_stacks.iter().map(Vec::len).sum::<usize>() < 5
    {
        candidates.retain(|candidate| {
            !matches!(
                candidate.action,
                Action::Clue {
                    clue: Clue::Rank(Rank::Five),
                    ..
                }
            ) || candidate.is_save()
                || !candidate.immediate_play()
        });
    }

    let unresolved = unresolved_visible_prefix_steps(view, replay);
    candidates.retain(|candidate| {
        candidate.purpose() == CluePurpose::Fix
            || !stomps_unresolved_visible_prefix(view, replay, &unresolved, candidate.action)
    });

    candidates
}

/// What the basic clue generator works out once per position; each legal
/// clue is then judged against it.
struct BasicClueContext<'a> {
    view: &'a PlayerView,
    profile: HGroupProfile,
    replay: &'a HGroupState,
    promptable: CardSet,
    fixed_cards: &'a CardSet,
    gotten: CardSet,
    next_player: PlayerId,
    convention_cards: Vec<HGroupCardInference>,
    giver_inferred: HGroupInferences,
    baseline_playing: crate::h_group::ledger::ProvenancedCardSet,
    promised_play_cards: CardSet,
    conditional_connection_cards: CardSet,
    occupied_on_arrival: PlayerSet,
    subjective: SubjectiveProjections<'a>,
}

impl BasicClueContext<'_> {
    /// The Fix, Play Clue, Anxiety Play or Save Clue this legal clue is, if
    /// any. Each early return is one reason the clue has no basic meaning.
    #[expect(clippy::too_many_lines)]
    fn proposal(&self, action: Action) -> Option<ClueProposal> {
        let Self {
            promptable,
            gotten,
            convention_cards,
            giver_inferred,
            baseline_playing,
            promised_play_cards,
            conditional_connection_cards,
            occupied_on_arrival,
            subjective,
            ..
        } = self;
        let (view, profile, replay, fixed_cards, next_player) = (
            self.view,
            self.profile,
            self.replay,
            self.fixed_cards,
            self.next_player,
        );
        let Action::Clue { target, clue } = action else {
            return None;
        };
        let hand = &view.hands[target.index()];
        let layout = &replay.hands[target.index()];
        let touched = touched_cards(view, target, clue);
        let newly_informed = touched
            .iter()
            .copied()
            .filter(|card| !promptable.contains(card))
            .collect::<Vec<_>>();
        // A physical information check is only a prerequisite for this path,
        // not proof of Minimum Clue Value. Productive Play/Save admission and
        // explicit Fix/Tempo exceptions are checked below.
        let adds_objective_information = hand
            .iter()
            .any(|card| touched.contains(&card.id) && !card.clues.has_positive_clue(clue));
        if !adds_objective_information {
            return None;
        }
        let old_chop = chop(layout, gotten);
        let focus = focus(layout, &touched, old_chop, gotten)?;
        let focus_identity = hand
            .iter()
            .find(|card| card.id == focus)
            .and_then(|card| card.identity)
            .expect("another player's cards are visible");
        let five_chop_move = rule_enabled(profile, HGroupRuleId::ChopMoves)
            && clue == Clue::Rank(Rank::Five)
            && five_chop_moved_card(layout, &touched, gotten).is_some();
        let repairs_required_fix = crate::h_group::prospective::repairs_recipient_connection(
            view,
            profile,
            giver_inferred,
            target,
            clue,
            &touched,
        ) || replay.required_fixes.iter().any(|obligation| {
            let required = obligation.required;
            required.actor == view.current_player
                && fix_condition_is_live(view, obligation.condition)
                && required.target == target
                && touched.contains(&required.focus)
                && clue.matches(required.identity)
        });
        let repairs_focus_inversion =
            replay
                .signals
                .of_kind(HGroupMoveKind::FocusInversion)
                .any(|signal| {
                    signal.target == Some(target)
                // Focus Inversion records [old focus, new focus]. The old
                // card's promise was cancelled; only the newly established
                // out-of-order focus requires a Fix before it acts.
                && signal.cards.last() == Some(&focus)
                });
        let repeats_exact_play_promise = replay.clues.iter().rev().any(|prior| {
            prior.focus == focus
                && matches!(
                    prior.kind,
                    HGroupClueKind::Play | HGroupClueKind::PlayOrSave
                )
                && prior.focus_identities == IdentitySet::singleton(focus_identity)
        });
        let recipient_knows_exact_clued_playable = was_clued_before(view, view.turn, focus)
            && is_playable_now(view, focus_identity)
            && subjective.convention_cards(target).is_some_and(|cards| {
                cards.iter().any(|card| {
                    card.card == focus && card.identities == IdentitySet::singleton(focus_identity)
                })
            });
        let connection_match = replay
            .pending_connections
            .match_clue(target, clue, &touched);
        let continues_inactive_connection =
            connection_match == ConnectionClueMatch::LaterContinuation;
        if !repairs_required_fix
            && !repairs_focus_inversion
            && !continues_inactive_connection
            && gotten.contains(&focus)
            && (repeats_exact_play_promise
                || recipient_knows_exact_clued_playable
                || baseline_playing.contains(&focus)
                    && (replay.pending_connections.iter().any(|pending| {
                        pending.focus == focus && pending.focus_identity == focus_identity
                    }) || subjective.convention_cards(target).is_some_and(|cards| {
                        cards.iter().any(|card| {
                            card.card == focus
                                && card.identities == IdentitySet::singleton(focus_identity)
                        })
                    })))
        {
            // Adding a direct clue fact that merely repeats an identity the
            // recipient already knows by convention is not Minimum Clue
            // Value. A genuine Fix remains allowed when their note differs,
            // as does a fill-in that turns a merely saved exact card into a
            // newly scheduled Play connection.
            return None;
        }
        if repairs_required_fix || repairs_focus_inversion {
            // A requested repair is not proof that this particular clue
            // repairs the recipient's note. Apply the same safety check as
            // the explicit RequiredFix path above before making it mandatory.
            // https://hanabi.github.io/level-3/#the-fix-clue
            if prospective_clue_has_unsafe_connection(
                view, profile, target, focus, clue, &touched, false,
            ) {
                return None;
            }
            // A Fix repairs an existing false or ambiguous promise. Once the
            // repair has been identified, it must not flow through filters
            // for creating a brand-new Play Clue: successor fill-in,
            // self-prompt, and anxiety checks answer different questions and
            // can incorrectly erase the mandatory repair.
            return Some(ClueProposal::fix(
                action,
                650,
                is_playable_now(view, focus_identity),
            ));
        }
        let redundant_delayed_successor_fill_in = gotten.contains(&focus)
            && !is_playable_now(view, focus_identity)
            && focus_identity.rank != Rank::One
            && replay.clues.iter().rev().any(|prior| {
                let predecessor = focus_identity.predecessor().expect("the focus is not a 1");
                matches!(
                    prior.kind,
                    HGroupClueKind::Play | HGroupClueKind::PlayOrSave
                ) && prior.target == target
                    && prior.touched.contains(&focus)
                    && prior.focus_identities == IdentitySet::singleton(predecessor)
            });
        if redundant_delayed_successor_fill_in {
            // Level 6 does not make generic identity fill-ins legal. A Tempo
            // Clue must get an already-clued card to play now; merely naming a
            // delayed successor behind an existing Good Touch line creates no
            // new action. The currently-playable case is deliberately kept so
            // it can be classified as valuable Tempo, Tempo Stall, or TCCM.
            // Source: https://hanabi.github.io/level-6/#the-tempo-clue
            return None;
        }
        // The Visible Rule, by inference: a teammate's discard showed they
        // see the other copy of this 2, so it gets no 2 Save.
        let two_save_unneeded =
            clue == Clue::Rank(Rank::Two) && replay.unneeded_two_saves.contains(&focus_identity);
        let save_score = if old_chop == Some(focus) && !two_save_unneeded {
            save_clue_score(
                view,
                hand,
                focus,
                focus_identity,
                clue,
                target == next_player && !occupied_on_arrival.contains(&target),
                &replay.hands,
                gotten,
            )
        } else {
            None
        };
        let accounts_for_uncommitted_duplicate =
            clue_accounts_for_every_copy(view, clue, &touched, focus_identity)
                && newly_informed
                    .iter()
                    .filter(|card| view.identity(**card) == Some(focus_identity))
                    .count()
                    == 1
                && !view.hands.iter().flatten().any(|card| {
                    card.id != focus
                        && card.identity == Some(focus_identity)
                        && baseline_playing.contains(&card.id)
                });
        let duplicates_existing_good_touch = is_eventually_useful(view, focus_identity)
            && !accounts_for_uncommitted_duplicate
            && (convention_cards.iter().any(|card| {
                card.card != focus
                    // Later cards in an ordered Finesse are conditional
                    // alternatives, not independent Good Touch promises—unless
                    // the card already carried physical clue information before
                    // entering that later connection. In that case its older
                    // Good Touch promise remains live and still forbids a
                    // duplicate identity elsewhere.
                    && (!conditional_connection_cards.contains(&card.card)
                        || promptable.contains(&card.card))
                    && promptable.contains(&card.card)
                    && view
                        .hands
                        .iter()
                        .flatten()
                        .any(|held| held.id == card.card && held.identity.is_none())
                    && card.promised_identity.map_or_else(
                        || card.identities.contains(focus_identity),
                        |promised| promised == focus_identity,
                    )
            }) || view.hands.iter().flatten().any(|card| {
                card.id != focus
                    && promptable.contains(&card.id)
                    && card.identity == Some(focus_identity)
            }));
        let adds_valuable_non_focus = newly_informed.iter().copied().any(|card| {
            card != focus
                && crate::h_group::identity::sight_of(view, card)
                    .is_seen_as(|identity| is_eventually_useful(view, identity))
        });
        let adds_non_focus_tempo = hand.iter().any(|card| {
            card.id != focus
                && touched.contains(&card.id)
                && promptable.contains(&card.id)
                && !card.clues.has_positive_clue(clue)
                && card
                    .identity
                    .is_some_and(|identity| is_playable_now(view, identity))
        });
        if duplicates_existing_good_touch
            && !adds_valuable_non_focus
            && !adds_non_focus_tempo
            && save_score.is_none()
        {
            // A Play Clue cannot spend a clue merely to duplicate an identity
            // already promised by Good Touch. Retouching old cards does not
            // create Duplicitous Value: the clue must get an additional card,
            // not just add a redundant suit/rank fact to cards already gotten.
            // Save clues have their separate Duplication Responsibility rules.
            // Sources:
            // - https://hanabi.github.io/level-1/#good-touch-principle
            // - https://hanabi.github.io/level-17/#the-duplicitous-value-clue
            return None;
        }
        let mut play_score = play_clue_score(
            &ConnectionScoreContext {
                explicitly_clued: promptable,
                already_playing: baseline_playing,
                ..ConnectionScoreContext::from_replay(view, profile, replay, convention_cards)
            },
            target,
            focus,
            focus_identity,
            clue,
            &newly_informed,
            &touched,
            &replay.cards.invalidated_focuses,
        );
        let fallback_signals =
            prospective_team_clue_signal_kinds(view, profile, target, clue, &touched);
        let recipient_focus_inversion = fallback_signals.contains(&HGroupMoveKind::FocusInversion);
        let mixed_touch_continuation = matches!(clue, Clue::Suit(_))
            && touched.len() > newly_informed.len()
            && !gotten.contains(&focus);
        if play_score.is_none()
            && save_score.is_none()
            && (recipient_focus_inversion || mixed_touch_continuation)
            && prospective_clue_primary_interpretation(view, profile, target, clue, &touched)
                .is_some_and(|interpretation| {
                    let height = view.stack_heights()[focus_identity.suit.index()];
                    let predecessors_are_queued =
                        focus_identity.connectors(height).all(|expected| {
                            baseline_playing
                                .iter()
                                .any(|card| view.identity(*card) == Some(expected))
                                || replay
                                    .pending_connections
                                    .iter()
                                    .any(|connection| connection.expected == expected)
                        });
                    interpretation.focus == focus
                        && matches!(
                            interpretation.kind,
                            HGroupClueKind::Play | HGroupClueKind::PlayOrSave
                        )
                        && interpretation.play_identities.contains(focus_identity)
                        && (is_playable_now(view, focus_identity)
                            || predecessors_are_queued
                            || (recipient_focus_inversion
                                && interpretation
                                    .hypotheses
                                    .iter()
                                    .any(|hypothesis| !hypothesis.connection_steps.is_empty())))
                })
        {
            // Recipient replay is the canonical semantic compiler. It can
            // recognize a Focus Inversion or Continuation line whose intermediate
            // promises depend on observer-relative knowledge that the
            // giver-side structural search cannot reconstruct. Admit that
            // same Play interpretation when the recipient retains this focus
            // and identity; hazard validation below still rejects unsafe team
            // projections.
            play_score = Some(
                clue_score::RECIPIENT_REPLAY_PLAY
                    + 2 * u16::try_from(newly_informed.len()).unwrap_or(0)
                    + u16::from(matches!(clue, Clue::Suit(_))),
            );
        }
        if five_chop_move {
            // A number-5 clue whose rightmost 5 is exactly one unclued card
            // from chop is a 5CM, not a Play Clue. In particular, it cannot
            // construct a layered line through the 5's visible identity.
            // Source: https://hanabi.github.io/level-4/#the-5s-chop-move-5cm
            play_score = None;
        }
        if save_score.is_some()
            && matches!(
                (clue, focus_identity.rank),
                (Clue::Rank(Rank::Two), Rank::Two) | (Clue::Rank(Rank::Five), Rank::Five)
            )
        {
            // A number-2 or number-5 clue to an unclued chop card is a Save
            // by definition. Candidate generation must use the same Save
            // precedence as replay interpretation; otherwise a visible
            // delayed connection can incorrectly turn the Save into a Play
            // clue and receive play-line bonuses it does not earn.
            // Sources:
            // - https://hanabi.github.io/level-1/#the-save-principle
            // - https://hanabi.github.io/level-1/#the-2-save
            play_score = None;
        }
        if play_score.is_some()
            && (baseline_playing.contains(&focus) || promised_play_cards.contains(&focus))
            && !continues_inactive_connection
            && !fixed_cards.contains(&focus)
            && !replay.cards.invalidated_focuses.contains(&focus)
            && newly_informed
                .iter()
                .all(|card| *card == focus || promised_play_cards.contains(card))
            && (newly_informed.is_empty() || promised_play_cards.contains(&focus))
        {
            // A direct clue on a card already promised to play creates no new
            // action, regardless of whether that promise came from positive
            // information or an invisible connection. Touching only that
            // focus and other already-playing cards is merely extra identity
            // information and fails Minimum Clue Value. A newly touched focus
            // is rejected here only when it already has an explicit play
            // obligation; broader subjective playability must not erase
            // a new Elimination Finesse or other legitimate clue. Every card
            // in an active layered connection is already promised, not only
            // its immediately due member. Required Fixes are handled before
            // ordinary candidate generation above.
            play_score = None;
        }
        let repairable_lie = !is_playable_now(view, focus_identity)
            && rule_enabled(profile, HGroupRuleId::Extras)
            && loaded_plan(
                view,
                None,
                view.current_player,
                target,
                focus,
                focus_identity,
                promptable,
                baseline_playing,
                &replay.pending_connections,
                view.stack_heights(),
            )
            .is_some_and(|plan| plan.required_fix.is_some());
        let creates_false_non_focus_self_prompt = is_playable_now(view, focus_identity)
            && touched.iter().copied().any(|card| {
                // Retouching an existing non-focus promise does not introduce
                // a new Self-Prompt. Only newly clued collateral can do so.
                if card == focus || promptable.contains(&card) {
                    return false;
                }
                crate::h_group::identity::sight_of(view, card).is_seen_as(|identity| {
                    // The first missing connector, if the card is not
                    // playable now.
                    let Some(expected) = identity
                        .connectors(view.stack_heights()[identity.suit.index()])
                        .next()
                    else {
                        return false;
                    };
                    hand.iter().rev().any(|candidate| {
                        candidate.id != card
                            && promptable.contains(&candidate.id)
                            && candidate.clues.allows(expected)
                            && candidate.identity.is_some_and(|actual| {
                                actual != expected && !is_playable_now(view, actual)
                            })
                    })
                })
            });
        if creates_false_non_focus_self_prompt {
            // Newly touched non-focus cards can expose a false Self-Prompt.
            // Merely retouching an older higher-rank card does not make it a
            // fresh focus. Let recipient interpretation and connection safety
            // below evaluate mixed old/new touches instead of rejecting them
            // solely because there is a gap between the two ranks.
            return None;
        }
        let is_continuation_clue = rule_enabled(profile, HGroupRuleId::Extras)
            // A continuation can delay this recipient's new play behind their
            // own obligation, not behind an unrelated player's pending layer.
            && replay.pending_connections.iter().any(|connection| connection.actor == target)
            && prospective_clue_signal_kinds(view, profile, target, clue, &touched)
                .contains(&HGroupMoveKind::ContinuationClue);
        if play_score.is_some()
            && !repairable_lie
            && prospective_clue_has_unsafe_connection(
                view,
                profile,
                target,
                focus,
                clue,
                &touched,
                is_playable_now(view, focus_identity) && !is_continuation_clue,
            )
        {
            return None;
        }
        if let Some(mut score) = play_score {
            let target_has_known_trash = target != next_player
                && newly_informed.len() == 1
                && layout.iter().copied().any(|card| {
                    card != focus
                        && gotten.contains(&card)
                        && crate::h_group::identity::sight_of(view, card)
                            .is_seen_as(|identity| card_is_trash(view, identity))
                });
            if target_has_known_trash {
                // Do not spend a clue on an off-turn one-for-one merely to
                // occupy a player who already has a publicly demonstrated
                // trash discard. Recovering a token first preserves both
                // tempo and the later play clue.
                score = score.saturating_sub(50);
            }
            if is_playable_now(view, focus_identity)
                && focus_identity.rank != Rank::Five
                && gotten.iter().copied().any(|card| {
                    card != focus
                        && replay
                            .clues
                            .iter()
                            .rev()
                            .any(|prior| prior.focus == card && !prior.save_identities.is_empty())
                        && view.identity(card)
                            == Some(focus_identity.successor().expect("the focus is not a 5"))
                })
            {
                // Playing a connector that unlocks an already saved card
                // advances two promises. This is the clue analogue of the
                // Level-25 "leads another play" priority rule.
                score += 85;
            }
            Some(ClueProposal::play(
                action,
                HGroupMoveKind::PlayClue,
                score,
                // A Continuation Clue can focus an already-playable card while
                // Information Lock still requires the recipient to finish the
                // pre-existing layer first. The clue is a valid Play Clue, but
                // its focus is not the recipient's immediate action.
                // https://hanabi.github.io/extras/play-clues/#the-continuation-clue-touching-both-inside-and-outside-a-layer
                is_playable_now(view, focus_identity) && !is_continuation_clue,
                connection_steps_to(view, focus_identity),
            ))
        } else if save_score.is_none()
            && view.clue_tokens == 1
            && hand.iter().any(|card| !gotten.contains(&card.id))
            && hand
                .iter()
                .all(|card| gotten.contains(&card.id) || touched.contains(&card.id))
            && crate::h_group::prospective::prospective_anxiety_play(
                view, profile, target, clue, &touched,
            )
            .is_some()
        {
            // The play comes from the locked hand, not necessarily a touched
            // card. Do not manufacture a focus identity or a Finesse promise.
            // https://hanabi.github.io/level-9/#the-anxiety-play-forcing-a-locked-player-to-play
            Some(ClueProposal::advanced(
                action,
                HGroupMoveKind::AnxietyPlay,
                // Same base as one directly established play; let projected
                // outcomes value the additionally protected/touched cards.
                clue_score::DIRECT_PLAY + u16::from(matches!(clue, Clue::Suit(_))),
            ))
        } else if let Some(score) = save_score
            && !prospective_clue_has_unsafe_connection(
                view, profile, target, focus, clue, &touched, false,
            )
            && prospective_clue_marks_focus_saved(view, profile, target, focus, clue, &touched)
        {
            Some(ClueProposal::save(
                action,
                score,
                !occupied_on_arrival.contains(&target)
                    && (focus_identity.rank == Rank::Five
                        || is_critical_save_identity(view, focus_identity)),
            ))
        } else {
            None
        }
    }
}

pub(in crate::h_group) fn fallback_clue_proposals(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    replay: &HGroupState,
) -> Vec<ClueProposal> {
    let view = deductions.view();
    let gotten = replay.gotten();
    if chop(&replay.hands[view.observer.index()], &gotten).is_none()
        || view.clue_tokens == MAX_CLUE_TOKENS
        || has_out_of_order_prompt(view, &gotten)
    {
        tempo_clue_candidates(view, replay, &gotten, profile)
    } else {
        Vec::new()
    }
}

/// The visible Finesse-prefix steps of earlier clues whose hidden
/// continuations never resolved: the focus is still held unfixed, no later clue
/// touched it, and no signal named the clue.
pub(super) fn unresolved_visible_prefix_steps<'a>(
    view: &PlayerView,
    replay: &'a HGroupState,
) -> Vec<&'a ClueConnectionStep> {
    replay
        .clues
        .iter()
        .filter(|prior| {
            !replay.cards.facts.fixed_cards().contains(&prior.focus)
                && view.hands[prior.target.index()]
                    .iter()
                    .any(|focus| focus.id == prior.focus)
                && !replay
                    .clues
                    .iter()
                    .any(|later| later.turn > prior.turn && later.touched.contains(&prior.focus))
                && !replay.signals.iter().any(|signal| {
                    signal.turn == prior.turn
                        && !matches!(signal.kind, HGroupMoveKind::Context | HGroupMoveKind::Extra)
                })
        })
        .flat_map(|prior| &prior.unresolved_visible_prefix)
        .collect()
}

/// A later clue cannot take credit for naming an existing visible Finesse
/// connector merely because its original hidden continuation is unresolved.
/// `unresolved` holds [`unresolved_visible_prefix_steps`].
/// <https://hanabi.github.io/level-2/#stomping-on-a-finesse>
pub(super) fn stomps_unresolved_visible_prefix(
    view: &PlayerView,
    replay: &HGroupState,
    unresolved: &[&ClueConnectionStep],
    action: Action,
) -> bool {
    let Action::Clue { target, clue } = action else {
        return false;
    };
    let touched = view.hands[target.index()]
        .iter()
        .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
        .collect::<Vec<_>>();
    let unresolved = |card: &&ObservedCard| {
        unresolved.iter().any(|step| {
            step.actor == target
                && step.cards.contains(&card.id)
                && card.identity == Some(step.expected)
        })
    };
    touched.iter().any(unresolved)
        && touched.iter().all(|card| {
            unresolved(card)
                || replay.pending_connections.iter().any(|step| {
                    step.actor == target
                        && step.cards.contains(&card.id)
                        && card.identity == Some(step.expected)
                })
        })
}

fn fix_condition_is_live(view: &PlayerView, condition: FixCondition) -> bool {
    match condition {
        FixCondition::Unconditional => true,
        FixCondition::FocusIdentity {
            focus, identity, ..
        } => view.identity(focus) == Some(identity),
    }
}

/// When every remaining card is clued in the End-Game, the only clues left
/// are Burns.
/// <https://hanabi.github.io/level-8/#burning-end-game-stalling>
fn fully_clued_endgame_burns(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    replay: &HGroupState,
) -> Option<Vec<ClueProposal>> {
    let view = deductions.view();
    let stacks = view.stack_heights();
    let endgame_cards = (view.deck_size <= view.hands.len())
        .then(|| crate::h_group::interpretation::convention_card_inferences(deductions, replay));
    if rule_enabled(profile, HGroupRuleId::Stalling)
        && replay.required_fixes.is_empty()
        && crate::h_group::primary::fully_clued_endgame(
            stacks,
            view.deck_size,
            view.hands.len(),
            view.hands.iter().flatten().map(|card| {
                let identities = card.identity.map_or_else(
                    || {
                        endgame_cards
                            .as_ref()
                            .and_then(|cards| cards.iter().find(|note| note.card == card.id))
                            .map_or_else(IdentitySet::all, |note| note.identities)
                    },
                    IdentitySet::singleton,
                );
                (replay.cards.explicitly_clued.contains(&card.id), identities)
            }),
        )
    {
        return Some(
            view.legal_actions()
                .into_iter()
                .filter_map(|action| {
                    let Action::Clue { target, clue } = action else {
                        return None;
                    };
                    let playable = view.hands[target.index()].iter().any(|card| {
                        replay.cards.explicitly_clued.contains(&card.id)
                            && card.identity.is_some_and(|identity| {
                                clue.matches(identity) && is_playable_now(view, identity)
                            })
                    });
                    Some(ClueProposal::advanced(
                        action,
                        HGroupMoveKind::Burn,
                        burn_clue_score(view, target, clue, playable),
                    ))
                })
                .collect(),
        );
    }
    None
}

/// When the giver owes a Fix whose condition is live, the only clues are
/// the ones that give it, ranked by the negative information they add.
#[expect(clippy::too_many_lines)]
fn required_fix_candidates(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    replay: &HGroupState,
) -> Option<Vec<ClueProposal>> {
    let view = deductions.view();
    if let Some(required) = replay
        .required_fixes
        .iter()
        .find(|obligation| {
            obligation.required.actor == view.observer
                && fix_condition_is_live(view, obligation.condition)
        })
        .map(|obligation| obligation.required)
    {
        let target_hand = &view.hands[required.target.index()];
        let required_focus_card = target_hand.iter().find(|card| card.id == required.focus);
        let required_candidates = view
            .legal_actions()
            .into_iter()
            .filter_map(|action| {
                let Action::Clue { target, clue } = action else {
                    return None;
                };
                let touched = target_hand
                    .iter()
                    .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
                    .map(|card| card.id)
                    .collect::<Vec<_>>();
                let unambiguously_stops_play = required_focus_card.is_some_and(|card| {
                    let mut facts = card.clues;
                    facts.add_positive_clue(clue);
                    let possibilities = IdentitySet::from_facts(facts);
                    possibilities.all_nonempty(|identity| !is_playable_now(view, identity))
                });
                let contradicts_promised_play =
                    replay.pending_connections.active().any(|connection| {
                        connection.actor == required.target
                            && connection.cards.contains(&required.focus)
                            && !clue.matches(connection.expected)
                    });
                (target == required.target
                    && clue.matches(required.identity)
                    && touched.contains(&required.focus)
                    // A Fix is interpreted before ordinary direct-clue
                    // playability. Contradicting the identity promised for
                    // this exact Finesse position proves that the blind play
                    // was a lie, even if the new positive clue alone would
                    // still allow some other playable identity.
                    && (contradicts_promised_play || unambiguously_stops_play)
                    && required_focus_card.is_some_and(|card| !card.clues.has_positive_clue(clue))
                    && !prospective_clue_has_unsafe_connection(
                        view,
                        profile,
                        target,
                        required.focus,
                        clue,
                        &touched,
                        false,
                    ))
                .then(|| {
                    let information =
                        convention_information_value(view, profile, replay, target, clue, &touched);
                    (ClueProposal::fix(action, 600, false), touched, information)
                })
            })
            .collect::<Vec<_>>();
        if !required_candidates.is_empty() {
            let comparison_keys = required_candidates
                .iter()
                .map(|(candidate, touched, information)| {
                    let color_tie_break = matches!(
                        candidate.action,
                        Action::Clue {
                            clue: Clue::Suit(_),
                            ..
                        }
                    ) && required_candidates.iter().any(
                        |(alternative, other_touched, other_information)| {
                            matches!(
                                alternative.action,
                                Action::Clue {
                                    target,
                                    clue: Clue::Rank(_),
                                } if target == candidate.target()
                            ) && other_touched == touched
                                && other_information == information
                        },
                    );
                    (*information, color_tie_break)
                })
                .collect::<Vec<_>>();
            let information_ranks = comparison_keys
                .iter()
                .map(|key| {
                    comparison_keys
                        .iter()
                        .filter(|alternative| *alternative < key)
                        .count()
                })
                .collect::<Vec<_>>();
            return Some(
                required_candidates
                    .into_iter()
                    .zip(information_ranks)
                    .map(|((mut candidate, _, _), information_rank)| {
                        // Valid Fixes are compared by recipient-visible negative
                        // information. The Level 1 color preference is retained
                        // only as the final tie-break for identical touch sets.
                        candidate.value.add_information(
                            u16::try_from(information_rank).unwrap_or(u16::MAX - candidate.score()),
                        );
                        candidate
                    })
                    .collect(),
            );
        }
    }
    None
}

#[expect(clippy::too_many_arguments)]
fn save_clue_score(
    view: &PlayerView,
    target_hand: &[hanabi_core::ObservedCard],
    focus: CardId,
    identity: Card,
    clue: Clue,
    immediate_deadline: bool,
    layouts: &[Vec<CardId>],
    gotten: &CardSet,
) -> Option<u16> {
    let rank_save_can_be_unplayable = match (clue, identity.rank) {
        (Clue::Rank(Rank::Two), Rank::Two) => true,
        (Clue::Rank(Rank::Five), Rank::Five) => target_hand
            .iter()
            .find(|card| card.id == focus)
            .is_some_and(|card| {
                hanabi_core::Suit::ALL.into_iter().any(|suit| {
                    let possible = Card::new(suit, Rank::Five);
                    card.clues.allows(possible)
                        && !card_is_trash(view, possible)
                        && !is_playable_now(view, possible)
                })
            }),
        _ => false,
    };
    if is_playable_now(view, identity) && !rank_save_can_be_unplayable {
        // Number-2 and number-5 chop clues retain Save possibilities even
        // when the giver sees a playable identity. The recipient does not
        // know that identity and must retain the unplayable Save alternatives.
        // https://hanabi.github.io/beginner/clue-interpretation/#clue-interpretation-algorithm
        // For other clues, Play interpretation takes precedence. If
        // that interpretation is unsafe (for example, because it creates a
        // false Prompt), the same clue cannot be rescued by calling it a Save.
        return None;
    }
    let chops = layouts
        .iter()
        .map(|hand| chop(hand, gotten))
        .collect::<Vec<_>>();
    let valid = match (clue, identity.rank) {
        (Clue::Rank(Rank::Five), Rank::Five) => true,
        (Clue::Rank(Rank::Two), Rank::Two) => {
            !card_is_trash(view, identity) && two_save_allowed(view, focus, identity, &chops)
        }
        (_, Rank::Five) => false,
        _ => is_critical_save_identity(view, identity),
    };
    if !valid || !target_hand.iter().any(|card| card.id == focus) {
        return None;
    }
    // Save Principle: the next-player bonus belongs to an actual deadline,
    // not merely a seat. An occupied player can safely wait for their Save.
    // Whether the Save may preempt an existing play obligation is represented
    // separately on `ClueProposal`.
    Some(if immediate_deadline {
        clue_score::URGENT_SAVE
    } else {
        clue_score::SAVE
    })
}

fn tempo_clue_candidates(
    view: &PlayerView,
    replay: &HGroupState,
    gotten: &CardSet,
    profile: HGroupProfile,
) -> Vec<ClueProposal> {
    let mut candidates = Vec::new();
    let promptable = replay.promptable();
    let subjective = SubjectiveProjections::new(view, profile);
    for action in view.legal_actions() {
        let Action::Clue { target, clue } = action else {
            continue;
        };
        let hand = &view.hands[target.index()];
        let touched = touched_cards(view, target, clue);
        if touched.iter().all(|card| {
            hand.iter()
                .find(|candidate| candidate.id == *card)
                .is_some_and(|card| card.clues.has_positive_clue(clue))
        }) {
            continue;
        }
        // Chop movement protects a card but does not make its first clue
        // Tempo. Match the primary classifier rather than reviving a rejected
        // normal Play Clue through this fallback.
        // https://hanabi.github.io/level-6/#chop-moves--tempo-clues
        if touched.iter().any(|card| !promptable.contains(card)) {
            continue;
        }
        let target_chop = chop(&replay.hands[target.index()], gotten);
        let Some(focus) = focus(&replay.hands[target.index()], &touched, target_chop, gotten)
        else {
            continue;
        };
        let Some(identity) = hand
            .iter()
            .find(|card| card.id == focus)
            .and_then(|card| card.identity)
        else {
            continue;
        };
        let recipient_already_knows_playable = subjective
            .playable(target)
            .is_none_or(|playing| playing.contains(&focus));
        if is_playable_now(view, identity) && !recipient_already_knows_playable {
            // https://hanabi.github.io/level-6/#the-tempo-clue
            // A Tempo Clue accelerates an already-clued card that was not
            // already known to be playable. Re-cluing a card already bound to
            // play is a Burn Clue and is not admitted by this fallback. The
            // giver's own recognition names its kind.
            let Some(reading) = crate::h_group::prospective::prospective_tempo_reading(
                view, profile, target, clue, &touched,
            ) else {
                continue;
            };
            let (kind, purpose) = match reading.reading {
                crate::h_group::facts::TempoReading::Valuable
                | crate::h_group::facts::TempoReading::Stall => {
                    (HGroupMoveKind::TempoClue, CluePurpose::Tempo)
                }
                crate::h_group::facts::TempoReading::ChopMove { .. } => {
                    (HGroupMoveKind::TempoClueChopMove, CluePurpose::Advanced)
                }
            };
            candidates.push(ClueProposal::new(
                action,
                Some(kind),
                ClueValue::new(100 + u16::from(matches!(clue, Clue::Suit(_)))),
                purpose,
                ClueSchedule::new(false, true),
                0,
            ));
        }
    }
    candidates
}

fn has_out_of_order_prompt(view: &PlayerView, gotten: &CardSet) -> bool {
    for action in view.legal_actions() {
        let Action::Clue { target, clue } = action else {
            continue;
        };
        let hand = &view.hands[target.index()];
        let touched = touched_cards(view, target, clue);
        let Some(focus) = hand
            .iter()
            .rev()
            .find(|card| touched.contains(&card.id))
            .map(|card| card.id)
        else {
            continue;
        };
        let Some(focus_identity) = view.identity(focus) else {
            continue;
        };
        let height = view.play_stacks[focus_identity.suit.index()].len();
        if usize::from(focus_identity.rank.number()) != height + 2 {
            continue;
        }
        let expected = focus_identity
            .predecessor()
            .expect("the focus is two ranks above its stack");
        let next = view.current_player.next_player(view.hands.len());
        let prompt_candidates = view.hands[next.index()]
            .iter()
            .rev()
            .filter(|card| gotten.contains(&card.id) && card.clues.allows(expected))
            .collect::<Vec<_>>();
        // Out of order: an earlier candidate the giver sees is unplayable.
        if prompt_candidates
            .iter()
            .any(|card| card.identity == Some(expected))
            && !prompt_reaches(
                &prompt_candidates,
                |card| card.identity == Some(expected),
                |card| {
                    card.identity
                        .is_none_or(|identity| is_playable_now(view, identity))
                },
            )
        {
            return true;
        }
    }
    false
}
