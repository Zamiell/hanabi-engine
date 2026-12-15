use super::super::{
    HGroupIdentityStatus, IdentityClaimRelation, blind_reverse_finesse_is_eligible,
};
use super::{
    Card, CardId, CardSet, Clue, ClueFacts, ConnectionManager, ConventionFacts,
    ConventionKnowledge, HGroupCardInference, HGroupConnection, HGroupConnectionKind,
    HGroupMoveKind, HGroupPlayObligation, HGroupProfile, HGroupRuleId, HGroupState, HistoricalView,
    IdentityClaims, IdentitySet, LogicalDeductions, MaterializedCardFact, ObservedEvent, PlayerId,
    PlayerView, Rank, StackTimeline, chop, elimination_finesse_connection, identity_of,
    is_eventually_useful, is_playable_at, loaded_connection_plan, pending_card_allows_identity,
    replay_identity_is_queued, rule_enabled, was_clued_before,
};
use crate::h_group::knowledge_effects::{
    CardKnowledgeEffect, KnowledgeSource, effects_between, initial_card_inferences,
};

/// Event-sourced compiler for one observer's card knowledge.
///
/// Every semantic mutation is recorded with the event or promise that caused
/// it. The materialized cards exist only as a convenient read model while the
/// program is compiled; they are reproduced by `ConventionKnowledge::project`.
struct OwnerKnowledgeBuilder {
    cards: Vec<HGroupCardInference>,
    effects: Vec<CardKnowledgeEffect>,
}

impl OwnerKnowledgeBuilder {
    fn new(deductions: &LogicalDeductions) -> Self {
        Self {
            cards: initial_card_inferences(deductions),
            effects: Vec::new(),
        }
    }

    fn update(
        &mut self,
        card: CardId,
        source: KnowledgeSource,
        update: impl FnOnce(&mut HGroupCardInference),
    ) {
        let Some(note) = self.cards.iter_mut().find(|note| note.card == card) else {
            return;
        };
        let before = *note;
        update(note);
        self.effects.extend(effects_between(before, *note, source));
    }

    fn finish(self) -> (Vec<HGroupCardInference>, Vec<CardKnowledgeEffect>) {
        (self.cards, self.effects)
    }
}

/// Ordered compiler for owner-relative convention knowledge.
///
/// Each method is one semantic pass. Later passes may refine facts produced
/// by earlier ones, but no pass recognizes clue meaning a second time or
/// mutates the replay. This makes pass ordering explicit without creating a
/// parallel knowledge representation.
struct ConventionKnowledgeCompiler<'a> {
    deductions: &'a LogicalDeductions,
    replay: &'a HGroupState,
    knowledge: OwnerKnowledgeBuilder,
    closure_turn: u32,
}

impl<'a> ConventionKnowledgeCompiler<'a> {
    fn new(deductions: &'a LogicalDeductions, replay: &'a HGroupState) -> Self {
        Self {
            deductions,
            replay,
            knowledge: OwnerKnowledgeBuilder::new(deductions),
            closure_turn: deductions
                .view()
                .history
                .last()
                .map_or(0, |entry| entry.turn),
        }
    }

