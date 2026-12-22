//! Compare resources at a projection frontier separately from root clue labels.
//! Unknown draws create opportunities/contingencies, never concrete identities.
//! Strategy: <https://hanabi.github.io/beginner/other-general-strategy#give-play-clues-over-save-clues>

use super::interpretation::h_group_clue_candidates;
use super::{
    HGroupProfile, PerspectiveDepth, PerspectiveProjector, infer_h_group_from_replay,
    is_eventually_useful, is_playable_now, was_clued_before,
};
use crate::{IdentitySet, LogicalDeductions, ProjectedPositionValue};
use std::cell::OnceCell;

use hanabi_core::{Action, Card, CardId, PlayerId, PlayerView, Rank, Suit};

fn narrow(value: usize) -> u8 {
    u8::try_from(value).unwrap_or(u8::MAX)
}

fn critical(view: &PlayerView, identity: Card) -> bool {
    is_eventually_useful(view, identity) && view.is_last_copy(identity)
}

/// Feasibility, not a promise: all predecessors are played or visible.
/// In particular, an ambiguous saved 2 is not a long-term hand burden when
/// every remaining 1 is visible and can be obtained by the team.
fn can_play_soon(view: &PlayerView, domain: IdentitySet, secured: IdentitySet) -> bool {
    let heights = view.stack_heights();
    domain.all_nonempty(|identity| {
        !is_eventually_useful(view, identity)
            || identity
                .connectors(heights[identity.suit.index()])
                .all(|predecessor| {
                    secured.contains(predecessor)
                        || view
                            .hands
                            .iter()
                            .flatten()
                            .any(|card| card.identity == Some(predecessor))
                })
    })
}

/// What a line's root fixes for every checkpoint along it: the opportunities
/// its root clue creates or forgoes, and each player's chop at the root. A
/// line computes each at most once, when a checkpoint first needs it.
pub(super) struct LineBaseline<'a> {
    source: &'a PlayerView,
    profile: HGroupProfile,
    root: Action,
    opportunities: OnceCell<Option<ProjectedPositionValue>>,
    /// Each player's chop at the root as they read it; `None` when their
    /// perspective cannot be projected.
    chops: Vec<OnceCell<Option<RootChop>>>,
}

/// A player's chop at a line's root, if they have one.
#[derive(Clone, Copy)]
struct RootChop(Option<CardId>);

impl<'a> LineBaseline<'a> {
    pub(super) fn new(source: &'a PlayerView, profile: HGroupProfile, root: Action) -> Self {
        Self {
            source,
            profile,
            root,
            opportunities: OnceCell::new(),
            chops: source.hands.iter().map(|_| OnceCell::new()).collect(),
        }
    }

    /// Adds the root's opportunities to `value`; `None` when they cannot be
    /// assessed.
    fn add_opportunities(&self, value: &mut ProjectedPositionValue) -> Option<()> {
        let opportunities = self.opportunities.get_or_init(|| {
            let mut opportunities = ProjectedPositionValue::default();
            add_root_opportunities(self.source, self.profile, self.root, &mut opportunities)
                .map(|()| opportunities)
        });
        let opportunities = opportunities.as_ref()?;
        value.foregone_blind_plays = opportunities.foregone_blind_plays;
        value.conditional_prompt_chains = opportunities.conditional_prompt_chains;
        value.finesse_opportunities = opportunities.finesse_opportunities;
        value.save_pressure = opportunities.save_pressure;
        value.foregone_touch_opportunities = opportunities.foregone_touch_opportunities;
        Some(())
    }

    fn root_chop(&self, player: usize) -> Option<RootChop> {
        *self.chops[player].get_or_init(|| {
            let (d, replay) = PerspectiveProjector::new(self.source, self.profile).project(
                PlayerId::from_index(player),
                PerspectiveDepth::NestedRecipients,
            )?;
            let inferred = infer_h_group_from_replay(&d, replay, self.profile);
            Some(RootChop(inferred.chops.get(player).copied().flatten()))
        })
    }
}

/// [`evaluate_with`] for a single frontier of `root`'s line.
#[cfg(test)]
pub(super) fn evaluate(
    source: &PlayerView,
    frontier: &PlayerView,
    profile: HGroupProfile,
    root: Action,
) -> Option<ProjectedPositionValue> {
    evaluate_with(frontier, &LineBaseline::new(source, profile, root))
}

/// The value of `frontier`, a checkpoint on the line from `baseline`'s root,
/// as the root observer assesses it.
pub(super) fn evaluate_with(
    frontier: &PlayerView,
    baseline: &LineBaseline<'_>,
) -> Option<ProjectedPositionValue> {
    let source = baseline.source;
    // Private-world hypotheses can change a teammate's action and the
    // resulting losses. They are not new knowledge earned by the original
    // observer: compare resources from that same observation scope on both
    // sides, letting public clues/actions supply any genuine new inference.
    let hidden = |id| {
        source
            .hands
            .iter()
            .flatten()
            .any(|old| old.id == id && old.identity.is_none())
    };
    let mut masked;
    let frontier = if frontier
        .hands
        .iter()
        .flatten()
        .any(|held| held.identity.is_some() && hidden(held.id))
    {
        masked = frontier.clone();
        for held in masked.hands.iter_mut().flatten() {
            if hidden(held.id) {
                held.identity = None;
            }
        }
        &masked
    } else {
        frontier
    };
    let mut team = TeamValue::new(frontier);
    for player in 0..frontier.hands.len() {
        team.add_player(baseline, frontier, player)?;
    }
    team.aggregate(baseline, frontier)
}