    /// Folds one clue's convention reading into each card's possible
    /// identities: its focus, the Good Touch collateral, and the cards it
    /// marks as trash.
    #[allow(clippy::too_many_lines)]
    fn apply_clue(&mut self, clue: &crate::HGroupClueInterpretation) {
        let deductions = self.deductions;
        let replay = self.replay;
        let view = deductions.view();
        let knowledge = &mut self.knowledge;
        if replay.signals.has_at_turn(clue.turn, HGroupMoveKind::Burn) {
            // Literal information is already in deductions. A Burn must not
            // replace the previous promise or claim a newly touched identity.
            return;
        }
        let previously_known = knowledge
            .cards
            .iter()
            .filter(|note| {
                note.card != clue.focus
                    && clue.previously_gotten.contains(&note.card)
                    && was_clued_before(view, clue.turn, note.card)
                    && note.identities.len() == 1
            })
            .fold(IdentitySet::default(), |identities, note| {
                identities.union(note.identities)
            });
        // A connector already promised for another clue's focus is reserved
        // for that clue (Good Touch), so a later clue cannot also promise it.
        // User ruling, p4v0s415 #12: Donald's red card is red 4 and Cathy's
        // red 3 is finessed for it, so Donald's 3 cannot be red 3.
        let reserved_by_another_clue = |identity: Card| {
            replay
                .pending_connections
                .iter()
                .any(|connection| connection.focus != clue.focus && connection.expected == identity)
        };
        let clue_stack_heights = StackTimeline::at_clue(clue.turn, clue.stack_heights).heights();
        let first_connector_was_played_before_target = |identity: Card| {
            let player_count = view.hands.len();
            let target_distance =
                (clue.target.index() + player_count - clue.giver.index()) % player_count;
            let target_turn = clue.turn + u32::try_from(target_distance).unwrap_or(u32::MAX);
            let first_missing = usize::from(clue.stack_heights[identity.suit.index()]);
            Rank::ALL.get(first_missing).is_some_and(|rank| {
                let connector = Card::new(identity.suit, *rank);
                view.history.iter().any(|entry| {
                    entry.turn > clue.turn
                        && entry.turn < target_turn
                        && matches!(
                            entry.event,
                            ObservedEvent::Played {
                                identity,
                                successful: true,
                                ..
                            } if identity == connector
                        )
                })
            })
        };
        let has_existing_prompt_for_delayed_identity = clue.clue == Clue::Rank(Rank::Two)
            && clue.play_identities.iter().any(|identity| {
                let height = usize::from(clue.stack_heights[identity.suit.index()]);
                let rank = usize::from(identity.rank.number());
                if rank <= height + 1 || height >= Rank::ALL.len() {
                    return false;
                }
                let connector = Card::new(identity.suit, Rank::ALL[height]);
                clue.previously_gotten.iter().any(|prior| {
                    knowledge
                        .cards
                        .iter()
                        .find(|card| card.card == *prior)
                        .is_some_and(|card| card.identities.contains(connector))
                })
            });
        let resolved_bluff = replay.signals.of_kind(HGroupMoveKind::Bluff).any(|signal| {
            signal.cards.len() >= 2
                && signal.turn >= clue.turn
                && signal.cards.last() == Some(&clue.focus)
        });
        if !replay.cards.invalidated_focuses.contains(&clue.focus) {
            let source = if resolved_bluff
                || replay
                    .signals
                    .has_at_turn(clue.turn, HGroupMoveKind::FixClue)
            {
                KnowledgeSource::Reinterpretation(clue.turn)
            } else {
                KnowledgeSource::Clue(clue.turn)
            };
            knowledge.update(clue.focus, source, |card| {
                card.identity_status = HGroupIdentityStatus::Settled;
                if resolved_bluff {
                    let targets =
                        card.identities
                            .iter()
                            .filter(|identity| {
                                crate::h_group::bluff::bluff_target_kind_at(
                                    clue.stack_heights,
                                    clue.clue,
                                    *identity,
                                )
                                .is_some()
                                    || crate::h_group::bluff::bluff_through_clued_cards(
                                        usize::from(clue.stack_heights[identity.suit.index()]),
                                        *identity,
                                        |needed| {
                                            clue.previously_gotten.iter().any(|prior| {
                                                crate::h_group::bluff::connector_identity_before(
                                                    view,
                                                    &replay.cards.facts,
                                                    *prior,
                                                    clue.turn,
                                                )
                                                .or_else(|| {
                                                    crate::h_group::bluff::literal_identity_through(
                                                        view, *prior, clue.turn,
                                                    )
                                                }) == Some(needed)
                                            })
                                        },
                                    )
                            })
                            .collect::<IdentitySet>();
                    if !targets.is_empty() {
                        card.identities = targets;
                    }
                    card.saved = false;
                } else {
                    let clue_time = clue.play_identities.union(clue.save_identities);
                    // A Play promise is fixed at clue time. When a matching copy
                    // reaches the stack later, the old focus becomes known trash;
                    // it does not silently migrate to the next still-live rank.
                    // Only an explicit Fix may reinterpret that promise.
                    let direct_at_clue =
                        identities_at_distance_at(card.identities, clue_stack_heights, 0);
                    let delayed_plan = !clue.play_identities.is_empty()
                        && clue.play_identities.iter().all(|identity| {
                            identity.rank.number() > clue.stack_heights[identity.suit.index()] + 1
                        });
                    let focus_has_active_connection = replay
                        .pending_connections
                        .iter()
                        .any(|connection| connection.focus == clue.focus);
                    let loaded_color_clue_remains_ambiguous = matches!(clue.clue, Clue::Suit(_))
                        && replay.pending_connections.actor_had_pending_before(
                            clue.target,
                            clue.turn,
                            clue.focus,
                        );
                    // An unproven external Finesse is a live alternative,
                    // not an inefficient route through the clue's collateral.
                    // https://hanabi.github.io/level-2/#reverse-finesses
                    let external_finesse_remains_live = clue.hypotheses.iter().any(|hypothesis| {
                        hypothesis.connection_steps.iter().any(|step| {
                            (step.actor.index() + view.hands.len() - clue.giver.index())
                                % view.hands.len()
                                > (clue.target.index() + view.hands.len() - clue.giver.index())
                                    % view.hands.len()
                                && step.kind == super::super::HGroupConnectionKind::Finesse
                                && usize::from(step.expected.rank.number())
                                    > view.play_stacks[step.expected.suit.index()].len()
                                && step.cards.iter().any(|card| {
                                    !clue.touched.contains(card)
                                        && view.hands[step.actor.index()]
                                            .iter()
                                            .any(|held| held.id == *card)
                                })
                        })
                    });
                    let delayed_plan_was_demonstrated =
                        clue.play_identities.iter().any(|identity| {
                            if view.play_stacks[identity.suit.index()].len()
                                > usize::from(clue.stack_heights[identity.suit.index()])
                            {
                                return true;
                            }
                            let Some(previous) = identity.rank.index().checked_sub(1) else {
                                return false;
                            };
                            replay.pending_connections.identity_was_demonstrated_after(
                                Card::new(identity.suit, Rank::ALL[previous]),
                                clue.turn,
                            )
                        });
                    // A queued clue can have a delayed strategic plan while
                    // the recipient provisionally writes its direct meaning.
                    // Keep those two facts separate until a post-clue blind
                    // play (or a later Fix) demonstrates the delayed branch.
                    // Do not manufacture a direct branch that the canonical
                    // clue interpretation already eliminated through Good
                    // Touch. In the expert yellow line, Donald's demonstrated
                    // Layered Finesse owns yellow 1 and Alice owns yellow 2, so
                    // Cathy's newly focused yellow card is immediately yellow
                    // 3 rather than a provisional yellow 1.
                    let direct_interpretation_is_live = !direct_at_clue
                        .intersection(clue.focus_identities)
                        .is_empty();
                    let provisional_direct = matches!(clue.clue, Clue::Suit(_))
                        && delayed_plan
                        && !focus_has_active_connection
                        && !delayed_plan_was_demonstrated
                        && direct_interpretation_is_live
                        && !direct_at_clue.is_empty();
                    let mut narrowed = if provisional_direct {
                        direct_at_clue
                    } else {
                        card.identities.intersection(clue_time)
                    };
                    card.identity_status = if provisional_direct {
                        HGroupIdentityStatus::Provisional
                    } else {
                        HGroupIdentityStatus::Settled
                    };
                    if let Some(promised) = replay
                        .pending_connections
                        .demonstrated_focus_identity(clue.focus)
                    {
                        let demonstrated = narrowed.intersection(IdentitySet::singleton(promised));
                        if !demonstrated.is_empty() {
                            narrowed = demonstrated;
                        }
                    } else if !clue.play_identities.is_empty()
                        && clue.save_identities.is_empty()
                        && ![
                            HGroupMoveKind::Prompt,
                            HGroupMoveKind::Finesse,
                            HGroupMoveKind::LayeredFinesse,
                        ]
                        .into_iter()
                        .any(|kind| {
                            replay
                                .signals
                                .at_turn(clue.turn, kind)
                                .any(|signal| !signal.cards.contains(&clue.focus))
                        })
                    {
                        let active_focus_connection = replay
                            .pending_connections
                            .iter()
                            .any(|connection| connection.focus == clue.focus);
                        let demonstrated_queued_identity = narrowed
                            .iter()
                            .filter(|identity| {
                                let rank = usize::from(identity.rank.number());
                                if rank <= 1 || reserved_by_another_clue(*identity) {
                                    return false;
                                }
                                replay.pending_connections.identity_was_demonstrated_after(
                                    Card::new(identity.suit, Rank::ALL[rank - 2]),
                                    clue.turn,
                                ) || first_connector_was_played_before_target(*identity)
                            })
                            .collect::<IdentitySet>();
                        let has_queued_delayed_identity = narrowed.iter().any(|identity| {
                            let height = usize::from(clue.stack_heights[identity.suit.index()]);
                            let rank = usize::from(identity.rank.number());
                            rank > height + 1
                                && ((height + 1)..rank).all(|needed_rank| {
                                    replay_identity_is_queued(
                                        view,
                                        replay,
                                        Card::new(identity.suit, Rank::ALL[needed_rank - 1]),
                                    )
                                })
                        });
                        let queued_interpretation_is_live = has_queued_delayed_identity
                            && (!matches!(clue.clue, Clue::Suit(_)) || active_focus_connection);
                        let direct_focus_is_live = !direct_at_clue
                            .intersection(clue.focus_identities)
                            .is_empty();
                        if !demonstrated_queued_identity.is_empty() && !direct_focus_is_live {
                            narrowed = demonstrated_queued_identity;
                        } else if !queued_interpretation_is_live
                            // A completed connector still supports the delayed
                            // alternative. Resolving its obligation must not
                            // turn an ambiguous clue into a direct-only clue.
                            && demonstrated_queued_identity.is_empty()
                            && !has_existing_prompt_for_delayed_identity
                            && !loaded_color_clue_remains_ambiguous
                            && !external_finesse_remains_live
                        {
                            // A direct Play promise is fixed at clue time. A
                            // lower card demonstrated later cannot migrate an
                            // already-settled direct focus to a delayed suit.
                            let direct = identities_at_distance_at(narrowed, clue.stack_heights, 0);
                            if !direct.is_empty() {
                                narrowed = direct;
                            }
                        }
                    }
                    if clue.play_identities.len() > 1 {
                        // An ambiguous delayed Play clue is conditional on its
                        // connector. Once the lower candidate has actually
                        // reached the stack, the still-live alternative is the
                        // focus identity. Treating the per-card clue note as an
                        // independent fact forgot that implication as soon as
                        // the connection obligation resolved.
                        let live = narrowed
                            .iter()
                            .filter(|identity| {
                                identity.rank.number()
                                    > u8::try_from(view.play_stacks[identity.suit.index()].len())
                                        .expect("a standard stack has at most five cards")
                            })
                            .collect::<IdentitySet>();
                        if !live.is_empty() {
                            narrowed = live;
                        }
                    }
                    // Clarity cannot assign the focus an identity already
                    // known on another clued card. Owner-visible promises
                    // matter here even though the owner cannot see that card.
                    // https://hanabi.github.io/level-1/#good-touch-principle
                    if matches!(clue.clue, Clue::Suit(_))
                        && clue.touched.len() > 1
                        && narrowed.len() > 1
                        && !replay
                            .signals
                            .has_at_turn(clue.turn, HGroupMoveKind::FixClue)
                        && !replay
                            .signals
                            .has_at_turn(clue.turn, HGroupMoveKind::Duplication)
                    {
                        let nonduplicating = narrowed.without(previously_known);
                        if !nonduplicating.is_empty() {
                            narrowed = nonduplicating;
                        }
                    }
                    if matches!(clue.clue, Clue::Suit(_))
                        && clue.touched.len() > 1
                        && narrowed.len() > 1
                    {
                        // Clarity assigns the focus the earliest identity
                        // reachable without using another card touched by the
                        // same clue as a connector. Otherwise a loaded color
                        // clue can needlessly route through its older touched
                        // card. In p4v0s415, the queued purple 2 and 3 reach
                        // the focused purple 4; the older card is purple 5.
                        // https://hanabi.github.io/level-6/#clarity-principle-part-1
                        let external_gotten = clue
                            .previously_gotten
                            .iter()
                            .copied()
                            .filter(|card| !clue.touched.contains(card))
                            .collect::<CardSet>();
                        let direct = narrowed
                            .iter()
                            .filter(|identity| {
                                convention_playable(view, &external_gotten, clue.focus, *identity)
                            })
                            .collect::<IdentitySet>();
                        if !direct.is_empty() && !external_finesse_remains_live {
                            // Clarity compares ways to establish a play; it
                            // cannot disprove an independently valid Save.
                            // Preserve surviving Save identities, not ones
                            // already eliminated by observation/Good Touch.
                            // https://hanabi.github.io/beginner/clue-interpretation/#clue-interpretation-algorithm
                            narrowed = direct.union(narrowed.intersection(clue.save_identities));
                        }
                    }
                    if !narrowed.is_empty() {
                        card.identities = narrowed;
                    }
                    card.saved |= !card
                        .identities
                        .intersection(clue.save_identities)
                        .is_empty();
                }
            });
        }
        let intentionally_duplicates = [HGroupMoveKind::FixClue, HGroupMoveKind::Duplication]
            .into_iter()
            .any(|kind| replay.signals.has_at_turn(clue.turn, kind));
        let clarity_resolved_focus = matches!(clue.clue, Clue::Suit(_))
            && clue.touched.len() > 1
            && clue.focus_identities.len() > 1;
        let effective_focus_identities = if clarity_resolved_focus || resolved_bluff {
            knowledge
                .cards
                .iter()
                .find(|card| card.card == clue.focus)
                .map_or(clue.focus_identities, |card| card.identities)
        } else {
            clue.focus_identities
        };
        if !intentionally_duplicates && effective_focus_identities.len() == 1 {
            for previous in &clue.previously_gotten {
                // Good Touch narrows identities only on cards that already
                // carry physical clue information. A Layered Finesse reserves
                // conditional suffix cards, but that reservation does not turn
                // those ordinary unclued cards into Good-Touch subjects.
                if !was_clued_before(view, clue.turn, *previous) {
                    continue;
                }
                let Some(card) = knowledge.cards.iter().find(|card| card.card == *previous) else {
                    continue;
                };
                if clue.giver == view.observer && card.identities.len() > 1 {
                    // A clue giver cannot use the hidden identity of their
                    // own ambiguous card to retroactively apply Good Touch.
                    // Only an exact note makes a duplicate intentional from
                    // the giver's perspective.
                    continue;
                }
                let narrowed = card.identities.without(effective_focus_identities);
                knowledge.update(*previous, KnowledgeSource::Clue(clue.turn), |card| {
                    if !narrowed.is_empty() {
                        card.identities = narrowed;
                    }
                });
            }
        }
        // Peers touched by the same clue must narrow simultaneously. A
        // singleton derived while processing one collateral card cannot
        // exclude that identity from the next merely because of vector order.
        // In the reviewed p4v0s415 line both purples become possible p4s;
        // ordinary leftmost play order resolves the remaining duplication.
        let before_collateral = knowledge.cards.clone();
        for (non_focus, good_touch) in &clue.non_focus_identities {
            // A resolved Bluff replaces the provisional focus. Its former
            // singleton cannot continue excluding that identity from collateral.
            let good_touch = if resolved_bluff {
                IdentitySet::all()
            } else {
                *good_touch
            };
            let convention_dupes = before_collateral
                .iter()
                .filter(|other| other.card != *non_focus && other.identities.len() == 1)
                .fold(IdentitySet::default(), |duplicates, other| {
                    duplicates.union(other.identities)
                });
            if let Some(card) = knowledge.cards.iter().find(|card| card.card == *non_focus) {
                // Good Touch is a continuing promise that the non-focus card
                // will eventually play, not a mask frozen at clue time. As
                // the stack advances, identities that have become trash fall
                // away, and completed Prompt/Finesse identities remain claimed
                // by the cards that demonstrated them. This is how an older
                // touched Purple card becomes the Purple 5 automatically after
                // the promised Purple 4 plays.
                let still_useful = good_touch
                    .iter()
                    .filter(|identity| is_eventually_useful(view, *identity))
                    .collect::<IdentitySet>();
                let narrowed = card
                    .identities
                    .intersection(still_useful.without(convention_dupes));
                knowledge.update(*non_focus, KnowledgeSource::Clue(clue.turn), |card| {
                    if !narrowed.is_empty() {
                        card.identities = narrowed;
                    }
                });
            }
        }
        for (non_focus, trash) in &clue.non_focus_trash_identities {
            if let Some(card) = knowledge.cards.iter().find(|card| card.card == *non_focus) {
                let narrowed = card.identities.intersection(*trash);
                knowledge.update(*non_focus, KnowledgeSource::Clue(clue.turn), |card| {
                    if !narrowed.is_empty() {
                        card.identities = narrowed;
                    }
                });
            }
        }
    }

    fn apply_replay_closure(&mut self) {
        for card in self.knowledge.cards.clone() {
            let excluded = self.replay.cards.facts.excluded_identities(card.card);
            self.knowledge.update(
                card.card,
                KnowledgeSource::ReplayClosure(self.closure_turn),
                |note| {
                    let narrowed = note.identities.without(excluded);
                    if !narrowed.is_empty() {
                        note.identities = narrowed;
                    }
                },
            );
        }
    }

    /// Applies Good Touch from identities that have become exact through a
    /// direct Play clue or a demonstrated connection.
    ///
    /// <https://hanabi.github.io/level-1/#good-touch-principle>
    fn apply_established_good_touch(&mut self) {
        let view = self.deductions.view();
        for claim in self
            .replay
            .cards
            .facts
            .identity_claims()
            .iter()
            .filter(|claim| {
                let connection_was_demonstrated = claim.cards.iter().any(|claimed| {
                    view.history.iter().any(|entry| {
                        matches!(
                            entry.event,
                            ObservedEvent::Played {
                                card,
                                identity,
                                successful: true,
                                ..
                            } if card == *claimed && identity == claim.identity
                        )
                    })
                });
                claim.relation == IdentityClaimRelation::Each
                    && (claim.source == HGroupMoveKind::PlayClue || connection_was_demonstrated)
                    && matches!(
                        claim.source,
                        HGroupMoveKind::PlayClue
                            | HGroupMoveKind::Prompt
                            | HGroupMoveKind::Finesse
                            | HGroupMoveKind::ReverseFinesse
                            | HGroupMoveKind::SelfFinesse
                            | HGroupMoveKind::LayeredFinesse
                            | HGroupMoveKind::HiddenFinesse
                            | HGroupMoveKind::ClandestineFinesse
                            | HGroupMoveKind::QueuedFinesse
                            | HGroupMoveKind::AmbiguousFinesse
                            // A resolved Bluff has a demonstrated physical
                            // identity too. Excluding it here left older
                            // touched cards as possible duplicates (p4v0s1
                            // turn 23: Cathy's {r2,g2} after playing g2).
                            | HGroupMoveKind::Bluff
                    )
            })
        {
            let claimed = IdentitySet::singleton(claim.identity);
            for card in self.knowledge.cards.clone() {
                if claim.cards.contains(&card.card)
                    || !was_clued_before(view, claim.turn, card.card)
                {
                    continue;
                }
                let narrowed = card.identities.without(claimed);
                if narrowed.is_empty() || narrowed == card.identities {
                    continue;
                }
                self.knowledge
                    .update(card.card, KnowledgeSource::Clue(claim.turn), |card| {
                        card.identities = narrowed;
                    });
            }
        }
    }

    /// Applies Good Touch from live connection promises. These claims remain
    /// relational until demonstrated and therefore cannot be flattened into
    /// an unconditional per-card identity.
    ///
    /// <https://hanabi.github.io/level-1/#good-touch-principle>
    fn apply_promised_good_touch(&mut self) {
        for pending in self.replay.pending_connections.iter() {
            if !self
                .replay
                .pending_connections
                .promise_was_demonstrated_after(pending.promise, 0)
            {
                continue;
            }
            let claimed = IdentitySet::singleton(pending.expected);
            for card in self.knowledge.cards.clone() {
                if card.card == pending.focus
                    || pending.cards.contains(&card.card)
                    || !self.replay.cards.explicitly_clued.contains(&card.card)
                {
                    continue;
                }
                let narrowed = card.identities.without(claimed);
                if narrowed.is_empty() || narrowed == card.identities {
                    continue;
                }
                let turn = self
                    .replay
                    .pending_connections
                    .provenance(pending.promise)
                    .map_or(self.closure_turn, |origin| origin.created_turn);
                self.knowledge
                    .update(card.card, KnowledgeSource::Clue(turn), |card| {
                        card.identities = narrowed;
                    });
            }
        }
    }