/// The value gathered from every player's reading of a frontier.
struct TeamValue {
    value: ProjectedPositionValue,
    secured: IdentitySet,
    secured_cards: Vec<crate::SecuredCard>,
    committed: IdentitySet,
    positional: IdentitySet,
    clued_domains: Vec<(CardId, IdentitySet)>,
    secured_by: Vec<(CardId, Card)>,
    mandatory_clues: u8,
    exposed_chops: IdentitySet,
}

impl TeamValue {
    fn new(frontier: &PlayerView) -> Self {
        Self {
            value: ProjectedPositionValue {
                score: narrow(frontier.play_stacks.iter().map(Vec::len).sum()),
                clues: frontier.clue_tokens,
                ..ProjectedPositionValue::default()
            },
            secured: IdentitySet::default(),
            secured_cards: Vec::new(),
            committed: IdentitySet::default(),
            positional: IdentitySet::default(),
            clued_domains: Vec::new(),
            secured_by: Vec::new(),
            mandatory_clues: 0,
            exposed_chops: IdentitySet::default(),
        }
    }

    /// Adds what `player` reads at `frontier`; `None` when their perspective
    /// cannot be projected.
    #[expect(clippy::too_many_lines)]
    fn add_player(
        &mut self,
        baseline: &LineBaseline<'_>,
        frontier: &PlayerView,
        player: usize,
    ) -> Option<()> {
        let (source, profile) = (baseline.source, baseline.profile);
        let value = &mut self.value;
        let actor = PlayerId::from_index(player);
        let (d, replay) = PerspectiveProjector::new(frontier, profile)
            .project(actor, PerspectiveDepth::NestedRecipients)?;
        let fresh_trash = super::decision::fresh_trash_chop_move_focus(d.view(), &replay).is_some();
        let inferred = infer_h_group_from_replay(&d, replay, profile);
        let hand = &frontier.hands[player];
        let chop = inferred.chops.get(player).copied().flatten();
        let chop_identity = chop.and_then(|chop| {
            hand.iter()
                .find(|card| card.id == chop)
                .and_then(|card| card.identity)
                .map(|identity| (chop, identity))
        });
        // Charge the worsening introduced by protection, not every existing
        // chop. Ordinary draws/plays change chop too, without constituting a
        // protection exchange. A queued play delays this liability; it does
        // not erase it. Unknown identities are never filled from the deck.
        let has_moved_card = hand
            .iter()
            .any(|card| inferred.chop_moved.contains(&card.id));
        let safe_discard =
            super::decision::convention_known_trash_discard(d.view(), &inferred).is_some();
        if let Some(RootChop(old)) = (has_moved_card && !safe_discard && !fresh_trash)
            .then(|| baseline.root_chop(player))
            .flatten()
        {
            let new = chop;
            if old != new
                && old.is_some_and(|card| inferred.chop_moved.contains(&card))
                && let Some(identity) = worsened_chop_exposure(source, frontier, profile, old, new)
            {
                self.exposed_chops.insert(identity);
            }
        }
        if let Some(identity) = super::finesse_position(hand, &inferred.gotten(), 0)
            .and_then(|card| card.identity)
            .filter(|identity| is_playable_now(frontier, *identity))
        {
            self.positional.insert(identity);
        }
        if inferred.must_clue.contains(&actor) {
            self.mandatory_clues = self.mandatory_clues.saturating_add(1);
        }
        if inferred.playable_now.is_empty()
            && chop_identity.is_some_and(|(_, identity)| critical(frontier, identity))
        {
            value.exposed_critical_chops = value.exposed_critical_chops.saturating_add(1);
        }
        if let Some((chop, _)) = chop_identity
            .filter(|_| inferred.playable_now.is_empty())
            .filter(|(chop, identity)| {
                let (chop, identity) = (*chop, *identity);
                is_eventually_useful(frontier, identity)
                    && !frontier.hands.iter().flatten().any(|card| {
                        // The observer's own card counts when its clues name it.
                        let known = card
                            .identity
                            .or_else(|| IdentitySet::from_facts(card.clues).single());
                        card.id != chop && known == Some(identity)
                    })
            })
        {
            value.exposed_bottom_deck_chop_cards.insert(chop);
            value.exposed_bottom_deck_chops = value.exposed_bottom_deck_chops.saturating_add(1);
        }
        let bottom_deck_chop = chop_identity.is_some_and(|(chop, identity)| {
            is_eventually_useful(frontier, identity)
                && !frontier
                    .hands
                    .iter()
                    .flatten()
                    .any(|card| card.id != chop && card.identity == Some(identity))
        });
        for card in &inferred.cards {
            let mut card_identified = false;
            let established = card.promised_identity.or_else(|| card.identities.single());
            // A held, clued face is protected, but is not necessarily an
            // executable promise. Keep those concepts separate. Reviewed
            // p4v0s9 turn 10: 4s establishes p3 -> p4, whereas 2s merely
            // retains the previously touched ambiguous purple card.
            // https://hanabi.github.io/level-1/#minimum-clue-value-principle
            if let Some(identity) = established
                .or_else(|| {
                    inferred
                        .playable_now
                        .contains(&card.card)
                        .then(|| frontier.identity(card.card))
                        .flatten()
                })
                .filter(|identity| is_eventually_useful(frontier, *identity))
                .filter(|identity| {
                    super::sight_of(frontier, card.card).may_be(|actual| actual == *identity)
                })
            {
                self.committed.insert(identity);
                card_identified = true;
                if bottom_deck_chop && hand.iter().any(|held| held.id == card.card) {
                    value.bottom_deck_chop_runway = value.bottom_deck_chop_runway.saturating_add(1);
                }
            }
            let promised = established.or_else(|| {
                // Protecting a useful future card is still progress even
                // when it cannot play soon. Otherwise a valuable Save
                // would count only as a hand blockage in this assessment.
                was_clued_before(frontier, frontier.turn, card.card)
                    .then(|| frontier.identity(card.card))
                    .flatten()
            });
            if let Some(identity) = promised
                .filter(|identity| is_eventually_useful(frontier, *identity))
                // A recipient's mistaken promise is not a secured physical
                // card. Use only faces visible in the forecasting observer's
                // view, never the simulator's hidden hand or future deck.
                .filter(|identity| {
                    super::sight_of(frontier, card.card).may_be(|actual| actual == *identity)
                })
            {
                self.secured.insert(identity);
                self.secured_by.push((card.card, identity));
                if crate::diagnostics::enabled() {
                    self.secured_cards.push(crate::SecuredCard {
                        player: actor,
                        card: card.card,
                        identity,
                        identified: card_identified,
                        unseen: super::sight_of(frontier, card.card).is_hidden(),
                    });
                }
            }
            if was_clued_before(frontier, frontier.turn, card.card) {
                self.clued_domains.push((card.card, card.identities));
            }
        }
        Some(())
    }