    /// <https://hanabi.github.io/level-10/#the-gentlemans-discard-gd>
    /// <https://hanabi.github.io/level-10/#the-baton-discard-bd>
    /// <https://hanabi.github.io/level-8/#the-distribution-clue>
    /// Distribution intentionally duplicates a queued play, so its exact
    /// promise must survive ordinary Good Touch duplicate elimination.
    /// Demonstrated Context reinterpretations (including a resolved 4 Charm)
    /// likewise replace the old provisional identity in the owner's read model.
    /// <https://hanabi.github.io/level-23/#the-4-charm>
    fn apply_exact_reinterpretations(&mut self) {
        for claim in self
            .replay
            .cards
            .facts
            .identity_claims()
            .iter()
            .filter(|claim| {
                claim.relation == IdentityClaimRelation::Each
                    && matches!(
                        claim.source,
                        HGroupMoveKind::TransferDiscard
                            | HGroupMoveKind::Context
                            | HGroupMoveKind::GentlemansDiscard
                            | HGroupMoveKind::LayeredGentlemansDiscard
                            | HGroupMoveKind::BatonDiscard
                            | HGroupMoveKind::DistributionClue
                    )
            })
        {
            for card in claim.cards.iter().copied() {
                if self
                    .deductions
                    .possible_identities(card)
                    .is_none_or(|logical| !logical.contains(claim.identity))
                {
                    continue;
                }
                self.knowledge.update(
                    card,
                    KnowledgeSource::Reinterpretation(claim.turn),
                    |card| card.identities = IdentitySet::singleton(claim.identity),
                );
            }
        }
    }

    /// A Sarcastic Discard explicitly corrects an earlier duplicated touch.
    /// Restore the transferred identity as a possibility on each matching
    /// clued slot; the existing `OneOf` claim, not marginal notes, says that
    /// exactly one of those slots holds the remaining copy.
    /// <https://hanabi.github.io/level-3/#the-sarcastic-discard-sd>
    fn apply_ambiguous_sarcastic_transfers(&mut self) {
        for claim in self
            .replay
            .cards
            .facts
            .identity_claims()
            .iter()
            .filter(|claim| {
                claim.source == HGroupMoveKind::SarcasticDiscard
                    && claim.relation == IdentityClaimRelation::OneOf
            })
        {
            for card in &claim.cards {
                if self
                    .deductions
                    .possible_identities(*card)
                    .is_some_and(|logical| logical.contains(claim.identity))
                {
                    self.knowledge.update(
                        *card,
                        KnowledgeSource::Reinterpretation(claim.turn),
                        |note| {
                            note.identities = note
                                .identities
                                .union(IdentitySet::singleton(claim.identity));
                        },
                    );
                }
            }
        }
    }

    /// Extended Finesse recognition gives its original focus a persistent
    /// exact promise, including when its chain needs no Lie Component. The
    /// connection may finish before the focus is due, so the promise cannot
    /// live only on the pending connection.
    ///
    /// <https://hanabi.github.io/extras/special-finesses/#finesses-with-a-lie-component>
    fn apply_lie_component_focus_claims(&mut self) {
        for claim in self
            .replay
            .cards
            .facts
            .identity_claims()
            .iter()
            .filter(|claim| {
                (claim.source == HGroupMoveKind::LieComponentFinesse
                    || (claim.source == HGroupMoveKind::PlayClue
                        && self.replay.clues.iter().any(|clue| {
                            clue.turn == claim.turn
                                && clue.kind == crate::HGroupClueKind::Unrecognized
                                && claim.cards == [clue.focus]
                        })))
                    && claim.relation == IdentityClaimRelation::Each
            })
        {
            for card in claim.cards.iter().copied() {
                let is_original_focus = self
                    .replay
                    .clues
                    .iter()
                    .any(|clue| clue.focus == card && clue.clue.matches(claim.identity));
                if !is_original_focus
                    || self
                        .deductions
                        .possible_identities(card)
                        .is_none_or(|logical| !logical.contains(claim.identity))
                {
                    continue;
                }
                self.knowledge.update(
                    card,
                    KnowledgeSource::Reinterpretation(claim.turn),
                    |card| card.identities = IdentitySet::singleton(claim.identity),
                );
            }
        }
    }

    /// Two immediate blind plays discharge the apparent Finesse. Reopen the
    /// provisional direct/single-Bluff note before ordinary owner-relative
    /// Good Touch closure. Do not copy the visible focus's actual identity:
    /// observers can retain different superpositions after the demonstration.
    /// <https://hanabi.github.io/level-15/#the-double-bluff>
    fn apply_resolved_double_bluffs(&mut self) {
        for clue in &self.replay.clues {
            let demonstrated = self
                .replay
                .signals
                .of_kind(HGroupMoveKind::DoubleBluff)
                .any(|signal| {
                    signal.turn == clue.turn + 2
                        && signal.cards.len() == 3
                        && signal.cards.last() == Some(&clue.focus)
                });
            if !demonstrated
                || self
                    .replay
                    .clues
                    .iter()
                    .any(|later| later.turn > clue.turn + 2 && later.touched.contains(&clue.focus))
            {
                continue;
            }
            let Some(logical) = self.deductions.possible_identities(clue.focus) else {
                continue;
            };
            let identities = logical
                .iter()
                .filter(|identity| {
                    clue.clue.matches(*identity)
                        && identity.rank.number() > clue.stack_heights[identity.suit.index()] + 1
                })
                .collect::<IdentitySet>();
            let view = self.deductions.view();
            let mut discarded = [0; 25];
            for (_, identity) in &view.discard_pile {
                discarded[identity.index()] += 1;
            }
            let identities = snapshot_good_touch_identities(
                clue.focus,
                identities,
                view,
                &self.replay.hands,
                &self.replay.cards.explicitly_clued,
                std::array::from_fn(|suit| {
                    u8::try_from(view.play_stacks[suit].len()).expect("standard stack")
                }),
                discarded,
            );
            if !identities.is_empty() {
                self.knowledge.update(
                    clue.focus,
                    KnowledgeSource::Reinterpretation(clue.turn + 2),
                    |note| {
                        note.identities = identities;
                        note.promised_identity = None;
                        note.identity_status = HGroupIdentityStatus::Settled;
                    },
                );
            }
        }
    }

    /// <https://hanabi.github.io/level-16/#the-5-color-ejection-5ce>
    /// A Discharge teaches that its focus is trash. This knowledge survives
    /// the Unnecessary Trash Push temporarily superseding the discard action.
    /// <https://hanabi.github.io/level-16/#the-unknown-trash-discharge-1-for-1-form-utd>
    fn apply_resolved_discharge_trash(&mut self) {
        let view = self.deductions.view();
        for signal in self
            .replay
            .signals
            .of_kind(HGroupMoveKind::UnknownTrashDischarge)
        {
            let Some(origin) = self.replay.clues.iter().rev().find(|clue| {
                (clue.turn == signal.turn || clue.turn.saturating_add(1) == signal.turn)
                    && signal.cards.contains(&clue.focus)
                    && clue.target == view.observer
            }) else {
                continue;
            };
            let Some(literal) = self.deductions.possible_identities(origin.focus) else {
                continue;
            };
            let trash = literal
                .iter()
                .filter(|identity| !is_eventually_useful(view, *identity))
                .collect::<IdentitySet>();
            if trash.is_empty() {
                continue;
            }
            self.knowledge.update(
                origin.focus,
                KnowledgeSource::Reinterpretation(signal.turn),
                |note| {
                    note.identities = trash;
                    note.promised_identity = None;
                    note.identity_status = HGroupIdentityStatus::Settled;
                    note.play_obligation = None;
                    note.focused = false;
                },
            );
        }
    }

    fn apply_resolved_ejections(&mut self) {
        for card in self.knowledge.cards.clone() {
            let Some(identity) = self
                .replay
                .cards
                .facts
                .identity_claims()
                .iter()
                .rev()
                .find(|claim| {
                    claim.source == HGroupMoveKind::FiveColorEjection && claim.cards == [card.card]
                })
                .map(|claim| claim.identity)
            else {
                continue;
            };
            if self
                .deductions
                .possible_identities(card.card)
                .is_none_or(|logical| !logical.contains(identity))
            {
                continue;
            }
            self.knowledge.update(
                card.card,
                KnowledgeSource::Reinterpretation(self.closure_turn),
                |card| card.identities = IdentitySet::singleton(identity),
            );
        }
    }

    fn apply_current_focus(&mut self) {
        let view = self.deductions.view();
        let active_focus = view.history.last().and_then(|entry| {
            matches!(&entry.event, ObservedEvent::Clued { .. })
                .then(|| {
                    self.replay
                        .clues
                        .iter()
                        .rev()
                        .find(|clue| clue.turn == entry.turn)
                        .map(|clue| clue.focus)
                })
                .flatten()
        });
        if let Some(active_focus) = active_focus {
            let turn = view.history.last().map_or(view.turn, |entry| entry.turn);
            self.knowledge
                .update(active_focus, KnowledgeSource::CurrentFocus(turn), |card| {
                    card.focused = true;
                });
        }
    }

    fn apply_connection_promises(&mut self) {
        self.apply_queued_connection_promises();
        self.apply_active_connection_promises();
    }

    fn apply_queued_connection_promises(&mut self) {
        let view = self.deductions.view();

        // Deterministic later steps are epistemic promises immediately, but
        // only the active head receives an action obligation.
        for pending in self.replay.pending_connections.iter().filter(|pending| {
            pending.actor == view.observer
                && (pending.cards.len() == 1 || !self.replay.pending_connections.is_active(pending))
        }) {
            let Some(pending_card) = pending.cards.first().copied() else {
                continue;
            };
            let conflicting_promise = self.replay.pending_connections.iter().any(|other| {
                other.actor == view.observer
                    && other.cards.first() == Some(&pending_card)
                    && other.expected != pending.expected
            });
            if conflicting_promise {
                continue;
            }
            let Some(card) = self
                .knowledge
                .cards
                .iter()
                .find(|card| card.card == pending_card)
            else {
                continue;
            };
            let current_identities = card.identities;
            if pending.cards.len() == 1 {
                let narrowed =
                    current_identities.intersection(IdentitySet::singleton(pending.expected));
                if narrowed.is_empty() {
                    continue;
                }
            }
            let turn = self
                .replay
                .pending_connections
                .provenance(pending.promise)
                .map_or(view.turn, |origin| origin.created_turn);
            self.knowledge.update(
                pending_card,
                KnowledgeSource::Promise {
                    id: pending.promise,
                    turn,
                },
                |card| {
                    if pending.cards.len() == 1 {
                        card.identities = current_identities
                            .intersection(IdentitySet::singleton(pending.expected));
                    }
                    card.promised_identity = Some(pending.expected);
                    card.finessed = pending.kind == HGroupConnectionKind::Finesse;
                },
            );
        }
    }

    fn apply_active_connection_promises(&mut self) {
        let view = self.deductions.view();
        let observer_turn_stack_heights =
            StackTimeline::before_player_turn(view, self.replay, view.observer).heights();
        for pending in self.replay.pending_connections.iter().filter(|pending| {
            pending.actor == view.observer && self.replay.pending_connections.is_active(pending)
        }) {
            let Some(pending_card) = pending.cards.iter().find(|card| {
                crate::h_group::model::connection_candidate_is_eligible(
                    pending.kind,
                    pending.expected,
                    **card,
                    &pending.cards,
                    &self.knowledge.cards,
                    self.deductions,
                )
            }) else {
                continue;
            };
            let Some(card) = self
                .knowledge
                .cards
                .iter()
                .find(|card| card.card == *pending_card)
            else {
                continue;
            };
            let expected = IdentitySet::singleton(pending.expected);
            let allowed = if pending.cards.len() == 1 {
                expected
            } else {
                let claims = IdentityClaims::new(view, self.replay);
                let unclaimed_playables =
                    identities_at_distance_at(card.identities, observer_turn_stack_heights, 0)
                        .iter()
                        .filter(|identity| !claims.identity_claimed_elsewhere(card.card, *identity))
                        .collect::<IdentitySet>();
                expected.union(unclaimed_playables)
            };
            let narrowed = card.identities.intersection(allowed);
            let turn = self
                .replay
                .pending_connections
                .provenance(pending.promise)
                .map_or(view.turn, |origin| origin.created_turn);
            self.knowledge.update(
                *pending_card,
                KnowledgeSource::Promise {
                    id: pending.promise,
                    turn,
                },
                |card| {
                    if !narrowed.is_empty() {
                        card.identities = narrowed;
                    }
                    card.promised_identity = Some(pending.expected);
                    if self
                        .replay
                        .is_exact_transfer(*pending_card, pending.expected)
                    {
                        card.finessed = false;
                        card.play_obligation = None;
                    } else {
                        card.finessed = pending.kind == HGroupConnectionKind::Finesse;
                        card.play_obligation = Some(HGroupPlayObligation::Connection(pending.kind));
                    }
                },
            );
        }
    }

    fn apply_forced_plays(&mut self) {
        let view = self.deductions.view();
        for forced in &self.replay.cards.forced_playable {
            let Some(card) = self
                .knowledge
                .cards
                .iter()
                .find(|card| card.card == *forced)
            else {
                continue;
            };
            let claims = IdentityClaims::new(view, self.replay);
            let bluff_play = self.replay.signals.iter().any(|signal| {
                signal.kind == HGroupMoveKind::Bluff
                    && signal.target == Some(view.observer)
                    && signal.cards.first() == Some(forced)
            });
            let playable = identities_at_distance(card.identities, view, 0)
                .iter()
                // A Bluff can spend another copy of a secured playable
                // card. Its blind card was not newly touched by a clue.
                // https://hanabi.github.io/level-13/#the-3-bluff
                .filter(|identity| {
                    bluff_play || !claims.identity_claimed_elsewhere(card.card, *identity)
                })
                .collect::<IdentitySet>();
            let turn = self
                .replay
                .transitions
                .iter()
                .rev()
                .find(|transition| {
                    transition.delta.card_changes.iter().any(|change| {
                        change.card == *forced
                            && change.fact == MaterializedCardFact::ForcedPlayable
                    })
                })
                .map_or(view.turn, |transition| transition.turn);
            self.knowledge
                .update(*forced, KnowledgeSource::ForcedPlay(turn), |card| {
                    if !playable.is_empty() {
                        card.identities = playable;
                    }
                    card.play_obligation = Some(HGroupPlayObligation::Forced);
                });
        }
    }

    /// A Hard 3 Self-Bluff can remain superposed with a Double Finesse.
    /// If every interpretation starts with the same safe slot, ambiguity in
    /// the second connector does not remove that immediate obligation.
    fn apply_shared_three_bluff_response(&mut self) {
        let view = self.deductions.view();
        for clue in &self.replay.clues {
            if clue.turn + 1 != view.turn
                || clue.target != view.observer
                || clue.clue != Clue::Rank(Rank::Three)
                || super::super::next_player(clue.giver, view.hands.len()) != view.observer
                || clue.kind != super::super::HGroupClueKind::Play
                || clue.focus_identities.is_empty()
            {
                continue;
            }
            let Some(first) = clue
                .hypotheses
                .first()
                .and_then(|h| h.connection_steps.first())
            else {
                continue;
            };
            if first.cards.len() != 1 || first.actor != view.observer {
                continue;
            }
            let card = first.cards[0];
            let mut identities = IdentitySet::from_mask(0);
            let covered = clue
                .focus_identities
                .iter()
                .all(|identity| clue.hypotheses.iter().any(|h| h.focus_identity == identity));
            let complete = covered
                && clue.hypotheses.iter().all(|hypothesis| {
                    let Some(step) = hypothesis.connection_steps.first() else {
                        return false;
                    };
                    if hypothesis.required_fix.is_some()
                        || step.actor != view.observer
                        || step.cards != [card]
                        || step.kind != HGroupConnectionKind::Finesse
                        || !super::super::is_playable_now(view, step.expected)
                    {
                        return false;
                    }
                    identities = identities.union(IdentitySet::singleton(step.expected));
                    true
                });
            if complete {
                self.knowledge
                    .update(card, KnowledgeSource::Clue(clue.turn), |note| {
                        let narrowed = note.identities.intersection(identities);
                        if !narrowed.is_empty() {
                            note.identities = narrowed;
                            note.finessed = true;
                            note.play_obligation = Some(HGroupPlayObligation::Connection(
                                HGroupConnectionKind::Finesse,
                            ));
                        }
                    });
            }
        }
    }

    fn apply_implicit_saves(&mut self) {
        let view = self.deductions.view();
        for (saved, identities) in &self.replay.implicit_saves {
            let Some(card) = self.knowledge.cards.iter().find(|card| card.card == *saved) else {
                continue;
            };
            let narrowed = card.identities.intersection(*identities);
            let turn = self
                .replay
                .clues
                .iter()
                .rev()
                .find(|clue| clue.focus == *saved || clue.new_non_focus.contains(saved))
                .map_or(view.turn, |clue| clue.turn);
            self.knowledge
                .update(*saved, KnowledgeSource::ImplicitSave(turn), |card| {
                    if !narrowed.is_empty() {
                        card.identities = narrowed;
                    }
                    card.saved = true;
                });
        }
    }