    /// The team's value from every player's reading; `None` when the root's
    /// opportunities cannot be assessed.
    fn aggregate(
        self,
        baseline: &LineBaseline<'_>,
        frontier: &PlayerView,
    ) -> Option<ProjectedPositionValue> {
        let source = baseline.source;
        let Self {
            mut value,
            secured,
            secured_cards,
            committed,
            positional,
            clued_domains,
            secured_by,
            mandatory_clues,
            exposed_chops,
        } = self;
        // A known connector in the root observer's own hand has no physical
        // face in this view, but its established promise is still available.
        // Gather every secured identity before judging any hand, avoiding
        // seat-order dependence and a false blockage for delayed plays
        // through that card. A clued card blocks a hand only through an
        // identity the team still needs from it. One that another card
        // already secures is a duplicate: p4v0s1 #40, Alice's clued 4 is red
        // 4 or blue 4 (both played) or a second green 4 beside Cathy's clued
        // one, and discarding it is no gain.
        value.blocked_clued_cards = narrow(
            clued_domains
                .into_iter()
                .filter(|(card, domain)| {
                    let needed = IdentitySet::from_iter(domain.iter().filter(|identity| {
                        !secured_by
                            .iter()
                            .any(|(other, secured)| other != card && secured == identity)
                    }));
                    !needed.is_empty() && !can_play_soon(frontier, needed, secured)
                })
                .count(),
        );
        if crate::diagnostics::enabled() {
            crate::diagnostics::record_secured(source, frontier, secured_cards);
        }
        value.secured_future_plays = narrow(secured.len());
        value.identified_future_plays = narrow(committed.len());
        // All prerequisites must also be established, not just visible,
        // saved, or guessed on a future draw. Count identities once across
        // the team.
        let frontier_heights = frontier.stack_heights();
        value.committed_future_plays = narrow(
            committed
                .iter()
                .filter(|identity| {
                    identity
                        .connectors(frontier_heights[identity.suit.index()])
                        .all(|predecessor| committed.contains(predecessor))
                })
                .count(),
        );
        value.playable_finesse_opportunities = narrow(
            positional
                .iter()
                .filter(|identity| !secured.contains(*identity))
                .count(),
        );
        value.secured_card_quality = secured_card_quality(frontier, secured);
        value.exposed_chop_quality = secured_card_quality(frontier, exposed_chops);
        value.protected_bottom_deck_risks = protected_bottom_deck_risks(source, frontier, secured);
        value.visible_successors = visible_successors(source, frontier);
        baseline.add_opportunities(&mut value)?;
        // Reserve a productive clue only for an evidenced opportunity, not an
        // invented identity on a future draw. Saves/repairs are reserved
        // separately.
        let productive_clue = value.conditional_successors > 0
            || frontier.hands.iter().flatten().any(|card| {
                card.identity.is_some_and(|identity| {
                    is_eventually_useful(frontier, identity)
                        && !committed.contains(identity)
                        && can_play_soon(frontier, IdentitySet::singleton(identity), secured)
                })
            });
        value.clue_demand = super::ResourceSchedule::reserve(
            value.exposed_critical_chops,
            mandatory_clues,
            value.save_pressure > 0,
            productive_clue,
        );
        Some(value)
    }
}

/// The cards the root observer sees only one copy of that the line secures
/// or plays.
fn protected_bottom_deck_risks(
    source: &PlayerView,
    frontier: &PlayerView,
    secured: IdentitySet,
) -> u8 {
    let mut protected = secured;
    for suit in Suit::ALL {
        for rank in source.play_stacks[suit.index()].len()..frontier.play_stacks[suit.index()].len()
        {
            protected.insert(Card::new(suit, Rank::ALL[rank]));
        }
    }
    narrow(
        protected
            .iter()
            .filter(|identity| {
                source
                    .hands
                    .iter()
                    .flatten()
                    .filter(|card| card.identity == Some(*identity))
                    .count()
                    == 1
            })
            .count(),
    )
}

/// The advanced stacks whose next card is visible. Apply this continuation
/// value to every line, including root plays and delayed clues, rather than
/// granting a bonus only to direct clues.
fn visible_successors(source: &PlayerView, frontier: &PlayerView) -> u8 {
    let source_heights = source.stack_heights();
    let frontier_heights = frontier.stack_heights();
    narrow(
        Suit::ALL
            .into_iter()
            .filter(|suit| {
                let height = frontier_heights[suit.index()];
                height > source_heights[suit.index()]
                    && Rank::from_number(height + 1).is_some_and(|rank| {
                        let next = Card::new(*suit, rank);
                        frontier
                            .hands
                            .iter()
                            .flatten()
                            .any(|card| card.identity == Some(next))
                    })
            })
            .count(),
    )
}