    fn finish(self) -> (Vec<HGroupCardInference>, Vec<CardKnowledgeEffect>) {
        self.knowledge.finish()
    }
}

pub(in crate::h_group) fn delayed_focus_identities(
    identities: IdentitySet,
    stack_heights: [u8; 5],
    view: &PlayerView,
    gotten: &CardSet,
    excluded: CardId,
) -> IdentitySet {
    let mask = identities
        .iter()
        .filter(|identity| {
            let height = usize::from(stack_heights[identity.suit.index()]);
            let rank = usize::from(identity.rank.number());
            rank > height + 1
                && ((height + 2)..rank).all(|needed_rank| {
                    let needed = Card::new(identity.suit, Rank::ALL[needed_rank - 1]);
                    view.hands.iter().flatten().any(|card| {
                        card.id != excluded
                            && gotten.contains(&card.id)
                            && card.identity.map_or_else(
                                || card.clues.allows(needed),
                                |actual| actual == needed,
                            )
                    })
                })
        })
        .fold(0, |mask, identity| mask | (1 << identity.index()));
    IdentitySet::from_mask(mask)
}

pub(in crate::h_group) fn find_prompt(
    deductions: &LogicalDeductions,
    explicitly_clued: &CardSet,
    convention_cards: &[HGroupCardInference],
    prefer_convention_identities: bool,
    excluded: CardId,
    connection_identities: IdentitySet,
    focus: CardId,
) -> Option<HGroupConnection> {
    let hand = &deductions.view().hands[deductions.view().observer.index()];
    for card in hand
        .iter()
        .rev()
        .filter(|card| card.id != excluded && explicitly_clued.contains(&card.id))
    {
        let possibilities = if prefer_convention_identities {
            convention_cards
                .iter()
                .find(|note| note.card == card.id)
                .map(|note| note.identities)
                .or_else(|| deductions.possible_identities(card.id))?
        } else {
            deductions.possible_identities(card.id)?
        };
        let matching = possibilities.intersection(connection_identities);
        if matching.is_empty() {
            continue;
        }
        let identity = matching.iter().next()?;
        return Some(HGroupConnection {
            card: card.id,
            identity,
            kind: HGroupConnectionKind::Prompt,
            focus,
        });
    }
    None
}

pub(in crate::h_group) fn identities_at_distance(
    identities: IdentitySet,
    view: &PlayerView,
    distance: u8,
) -> IdentitySet {
    let stack_heights = std::array::from_fn(|index| {
        u8::try_from(view.play_stacks[index].len())
            .expect("a standard stack has at most five cards")
    });
    identities_at_distance_at(identities, stack_heights, distance)
}

pub(in crate::h_group) fn identities_at_distance_at(
    identities: IdentitySet,
    stack_heights: [u8; 5],
    distance: u8,
) -> IdentitySet {
    let mask = identities
        .iter()
        .filter(|identity| {
            let height = stack_heights[identity.suit.index()];
            identity.rank.number() == height + distance + 1
        })
        .fold(0, |mask, identity| mask | (1 << identity.index()));
    IdentitySet::from_mask(mask)
}

fn compile_convention_card_inferences(
    deductions: &LogicalDeductions,
    replay: &HGroupState,
) -> (Vec<HGroupCardInference>, Vec<CardKnowledgeEffect>) {
    let mut compiler = ConventionKnowledgeCompiler::new(deductions, replay);
    compiler.apply_replay_closure();
    for clue in &replay.clues {
        compiler.apply_clue(clue);
    }

    compiler.apply_resolved_double_bluffs();
    compiler.apply_established_good_touch();
    compiler.apply_promised_good_touch();
    compiler.apply_exact_reinterpretations();
    compiler.apply_ambiguous_sarcastic_transfers();
    compiler.apply_lie_component_focus_claims();
    compiler.apply_resolved_ejections();
    compiler.apply_connection_promises();
    compiler.apply_current_focus();
    compiler.apply_forced_plays();
    compiler.apply_shared_three_bluff_response();
    compiler.apply_implicit_saves();
    compiler.apply_resolved_discharge_trash();
    for deduction in &replay.strategic_deductions {
        compiler.knowledge.update(
            deduction.card,
            KnowledgeSource::StrategicChoice(deduction.inferred_turn),
            |note| {
                let narrowed = note.identities.without(deduction.excluded);
                if !narrowed.is_empty() {
                    note.identities = narrowed;
                }
            },
        );
    }
    compiler.finish()
}

/// Compiles convention semantics once into replay-owned typed epistemic
/// effects. This is the only path that derives owner notes from clue history.
pub(in crate::h_group) fn build_convention_knowledge(
    deductions: &LogicalDeductions,
    replay: &HGroupState,
) -> ConventionKnowledge {
    let (projected, effects) = compile_convention_card_inferences(deductions, replay);
    let knowledge = ConventionKnowledge::new(effects);
    debug_assert_eq!(knowledge.project(deductions), projected);
    knowledge
}

/// Pure owner projection over the canonical knowledge program.
pub(in crate::h_group) fn convention_card_inferences(
    deductions: &LogicalDeductions,
    replay: &HGroupState,
) -> Vec<HGroupCardInference> {
    replay.knowledge.project(deductions)
}

pub(in crate::h_group) fn convention_playable(
    view: &PlayerView,
    gotten: &CardSet,
    excluded: CardId,
    identity: Card,
) -> bool {
    let stack_height = view.play_stacks[identity.suit.index()].len();
    let rank = usize::from(identity.rank.number());
    if rank <= stack_height {
        return false;
    }
    ((stack_height + 1)..rank).all(|needed_rank| {
        let needed = Card::new(identity.suit, Rank::ALL[needed_rank - 1]);
        view.hands.iter().flatten().any(|card| {
            card.id != excluded
                && gotten.contains(&card.id)
                && card
                    .identity
                    .map_or_else(|| card.clues.allows(needed), |actual| actual == needed)
        })
    })
}

pub(in crate::h_group) fn two_save_allowed(
    view: &PlayerView,
    focus: CardId,
    identity: Card,
    chops: &[Option<CardId>],
) -> bool {
    let visible_copies = view
        .hands
        .iter()
        .flatten()
        .filter(|card| card.id != focus && card.identity == Some(identity))
        .collect::<Vec<_>>();
    visible_copies.is_empty()
        || visible_copies
            .iter()
            .all(|card| chops.contains(&Some(card.id)))
}

/// The pre-clue position a snapshot reading is judged against: who gave the
/// clue to whom, and what every player had been promised before it.
#[derive(Clone, Copy)]
pub(in crate::h_group) struct SnapshotContext<'a> {
    pub(in crate::h_group) profile: HGroupProfile,
    pub(in crate::h_group) giver: PlayerId,
    pub(in crate::h_group) target: PlayerId,
    pub(in crate::h_group) focus: CardId,
    pub(in crate::h_group) view: &'a PlayerView,
    pub(in crate::h_group) hands: &'a [Vec<CardId>],
    pub(in crate::h_group) facts: &'a [ClueFacts],
    /// The cards that were Promptable before the clue.
    pub(in crate::h_group) gotten: &'a CardSet,
    pub(in crate::h_group) already_playing: &'a CardSet,
    pub(in crate::h_group) pending_connections: &'a ConnectionManager,
    pub(in crate::h_group) convention_facts: &'a ConventionFacts,
    pub(in crate::h_group) chop_moved: &'a CardSet,
    pub(in crate::h_group) stack_heights: [u8; 5],
    pub(in crate::h_group) allow_blind_reverse_empathy: bool,
}