/// Missing prerequisites are neither already played, secured, nor visible.
/// This measures remaining access, not the number of turns until a play.
/// User-reviewed p4v0s1 opening comparison, September 15, 2026.
fn secured_card_quality(frontier: &PlayerView, secured: IdentitySet) -> crate::SecuredCardQuality {
    let heights = frontier.stack_heights();
    crate::SecuredCardQuality::from_cards(secured.iter().map(|identity| {
        let missing_predecessors = identity
            .connectors(heights[identity.suit.index()])
            .filter(|predecessor| {
                let predecessor = *predecessor;
                !secured.contains(predecessor)
                    && !frontier
                        .hands
                        .iter()
                        .flatten()
                        .any(|card| card.identity == Some(predecessor))
            })
            .count();
        let visible_successor = identity.successor().is_some_and(|successor| {
            frontier
                .hands
                .iter()
                .flatten()
                .any(|card| card.identity == Some(successor))
        });
        crate::future_card_quality::FutureCardQuality {
            rank: identity.rank,
            missing_predecessors: narrow(missing_predecessors),
            visible_successor,
        }
    }))
}

/// Shared net-risk assessment for clue scoring and unfinished endpoints.
/// The caller establishes that protection, rather than an ordinary draw or
/// play, moved chop. Only observer-known replacements remove BDR.
pub(super) fn worsened_chop_exposure(
    before: &PlayerView,
    after: &PlayerView,
    profile: HGroupProfile,
    old: Option<hanabi_core::CardId>,
    new: Option<hanabi_core::CardId>,
) -> Option<Card> {
    let old_loss = old.map(|card| super::symbolic_line::important_discard(before, profile, card));
    // Critical loss is worse than non-critical BDR. These occupy different
    // fields; absence of BDR must not be mistaken for zero old value.
    if old_loss.is_some_and(|(loss, _)| loss == Some(super::SavePrincipleViolation::CriticalCard)) {
        return None;
    }
    let old_risk = old_loss.and_then(|(_, risk)| risk);
    let new_risk =
        new.and_then(|card| super::symbolic_line::important_discard(after, profile, card).1)?;
    let old_quality = secured_card_quality(
        after,
        old_risk.map_or_else(IdentitySet::default, IdentitySet::singleton),
    );
    let new_quality = secured_card_quality(after, IdentitySet::singleton(new_risk));
    (!old_quality.no_worse_than(new_quality)).then_some(new_risk)
}

/// Check an explicit conditional branch immediately after a stack advances.
/// Only cards already hidden in the planning player's hand are considered;
/// blank draws are not silently assumed to contain the desired successor.
/// The next teammate must be free and have an admitted Play Clue in that
/// branch. Neither this branch nor its assumed identity enters public belief.
pub(super) fn conditional_successor(
    source: &PlayerView,
    after: &PlayerView,
    profile: HGroupProfile,
    played: Card,
) -> Option<super::ConditionalAlternative> {
    if played.rank == Rank::Five
        || after.clue_tokens == 0
        || after.current_player == source.observer
    {
        return None;
    }
    let successor = played.successor()?;
    if after.unseen_copies(successor) == 0
        || after
            .hands
            .iter()
            .flatten()
            .any(|card| card.identity == Some(successor))
    {
        return None;
    }
    let d = LogicalDeductions::new(after.clone()).ok()?;
    let notes = super::infer_h_group(&d, profile);
    let giver = after.current_player;
    let (giver_d, giver_replay) = PerspectiveProjector::new(after, profile)
        .project(giver, PerspectiveDepth::NestedRecipients)?;
    let giver_notes = infer_h_group_from_replay(&giver_d, giver_replay, profile);
    if !super::ActionWindow::from_inferences(giver_d.view(), &giver_notes).is_free() {
        return None;
    }
    for card in &after.hands[source.observer.index()] {
        if card.identity.is_some()
            || !source.hands[source.observer.index()]
                .iter()
                .any(|old| old.id == card.id)
            || !d
                .possible_identities(card.id)
                .is_some_and(|domain| domain.contains(successor))
            || !notes
                .cards
                .iter()
                .any(|note| note.card == card.id && note.identities.contains(successor))
        {
            continue;
        }
        let mut branch = after.clone();
        branch.hands[source.observer.index()]
            .iter_mut()
            .find(|slot| slot.id == card.id)?
            .identity = Some(successor);
        let Some((branch_d, replay)) = PerspectiveProjector::new(&branch, profile)
            .project(giver, PerspectiveDepth::NestedRecipients)
        else {
            continue;
        };
        let branch_notes = infer_h_group_from_replay(&branch_d, replay.clone(), profile);
        if !super::ActionWindow::from_inferences(branch_d.view(), &branch_notes).is_free() {
            continue;
        }
        let candidates = super::h_group_clue_candidates_from_replay(&branch_d, profile, &replay);
        if candidates.iter().any(|candidate| {
            candidate.is_urgent_save() || candidate.purpose() == super::CluePurpose::Fix
        }) {
            continue;
        }
        if let Some(candidate) = candidates.iter().find(|candidate| {
            candidate.target() == source.observer
                && candidate.purpose() == super::CluePurpose::Play
                && candidate.immediate_play()
                && matches!(candidate.action, Action::Clue { clue, .. } if clue.matches(successor))
        }) {
            let mut resources = super::ResourceSchedule::new(after.clue_tokens);
            if !resources.apply(after.turn, 1, 0) {
                continue;
            }
            return Some(super::ConditionalAlternative {
                after_step: 0,
                condition: super::HiddenCardCondition {
                    observer: source.observer,
                    owner: source.observer,
                    card: card.id,
                    identity: successor,
                },
                follow_up: super::PlanStep {
                    interpreted_identities: None,
                    turn: after.turn,
                    depends_on: None,
                    projected: super::ProjectedAction {
                        actor: giver,
                        action: candidate.action,
                    },
                    consequences: super::ProjectedConsequences {
                        clues_spent: 1,
                        ..super::ProjectedConsequences::default()
                    },
                },
                latest_turn: after.turn,
                resources,
            });
        }
    }
    None
}