#[allow(clippy::too_many_arguments)]
pub(in crate::h_group) fn snapshot_play_identities(
    cx: &SnapshotContext<'_>,
    identities: IdentitySet,
    historical_turn: u32,
) -> IdentitySet {
    let SnapshotContext {
        profile,
        target,
        focus,
        view,
        hands,
        facts,
        gotten,
        stack_heights,
        ..
    } = *cx;
    // `gotten` must describe the pre-clue Promptable cards. Cards first
    // touched by the clue being interpreted cannot simultaneously serve as
    // lower connectors for its focus: a Prompt must have been clued already.
    // https://hanabi.github.io/level-1/#the-prompt
    // A recipient with no direct-play alternative may supply the one missing
    // connector from their own Finesse Position. This must also survive a
    // nested perspective in which an external player's hand is hidden.
    // https://hanabi.github.io/level-2/#the-self-finesse
    let self_finesse_possible = target == view.observer
        && rule_enabled(profile, HGroupRuleId::BasicMoves)
        && !identities
            .iter()
            .any(|identity| identity.rank.number() == stack_heights[identity.suit.index()] + 1);
    let connected = identities
        .iter()
        .filter(|identity| {
            snapshot_playable(
                cx,
                *identity,
                Some(HistoricalView::new(view, historical_turn)),
            )
        })
        .collect::<IdentitySet>();
    // Prompts take precedence over Finesses, and Occam's Razor prefers the
    // meaning with the fewest blind plays. The Self-Finesse fallback is only
    // for a clue with no otherwise connected meaning (p4v0s1 #28); it must not
    // add a blind-play alternative beside a Prompt such as Donald's clued
    // purple 3 for Bob's 4 in p4v0s1 #17.
    // https://hanabi.github.io/level-1/#the-prompt
    // https://hanabi.github.io/level-15/#interaction-between-bobs-truth-principle-and-occams-razor
    if !connected.is_empty() || !self_finesse_possible {
        return connected;
    }
    let mask = identities
        .iter()
        .filter(|identity| {
            identity.rank.number() == stack_heights[identity.suit.index()] + 2
                && hands[target.index()]
                    .iter()
                    .rev()
                    .copied()
                    .find(|card| *card != focus && !gotten.contains(card))
                    .is_some_and(|card| {
                        facts[card.index()].allows(Card::new(
                            identity.suit,
                            Rank::ALL[usize::from(stack_heights[identity.suit.index()])],
                        ))
                    })
        })
        .fold(0, |mask, identity| mask | (1 << identity.index()));
    IdentitySet::from_mask(mask)
}

#[allow(clippy::too_many_arguments)]
pub(in crate::h_group) fn snapshot_playable(
    cx: &SnapshotContext<'_>,
    identity: Card,
    historical_view: Option<HistoricalView<'_>>,
) -> bool {
    let SnapshotContext {
        profile,
        giver,
        target,
        focus,
        view,
        hands,
        facts,
        gotten,
        already_playing,
        pending_connections,
        convention_facts,
        chop_moved,
        stack_heights,
        ..
    } = *cx;
    let height = usize::from(stack_heights[identity.suit.index()]);
    let rank = usize::from(identity.rank.number());
    if rank <= height {
        return false;
    }
    if rule_enabled(profile, HGroupRuleId::Extras)
        && loaded_connection_plan(
            view,
            Some(hands),
            Some(facts),
            historical_view,
            giver,
            target,
            focus,
            identity,
            gotten,
            already_playing,
            pending_connections,
            stack_heights,
        )
        .is_some()
    {
        return true;
    }
    if rank == height + 1 {
        return true;
    }
    let missing = ((height + 1)..rank)
        .filter_map(|needed_rank| {
            let needed = Card::new(identity.suit, Rank::ALL[needed_rank - 1]);
            let accounted = snapshot_accounted(needed, focus, view, hands, facts, gotten)
                && giver_can_rely_on_connector(cx, needed);
            (!pending_connections.identity_is_queued(needed) && !accounted).then_some(needed)
        })
        .collect::<Vec<_>>();
    if missing.is_empty() {
        return true;
    }
    let [connector] = missing.as_slice() else {
        return false;
    };
    if snapshot_accounted(*connector, focus, view, hands, facts, gotten)
        && giver_can_rely_on_connector(cx, *connector)
    {
        return true;
    }

    snapshot_connection_exists(cx, *connector)
        || (rule_enabled(profile, HGroupRuleId::Elimination)
            && elimination_finesse_connection(
                view,
                hands,
                Some(facts),
                historical_view,
                convention_facts,
                chop_moved,
                focus,
                *connector,
            )
            .is_some())
}

/// A giver can only promise a delayed play through a clued card they know
/// about. Every other player's clued connector is visible to them. One in
/// their own hand counts only when they know what it is: it is already
/// promised to play, a convention fixed its identity, or its clues leave one
/// useful identity they cannot see elsewhere.
///
/// p4v0s3 #20 (user's line): Cathy clues 3 to Alice while holding green 2
/// under a bare 2 clue (red 2, green 2 or blue 2 to her). She cannot be
/// promising green 3 through it, so Alice reads purple 3 and plays it.
fn giver_can_rely_on_connector(cx: &SnapshotContext<'_>, identity: Card) -> bool {
    let SnapshotContext {
        giver,
        focus,
        view,
        hands,
        facts,
        gotten,
        already_playing,
        convention_facts,
        stack_heights,
        ..
    } = *cx;
    if giver == view.observer {
        return true;
    }
    let holders = hands
        .iter()
        .enumerate()
        .flat_map(|(player, hand)| hand.iter().map(move |card| (player, *card)))
        .filter(|(_, card)| {
            *card != focus && gotten.contains(card) && identity_of(view, *card) == Some(identity)
        })
        .collect::<Vec<_>>();
    if holders.is_empty() || holders.iter().any(|(player, _)| *player != giver.index()) {
        return true;
    }
    holders.iter().any(|(_, card)| {
        if already_playing.contains(card)
            || convention_facts.known_identity(*card) == Some(identity)
            // A colour clue on the card came with a play or a delayed play,
            // so its holder tracks it by suit. Only a bare rank clue (a
            // 2 Save, a 5 Save) leaves the suit open.
            || facts[card.index()].has_positive_clue(Clue::Suit(identity.suit))
        {
            return true;
        }
        let mut candidates = IdentitySet::from_mask(facts[card.index()].identity_mask())
            .iter()
            .filter(|candidate| {
                let seen = view
                    .hands
                    .iter()
                    .enumerate()
                    .filter(|(player, _)| *player != giver.index())
                    .flat_map(|(_, hand)| hand.iter())
                    .filter(|held| held.identity == Some(*candidate))
                    .count()
                    + view
                        .discard_pile
                        .iter()
                        .filter(|(_, seen)| seen == candidate)
                        .count();
                candidate.rank.number() > stack_heights[candidate.suit.index()]
                    && seen < usize::from(candidate.rank.copies())
            });
        candidates.next() == Some(identity) && candidates.next().is_none()
    })
}

#[allow(clippy::too_many_arguments)]
pub(in crate::h_group) fn snapshot_connection_exists(
    cx: &SnapshotContext<'_>,
    expected: Card,
) -> bool {
    let SnapshotContext {
        profile,
        giver,
        target,
        focus,
        view,
        hands,
        gotten,
        already_playing,
        stack_heights,
        ..
    } = *cx;
    let first_actor = (giver.index() + 1) % hands.len();
    let ordinary_search_len = if rule_enabled(profile, HGroupRuleId::BasicMoves) {
        (target.index() + hands.len() - first_actor) % hands.len() + 1
    } else {
        1
    };
    // A newly touched delayed focus normally searches only through its
    // recipient. A Level-2 Reverse Finesse is the exception: when the
    // recipient can see the exact connector in a later player's immediate
    // Finesse Position, the connection deliberately wraps past them. Keep
    // this snapshot test aligned with `schedule_connection`; previously only
    // candidate validation knew about this exception, so a clue could be
    // admitted as a Reverse Finesse but replayed as a Stall.
    // Source: https://hanabi.github.io/level-2/#the-reverse-finesse
    let direct_reverse_finesse = rule_enabled(profile, HGroupRuleId::BasicMoves)
        && snapshot_direct_reverse_finesse_exists(
            cx,
            expected,
            first_actor,
            ordinary_search_len,
            rule_enabled(profile, HGroupRuleId::SpecialFinesses),
        );
    let search_len = if direct_reverse_finesse {
        hands.len()
    } else {
        ordinary_search_len
    };
    let player_order = (0..search_len)
        .map(|distance| (first_actor + distance) % hands.len())
        .collect::<Vec<_>>();

    // Prompts take precedence over Finesses even when the prompted player is
    // later in turn order. This is the same ordering used when the connection
    // obligations are materialized by `schedule_connection` below.
    if snapshot_prompt_exists(cx, expected, &player_order) {
        return true;
    }

    let layered = rule_enabled(profile, HGroupRuleId::SpecialFinesses);
    let mut unknown_observer_finesse = false;
    for actor_index in player_order {
        if actor_index == target.index() || actor_index == giver.index() {
            continue;
        }
        let unclued = hands[actor_index]
            .iter()
            .rev()
            .copied()
            .filter(|card| {
                *card != focus && !gotten.contains(card) && !already_playing.contains(card)
            })
            .collect::<Vec<_>>();
        if unclued.is_empty() {
            continue;
        }
        if actor_index == view.observer.index() && giver != view.observer {
            unknown_observer_finesse = true;
            continue;
        }
        let mut simulated = stack_heights;
        for (position, card) in unclued.iter().enumerate() {
            let Some(identity) = identity_of(view, *card) else {
                break;
            };
            if identity == expected {
                if position == 0 || layered {
                    return true;
                }
                break;
            }
            if position > 0 && !layered || !is_playable_at(simulated, identity) {
                break;
            }
            simulated[identity.suit.index()] = identity.rank.number();
        }
    }
    unknown_observer_finesse
}