fn add_root_opportunities(
    source: &PlayerView,
    profile: HGroupProfile,
    root: Action,
    value: &mut ProjectedPositionValue,
) -> Option<()> {
    let Action::Clue { target, clue } = root else {
        return Some(());
    };
    let d = LogicalDeductions::new(source.clone()).ok()?;
    let candidates = h_group_clue_candidates(&d, profile);
    let candidate = candidates
        .iter()
        .find(|candidate| candidate.action == root)?;
    // The strategic pass already evaluated this candidate from the same
    // deductions; evaluate only when that pass did not run.
    let positional = candidate
        .positional()
        .unwrap_or_else(|| super::positional_value::evaluate(&d, profile, **candidate));
    value.foregone_blind_plays = positional.foregone_blind_plays;
    value.conditional_prompt_chains = positional.conditional_prompt_chains;
    if candidate.immediate_play() {
        for touched in source.hands[target.index()]
            .iter()
            .filter_map(|card| card.identity)
            .filter(|identity| clue.matches(*identity) && is_playable_now(source, *identity))
        {
            let Some(next) = touched.successor() else {
                continue;
            };
            for (owner, hand) in source.hands.iter().enumerate() {
                if hand.iter().any(|card| card.identity == Some(next)) {
                    // Conditional option: if this owner clues instead of
                    // drawing, the next needed card remains on finesse position.
                    // No particular Finesse/Bluff/Ignition is asserted to exist.
                    if owner != target.index()
                        && hand
                            .iter()
                            .rev()
                            .find(|card| !was_clued_before(source, source.turn, card.id))
                            .is_some_and(|card| card.identity == Some(next))
                    {
                        value.finesse_opportunities = value.finesse_opportunities.saturating_add(1);
                    }
                }
            }
        }
    }
    if candidate.is_save() && source.deck_size > 0 {
        let own = super::infer_h_group(&d, profile);
        let (owner_d, owner_replay) = PerspectiveProjector::new(source, profile)
            .project(target, PerspectiveDepth::NestedRecipients)?;
        let owner = infer_h_group_from_replay(&owner_d, owner_replay, profile);
        let can_draw_before_discarding = !owner.playable_now.is_empty();
        let touched = super::hand::touched_cards(source, target, clue);
        let outcome = super::clue_outcome::scheduled_clue_outcome(source, profile, candidate)?;
        if outcome
            .newly_playable
            .iter()
            .any(|(owner, _)| *owner == target)
            || establishes_queued_play(source, profile, target, &outcome)?
        {
            // A Save-shaped clue can also obtain an immediate play. It is
            // not a passive Early Save merely because Save has interpretation
            // precedence. Negative clue information can release an untouched
            // card too. A card executable after already-established plays
            // is equally productive; its remaining identity ambiguity does
            // not turn this into passive protection.
            return Some(());
        }
        let next_chop = source.hands[target.index()]
            .iter()
            .find(|card| !touched.contains(&card.id) && !owner.gotten().contains(&card.id));
        let critical_possible = match next_chop {
            Some(card) => card.identity.map_or_else(
                || {
                    IdentitySet::from_facts(card.clues).iter().any(|identity| {
                        source.unseen_copies(identity) > 0 && critical(source, identity)
                    })
                },
                |identity| critical(source, identity),
            ),
            None => IdentitySet::all()
                .iter()
                .any(|identity| source.unseen_copies(identity) > 0 && critical(source, identity)),
        };
        if critical_possible {
            // Two Saves may be needed before the hand can safely discard.
            // The contingency is worse if the current token supply cannot
            // fund both; it is not a prediction of the unknown draw.
            value.save_pressure = consecutive_save_pressure(source.clue_tokens);
        }
        if can_draw_before_discarding {
            value.foregone_touch_opportunities = narrow(
                IdentitySet::all()
                    .iter()
                    .filter(|identity| {
                        clue.matches(*identity)
                            && is_eventually_useful(source, *identity)
                            && source.unseen_copies(*identity) > 0
                            && !source.hands.iter().flatten().any(|card| {
                                card.identity == Some(*identity)
                                    && was_clued_before(source, source.turn, card.id)
                            })
                            && !own.cards.iter().any(|card| {
                                card.promised_identity == Some(*identity)
                                    || card.identities == IdentitySet::singleton(*identity)
                            })
                            && !source.hands[target.index()].iter().any(|card| {
                                card.identity == Some(*identity) && touched.contains(&card.id)
                            })
                    })
                    .count(),
            );
        }
    }
    Some(())
}

/// An ambiguous saved card can become playable without another clue when
/// every possible identity has all its predecessors already committed.
/// Visible but unestablished cards are insufficient evidence. This credits a
/// newly acquired delayed play; clarifying an older waiting card alone does
/// not make an otherwise passive Save productive.
fn establishes_queued_play(
    source: &PlayerView,
    profile: HGroupProfile,
    target: PlayerId,
    outcome: &super::LineOutcome,
) -> Option<bool> {
    let mut established = IdentitySet::default();
    for player in 0..source.hands.len() {
        let (d, replay) = PerspectiveProjector::new(source, profile).project(
            PlayerId::from_index(player),
            PerspectiveDepth::NestedRecipients,
        )?;
        let inferred = infer_h_group_from_replay(&d, replay, profile);
        for card in &inferred.cards {
            if let Some(identity) = card
                .promised_identity
                .or_else(|| card.identities.single())
                .filter(|identity| {
                    super::sight_of(source, card.card).may_be(|actual| actual == *identity)
                })
            {
                established.insert(identity);
            }
        }
    }
    Some(queued_play_from_knowledge(
        source,
        target,
        outcome,
        established,
    ))
}

fn queued_play_from_knowledge(
    source: &PlayerView,
    target: PlayerId,
    outcome: &super::LineOutcome,
    established: IdentitySet,
) -> bool {
    let heights = source.stack_heights();
    let executable = |domain: IdentitySet| {
        domain.all_nonempty(|identity| {
            is_eventually_useful(source, identity)
                && identity
                    .connectors(heights[identity.suit.index()])
                    .all(|predecessor| established.contains(predecessor))
        })
    };
    outcome.knowledge_changes.iter().any(|change| {
        change.owner == target
            && !was_clued_before(source, source.turn, change.card)
            && !executable(change.before)
            && executable(change.after)
    })
}

fn consecutive_save_pressure(tokens: u8) -> u8 {
    1 + super::plan::CONSECUTIVE_SAVE_CLUES.saturating_sub(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reviewed_delayed_five_clue_commits_play_and_identifies_purple_five() {
        // p4v0s415 T28, user review: 5s obtains b5 after established g4,
        // while filling in p5. No unseen replacement draw is assumed.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(27).unwrap();
        let source = state.view_for(state.current_player()).unwrap();
        let target = PlayerId::new(0);
        let action = Action::Clue {
            target,
            clue: Clue::Rank(Rank::Five),
        };
        let d = LogicalDeductions::new(source.clone()).unwrap();
        let proposals = h_group_clue_candidates(&d, HGroupProfile::Max);
        let candidate = proposals
            .iter()
            .find(|candidate| candidate.action == action)
            .unwrap();
        let outcome = super::super::clue_outcome::scheduled_clue_outcome(
            &source,
            HGroupProfile::Max,
            candidate,
        )
        .unwrap();
        assert!(establishes_queued_play(&source, HGroupProfile::Max, target, &outcome).unwrap());
        let g4 = IdentitySet::singleton(Card::new(Suit::Green, Rank::Four));
        assert!(queued_play_from_knowledge(&source, target, &outcome, g4));
        assert!(
            !queued_play_from_knowledge(&source, target, &outcome, IdentitySet::default()),
            "merely seeing the g4 cannot establish the delayed play"
        );
        let mut value = ProjectedPositionValue::default();
        add_root_opportunities(&source, HGroupProfile::Max, action, &mut value).unwrap();
        assert_eq!(value.save_pressure, 0);
        assert_eq!(value.foregone_touch_opportunities, 0);
        assert!(
            source.hands[source.observer.index()]
                .iter()
                .all(|card| card.identity.is_none())
        );
    }

    #[test]
    fn reviewed_red_line_save_credits_negative_information_play() {
        // Hypothetical continuation of the user's p4v0s1 turn-24 red clue,
        // not a preferred-move oracle: a 5 Save also disambiguates r4/r5.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "tests/fixtures/game-p4v0s1-before-turn19-revision.json"
        ))
        .unwrap();
        let mut state = replay.state_at_turn(25).unwrap();
        state
            .apply(Action::Clue {
                target: PlayerId::new(0),
                clue: Clue::Suit(Suit::Purple),
            })
            .unwrap();
        state
            .apply(Action::Play(hanabi_core::CardId::new(18)))
            .unwrap();
        for play_predecessor in [false, true] {
            // Negative control: discarding instead leaves r3 in hand and r4 unplayable.
            let mut branch = state.clone();
            let r3 = hanabi_core::CardId::new(13);
            branch
                .apply(if play_predecessor {
                    Action::Play(r3)
                } else {
                    Action::Discard(hanabi_core::CardId::new(26))
                })
                .unwrap();
            branch
                .apply(Action::Discard(hanabi_core::CardId::new(21)))
                .unwrap();
            let mut view = branch.view_for(PlayerId::new(1)).unwrap();
            for hand in &mut view.hands {
                for card in hand {
                    if card.id.index() >= 29 {
                        card.identity = None;
                    }
                }
            }
            for entry in &mut view.history {
                if let hanabi_core::ObservedEvent::Drew { card, identity, .. } = &mut entry.event
                    && card.index() >= 29
                {
                    *identity = None;
                }
            }
            let target = PlayerId::new(2);
            let r4 = hanabi_core::CardId::new(28);
            let touched = [hanabi_core::CardId::new(22)];
            let before = PerspectiveProjector::new(&view, HGroupProfile::Max)
                .project(target, PerspectiveDepth::NestedRecipients)
                .unwrap();
            let before = infer_h_group_from_replay(&before.0, before.1, HGroupProfile::Max);
            assert!(!before.playable_now.contains(&r4));
            let after = super::super::compiled_prospective_clue(
                &view,
                HGroupProfile::Max,
                target,
                Clue::Rank(Rank::Five),
                &touched,
            )
            .unwrap()
            .projection(target)
            .unwrap();
            assert_eq!(after.inferred.playable_now.contains(&r4), play_predecessor);
            let mut value = ProjectedPositionValue::default();
            add_root_opportunities(
                &view,
                HGroupProfile::Max,
                Action::Clue {
                    target: PlayerId::new(2),
                    clue: Clue::Rank(Rank::Five),
                },
                &mut value,
            )
            .unwrap();
            if play_predecessor {
                assert_eq!(
                    value.save_pressure, 0,
                    "negative 5 information releases Cathy's red 4"
                );
            } else {
                assert!(
                    value.save_pressure > 0,
                    "clarifying an unplayable card does not remove Save pressure"
                );
            }
        }
    }

    #[test]
    fn reviewed_two_bluffs_secure_both_fours() {
        // User-reviewed p4v0s1 turn 19: 4s to Alice and purple to Donald
        // are both 2-for-1s. Releasing already-clued p3 is not a new card.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "tests/fixtures/game-p4v0s1-before-turn19-revision.json"
        ))
        .unwrap();
        let source = replay
            .state_at_turn(18)
            .unwrap()
            .view_for(PlayerId::new(2))
            .unwrap();
        let mut frontier = replay
            .state_at_turn(22)
            .unwrap()
            .view_for(PlayerId::new(2))
            .unwrap();
        for hand in &mut frontier.hands {
            for card in hand {
                if card.id.index() >= 26 {
                    card.identity = None;
                }
            }
        }
        for entry in &mut frontier.history {
            if let hanabi_core::ObservedEvent::Drew { card, identity, .. } = &mut entry.event
                && card.index() >= 26
            {
                *identity = None;
            }
        }
        let (d, r) = PerspectiveProjector::new(&frontier, HGroupProfile::Max)
            .project(PlayerId::new(3), PerspectiveDepth::NestedRecipients)
            .unwrap();
        let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
        // Donald learns the intermediate's suit from this very clue. An
        // earlier cutoff must not borrow that information from the future.
        let p3 = hanabi_core::CardId::new(14);
        assert_eq!(
            super::super::bluff::literal_identity_through(d.view(), p3, 19),
            None
        );
        assert_eq!(
            super::super::bluff::literal_identity_through(d.view(), p3, 20),
            Some(Card::new(Suit::Purple, Rank::Three))
        );
        let p4 = inferred
            .cards
            .iter()
            .find(|c| c.card == hanabi_core::CardId::new(12))
            .unwrap();
        assert_eq!(
            p4.identities,
            IdentitySet::singleton(Card::new(Suit::Purple, Rank::Four))
        );
        let value = evaluate(
            &source,
            &frontier,
            HGroupProfile::Max,
            Action::Clue {
                target: PlayerId::new(0),
                clue: Clue::Rank(Rank::Four),
            },
        )
        .unwrap();
        assert_eq!(value.secured_future_plays, 5);
    }

    #[test]
    fn reviewed_opening_distinguishes_the_saved_threes_and_fours() {
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "tests/fixtures/game-p4v0s1-before-turn18-revision.json"
        ))
        .unwrap();
        let root = replay.state_at_turn(0).unwrap();
        let bluff = replay.state_at_turn(2).unwrap();
        let mut charm = root.clone();
        charm
            .apply(Action::Clue {
                target: PlayerId::new(2),
                clue: Clue::Rank(Rank::Four),
            })
            .unwrap();
        charm
            .apply(Action::Play(hanabi_core::CardId::new(4)))
            .unwrap();
        let identities = |a, b| IdentitySet::singleton(a).union(IdentitySet::singleton(b));
        let threes = secured_card_quality(
            &bluff.view_for(PlayerId::new(0)).unwrap(),
            identities(
                Card::new(Suit::Purple, Rank::Three),
                Card::new(Suit::Red, Rank::Three),
            ),
        );
        let fours = secured_card_quality(
            &charm.view_for(PlayerId::new(0)).unwrap(),
            identities(
                Card::new(Suit::Blue, Rank::Four),
                Card::new(Suit::Green, Rank::Four),
            ),
        );
        let quality = |rank, missing_predecessors, visible_successor| {
            crate::future_card_quality::FutureCardQuality {
                rank,
                missing_predecessors,
                visible_successor,
            }
        };
        assert_eq!(
            threes,
            crate::SecuredCardQuality::from_cards([
                quality(Rank::Three, 1, true),
                quality(Rank::Three, 2, false),
            ])
        );
        assert_eq!(
            fours,
            crate::SecuredCardQuality::from_cards([
                quality(Rank::Four, 1, false),
                quality(Rank::Four, 3, false),
            ])
        );
        assert!(threes.no_worse_than(fours));
        assert!(!fours.no_worse_than(threes));
    }
    use hanabi_core::Clue;

    #[test]
    fn reviewed_blue_two_opportunity_beats_a_surplus_five_token() {
        // User-reviewed p4v0s3 turn 36, before the 2026-09-17 turn-10 revision: Cathy can clue b3 if Donald has it;
        // otherwise she discards. His actual b3 is never supplied to planning.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "tests/fixtures/game-p4v0s3-before-turn10-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(35).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        assert!(view.hands[3].iter().all(|card| card.identity.is_none()));
        let result = crate::analyze_position(
            &view,
            crate::SupportedConvention::HGroup(HGroupProfile::Max),
            crate::PlannerConfig::default(),
        )
        .unwrap();
        let blue = Action::Clue {
            target: PlayerId::new(1),
            clue: Clue::Suit(Suit::Blue),
        };
        let purple = Action::Clue {
            target: PlayerId::new(2),
            clue: Clue::Suit(Suit::Purple),
        };
        assert_eq!(result.planner.best_action, blue);
        let value = |action| {
            result
                .planner
                .root_actions
                .iter()
                .find(|c| c.action == action)
                .unwrap()
                .symbolic_line
                .position_value
                .unwrap()
        };
        // The two forecasts no longer differ the way this test first
        // recorded (blue ahead on a conditional blue 3, purple ahead by a
        // clue token). In the purple line Alice now gets blue 2 played with
        // a Trash Ejection, and in the blue line she clues Cathy's purple 5
        // before playing red 3, which spends the token the blue 3 clue
        // needed. Both end at the same score with the same tokens; blue to
        // Bob is still chosen. The reviewed prefix below is built by hand
        // and still checks the conditional blue 3.
        assert_eq!(value(blue).score, value(purple).score);
        assert_eq!(value(blue).clues, value(purple).clues);

        let b2 = Card::new(Suit::Blue, Rank::Two);
        // Build the reviewed prefix with blank draws, exactly as Donald
        // projects it. Later actual draws can change Cathy's available turn.
        let after = super::super::ProspectiveTransition::clue(
            &view,
            PlayerId::new(1),
            Clue::Suit(Suit::Blue),
            &[hanabi_core::CardId::new(30)],
        );
        let after = super::super::ProspectiveTransition::play(
            &after,
            PlayerId::new(0),
            hanabi_core::CardId::new(1),
            Card::new(Suit::Red, Rank::Three),
            true,
        );
        let mut after = super::super::ProspectiveTransition::play(
            &after,
            PlayerId::new(1),
            hanabi_core::CardId::new(30),
            b2,
            true,
        );
        let original = after.clone();
        let branch = conditional_successor(&view, &after, HGroupProfile::Max, b2).unwrap();
        assert_eq!(
            branch.condition.identity,
            Card::new(Suit::Blue, Rank::Three)
        );
        assert_eq!(
            after, original,
            "a conditional assumption must not mutate the ordinary line"
        );
        assert_eq!(branch.condition.observer, view.observer);
        assert_eq!(branch.condition.owner, view.observer);
        assert_eq!(branch.follow_up.projected.actor, after.current_player);
        assert_eq!(branch.latest_turn, after.turn);
        assert_eq!(branch.resources.tokens, after.clue_tokens - 1);
        assert!(
            matches!(branch.follow_up.projected.action, Action::Clue { target, .. } if target == view.observer)
        );
        for card in &mut after.hands[3] {
            card.clues.add_negative_clue(Clue::Rank(Rank::Three));
        }
        assert_eq!(
            conditional_successor(&view, &after, HGroupProfile::Max, b2),
            None,
            "the opportunity requires an owner-compatible hidden identity"
        );
        after = original;
        after.clue_tokens = 0;
        assert_eq!(
            conditional_successor(&view, &after, HGroupProfile::Max, b2),
            None,
            "a teammate cannot give the conditional clue without a token"
        );
        assert_eq!(
            conditional_successor(
                &view,
                &after,
                HGroupProfile::Max,
                Card::new(Suit::Purple, Rank::Five)
            ),
            None
        );
    }

    #[test]
    fn reviewed_turn_eight_compares_productivity_and_waiting_options() {
        // All strategic expectations below were supplied by the user for
        // p4v0s2 turn 8; draw opportunities are not deterministic draws.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(7).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let result = crate::analyze_position(
            &view,
            crate::SupportedConvention::HGroup(HGroupProfile::Max),
            crate::PlannerConfig::default(),
        )
        .unwrap();
        let value = |target, clue| {
            result
                .planner
                .root_actions
                .iter()
                .find(|candidate| {
                    candidate.action
                        == Action::Clue {
                            target: PlayerId::new(target),
                            clue,
                        }
                })
                .unwrap()
                .symbolic_line
                .position_value
                .unwrap()
        };
        let save = value(2, Clue::Rank(Rank::Two));
        let blue = value(0, Clue::Suit(Suit::Blue));
        let purple = value(0, Clue::Suit(Suit::Purple));
        let _yellow = value(1, Clue::Suit(Suit::Yellow));
        assert_eq!(
            result.planner.best_action,
            Action::Clue {
                target: PlayerId::new(0),
                clue: Clue::Suit(Suit::Purple)
            }
        );
        assert!(purple.score > save.score && purple.clues >= save.clues);
        assert_eq!(save.exposed_critical_chops, 0);
        assert_eq!(save.save_pressure, 0);
        assert_eq!(
            save.foregone_touch_opportunities, 1,
            "y2 can add a useful touch after Cathy's draw"
        );
        assert_eq!(blue.visible_successors, 1);
        assert_eq!(purple.visible_successors, 1);
        assert_eq!(blue.finesse_opportunities, 0);
        assert_eq!(purple.finesse_opportunities, 1);
        assert!(can_play_soon(
            &view,
            IdentitySet::singleton(Card::new(Suit::Yellow, Rank::Two))
                .union(IdentitySet::singleton(Card::new(Suit::Blue, Rank::Two))),
            IdentitySet::default()
        ));
        // Algorithmic boundary: there is no extra-touch draw opportunity
        // once the deck is empty, even with the same visible cards.
        let mut no_draw = view.clone();
        no_draw.deck_size = 0;
        let mut opportunities = ProjectedPositionValue::default();
        add_root_opportunities(
            &no_draw,
            HGroupProfile::Max,
            Action::Clue {
                target: PlayerId::new(2),
                clue: Clue::Rank(Rank::Two),
            },
            &mut opportunities,
        )
        .unwrap();
        assert_eq!(opportunities.foregone_touch_opportunities, 0);
    }

    #[test]
    fn promised_connector_in_own_hand_is_not_a_missing_predecessor() {
        let mut replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
        ))
        .unwrap();
        // Put the other y3 back in the deck to isolate the known, hidden
        // connector. This changes no clue touch or action in this prefix.
        replay.deck.swap(25, 39);
        let view = replay
            .state_at_turn(33)
            .unwrap()
            .view_for(PlayerId::new(2))
            .unwrap();
        let y4 = IdentitySet::singleton(Card::new(Suit::Yellow, Rank::Four));
        let y3 = IdentitySet::singleton(Card::new(Suit::Yellow, Rank::Three));
        assert!(!can_play_soon(&view, y4, IdentitySet::default()));
        assert!(can_play_soon(&view, y4, y3));
        assert!(view.hands[2].iter().all(|card| card.identity.is_none()));
    }

    #[test]
    fn contingent_second_save_accounts_for_token_shortfall() {
        assert_eq!(consecutive_save_pressure(2), 1);
        assert_eq!(consecutive_save_pressure(1), 2);
        assert_eq!(consecutive_save_pressure(0), 3);
    }
}