#[allow(clippy::too_many_arguments)]
fn snapshot_prompt_exists(
    cx: &SnapshotContext<'_>,
    expected: Card,
    player_order: &[usize],
) -> bool {
    let SnapshotContext {
        giver,
        focus,
        view,
        hands,
        facts,
        gotten,
        already_playing,
        pending_connections,
        convention_facts,
        stack_heights,
        ..
    } = *cx;
    let mut unknown_observer_prompt = false;
    for &actor_index in player_order {
        if actor_index == giver.index() {
            continue;
        }
        let candidates = hands[actor_index]
            .iter()
            .rev()
            .copied()
            .filter(|card| {
                *card != focus
                    && gotten.contains(card)
                    && !already_playing.contains(card)
                    && pending_card_allows_identity(
                        pending_connections,
                        convention_facts,
                        *card,
                        expected,
                        stack_heights,
                    )
                    && facts[card.index()].allows(expected)
            })
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            continue;
        }
        if actor_index == view.observer.index() && giver != view.observer {
            unknown_observer_prompt = true;
            continue;
        }
        if candidates
            .iter()
            .position(|card| identity_of(view, *card) == Some(expected))
            .is_some_and(|correct| {
                candidates[..correct].iter().all(|card| {
                    identity_of(view, *card).map_or_else(
                        || {
                            let possibilities =
                                IdentitySet::from_mask(facts[card.index()].identity_mask());
                            !possibilities.is_empty()
                                && possibilities
                                    .iter()
                                    .all(|identity| is_playable_at(stack_heights, identity))
                        },
                        |identity| is_playable_at(stack_heights, identity),
                    )
                })
            })
        {
            return true;
        }
    }
    unknown_observer_prompt
}

#[allow(clippy::too_many_arguments)]
fn snapshot_direct_reverse_finesse_exists(
    cx: &SnapshotContext<'_>,
    expected: Card,
    first_actor: usize,
    ordinary_search_len: usize,
    layered: bool,
) -> bool {
    let SnapshotContext {
        giver,
        target,
        focus,
        view,
        hands,
        facts,
        gotten,
        already_playing,
        stack_heights,
        allow_blind_reverse_empathy,
        ..
    } = *cx;
    let finesse_candidates = (ordinary_search_len..hands.len())
        .filter_map(|distance| {
            let actor_index = (first_actor + distance) % hands.len();
            (actor_index != target.index() && actor_index != giver.index())
                .then(|| {
                    let cards = hands[actor_index]
                        .iter()
                        .rev()
                        .copied()
                        .filter(|card| {
                            *card != focus
                                && !gotten.contains(card)
                                && !already_playing.contains(card)
                        })
                        .collect::<Vec<_>>();
                    (!cards.is_empty()).then_some((actor_index, cards))
                })
                .flatten()
        })
        .collect::<Vec<_>>();
    let visible = finesse_candidates.iter().any(|(actor_index, cards)| {
        let mut simulated = stack_heights;
        cards.iter().enumerate().any(|(position, card)| {
            let identity = identity_of(view, *card).or_else(|| {
                (*actor_index == view.observer.index()
                    && facts[card.index()].identity_mask() == 1 << expected.index())
                .then_some(expected)
            });
            let Some(identity) = identity else {
                return false;
            };
            if identity == expected {
                return position == 0 || layered;
            }
            if !layered || !is_playable_at(simulated, identity) {
                return false;
            }
            simulated[identity.suit.index()] = identity.rank.number();
            false
        })
    });
    visible
        || (blind_reverse_finesse_is_eligible(view, giver, allow_blind_reverse_empathy)
            && finesse_candidates.iter().any(|(actor_index, cards)| {
                cards.first().is_some_and(|card| {
                    *actor_index == view.observer.index() && facts[card.index()].allows(expected)
                })
            }))
}

pub(in crate::h_group) fn snapshot_accounted(
    identity: Card,
    excluded: CardId,
    view: &PlayerView,
    hands: &[Vec<CardId>],
    facts: &[ClueFacts],
    gotten: &CardSet,
) -> bool {
    hands.iter().flatten().copied().any(|card| {
        card != excluded
            && gotten.contains(&card)
            && if hands[view.observer.index()].contains(&card) {
                facts[card.index()].allows(identity)
            } else {
                identity_of(view, card) == Some(identity)
            }
    })
}

#[allow(clippy::too_many_arguments)]
pub(in crate::h_group) fn snapshot_save_identities(
    identities: IdentitySet,
    clue: Clue,
    giver: PlayerId,
    focus: CardId,
    focus_was_chop: bool,
    eight_clue_save: bool,
    view: &PlayerView,
    hands: &[Vec<CardId>],
    gotten: &CardSet,
    _play_identities: IdentitySet,
    stack_heights: [u8; 5],
    discarded: [u8; 25],
) -> IdentitySet {
    if !focus_was_chop && !eight_clue_save {
        return IdentitySet::default();
    }
    let chops = hands
        .iter()
        .map(|hand| chop(hand, gotten))
        .collect::<Vec<_>>();
    let mask = identities
        .iter()
        .filter(|identity| {
            // No Save interpretation can protect a rank already on its stack.
            if identity.rank.number() <= stack_heights[identity.suit.index()] {
                return false;
            }
            if eight_clue_save {
                // The event compiler has already removed secured identities
                // using its historical perspective. Do not consult later
                // revealed faces here to repeat that accounting.
                return true;
            }
            match clue {
                Clue::Rank(Rank::Five) => identity.rank == Rank::Five,
                Clue::Rank(Rank::Two) if identity.rank == Rank::Two => {
                    identity.rank.number() > stack_heights[identity.suit.index()]
                        && snapshot_two_save_allowed(view, hands, giver, focus, *identity, &chops)
                }
                _ => {
                    identity.rank != Rank::Five
                    // A critical card on chop is a Save even when a delayed
                    // finesse line could eventually play it. Only an
                    // immediately playable focus takes Play precedence.
                    && !is_playable_at(stack_heights, *identity)
                    && discarded[identity.index()] + 1 == identity.rank.copies()
                    && !hands.iter().flatten().copied().any(|card| {
                        card != focus && identity_of(view, card) == Some(*identity)
                    })
                }
            }
        })
        .fold(0, |mask, identity| mask | (1 << identity.index()));
    IdentitySet::from_mask(mask)
}

pub(in crate::h_group) fn snapshot_two_save_allowed(
    view: &PlayerView,
    hands: &[Vec<CardId>],
    giver: PlayerId,
    focus: CardId,
    identity: Card,
    chops: &[Option<CardId>],
) -> bool {
    let visible = hands
        .iter()
        .enumerate()
        .filter(|(player, _)| *player != giver.index())
        .flat_map(|(_, hand)| hand)
        .copied()
        .filter(|card| *card != focus && identity_of(view, *card) == Some(identity))
        .collect::<Vec<_>>();
    visible.is_empty() || visible.iter().all(|card| chops.contains(&Some(*card)))
}

#[allow(clippy::too_many_arguments)]
pub(in crate::h_group) fn snapshot_good_touch_identities(
    card: CardId,
    identities: IdentitySet,
    view: &PlayerView,
    hands: &[Vec<CardId>],
    gotten: &CardSet,
    stack_heights: [u8; 5],
    discarded: [u8; 25],
) -> IdentitySet {
    let mask = identities
        .iter()
        .filter(|identity| {
            let rank = identity.rank.number();
            rank > stack_heights[identity.suit.index()]
                && Rank::ALL
                    .iter()
                    .copied()
                    .filter(|lower| {
                        lower.number() > stack_heights[identity.suit.index()]
                            && lower.number() < rank
                    })
                    .all(|lower| {
                        discarded[Card::new(identity.suit, lower).index()] < lower.copies()
                    })
                && !hands.iter().flatten().copied().any(|candidate| {
                    candidate != card
                        && gotten.contains(&candidate)
                        && identity_of(view, candidate) == Some(*identity)
                })
        })
        .fold(0, |mask, identity| mask | (1 << identity.index()));
    IdentitySet::from_mask(mask)
}
