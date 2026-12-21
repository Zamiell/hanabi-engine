//! Pure observer-relative read model shared by line compilation and scoring.
use super::{
    Card, CardId, CompiledObserverProjection, EpistemicState, HGroupConnection, IdentitySet,
    PlayerId, PlayerView, is_eventually_useful, is_playable_now,
};

pub(super) fn card_owner(source: &PlayerView, card: CardId) -> Option<PlayerId> {
    source
        .hands
        .iter()
        .position(|hand| hand.iter().any(|candidate| candidate.id == card))
        .and_then(|index| u8::try_from(index).ok())
        .map(PlayerId::new)
}

#[derive(Clone)]
pub(super) struct ProjectedLineState {
    pub(super) giver_visible_commitments: Vec<(CardId, Card)>,
    pub(super) giver_visible_promises: Vec<(CardId, Card)>,
    pub(super) epistemic: EpistemicState,
    pub(super) owner_promises: Vec<(CardId, IdentitySet)>,
    pub(super) owner_clued_superpositions: Vec<(CardId, IdentitySet)>,
    pub(super) connection: Option<HGroupConnection>,
    pub(super) connection_lines: Vec<(PlayerId, CardId, Card, Vec<CardId>)>,
    pub(super) playable_now: Vec<CardId>,
    pub(super) chop: Option<CardId>,
    pub(super) chop_moved: super::CardSet,
    pub(super) causal_cards: super::CardSet,
}

impl ProjectedLineState {
    /// Team coverage is evaluated by the clue giver, who may legally use the
    /// visible identities in teammates' hands. This projection is kept
    /// separate from owner knowledge so it can never establish Clarity equivalence.
    pub(super) fn closed_public_commitments(&self, source: &PlayerView) -> Vec<(CardId, Card)> {
        close_commitments(
            source,
            self.giver_visible_commitments.clone(),
            &self.giver_visible_promises,
            |_, identity| Some(*identity),
        )
    }

    /// Owner-relative counterpart used only to decide whether two clues have
    /// identical outcomes for the Clarity Principle. Team coverage retains
    /// the established public projection above; equivalence is stricter and
    /// must not use identities visible only to another player.
    pub(super) fn closed_owner_commitments(&self, source: &PlayerView) -> Vec<(CardId, Card)> {
        let seed = self
            .epistemic
            .own_beliefs()
            .filter_map(|belief| {
                belief
                    .known_identity()
                    .filter(|identity| is_eventually_useful(source, *identity))
                    .map(|identity| (belief.card, identity))
            })
            .collect::<Vec<_>>();
        close_commitments(source, seed, &self.owner_promises, |closed, identities| {
            // Good Touch excludes identities already committed to other
            // useful cards, but it does not reveal which of several
            // remaining future identities this card is. In particular, a
            // purple card that could be purple 4 or purple 5 does not
            // become a promised purple 4 merely because purple 2 and 3
            // are scheduled to play.
            let claimed = closed
                .iter()
                .map(|(_, identity)| *identity)
                .collect::<IdentitySet>();
            identities.without(claimed).single()
        })
    }
}

/// Closes `seed` under `candidates`: repeatedly adds each candidate card not
/// yet closed whose `pick`ed identity has every lower connector already
/// secured, until nothing changes. Returns the closure sorted and deduplicated.
fn close_commitments<T>(
    source: &PlayerView,
    mut closed: Vec<(CardId, Card)>,
    candidates: &[(CardId, T)],
    pick: impl Fn(&[(CardId, Card)], &T) -> Option<Card>,
) -> Vec<(CardId, Card)> {
    loop {
        let mut changed = false;
        for (card, candidate) in candidates {
            if closed.iter().any(|(known, _)| known == card) {
                continue;
            }
            let Some(identity) = pick(&closed, candidate) else {
                continue;
            };
            let lower_promises_are_secured = identity
                .connectors(source.stack_heights()[identity.suit.index()])
                .all(|lower| closed.iter().any(|(_, secured)| *secured == lower));
            if lower_promises_are_secured {
                closed.push((*card, identity));
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    closed.sort_unstable_by_key(|(card, identity)| (card.index(), identity.index()));
    closed.dedup();
    closed
}

pub(super) fn projected_line_state(
    source: &PlayerView,
    projection: &CompiledObserverProjection,
) -> ProjectedLineState {
    let observer = projection.deductions.view().observer;
    let replay = &projection.replay;
    let support = GiverSupport { source, replay };
    let promised = replay
        .cards
        .explicitly_clued
        .union(&replay.cards.invisibly_clued)
        .copied()
        .collect::<Vec<_>>();
    let inferred = &projection.inferred;
    let epistemic = EpistemicState::from_analysis(&projection.deductions, inferred);
    ProjectedLineState {
        giver_visible_commitments: support.commitments(inferred),
        giver_visible_promises: support.promises(inferred, &promised),
        owner_promises: owner_promises(source, observer, &epistemic, &promised),
        owner_clued_superpositions: collect_owner_clued_superpositions(
            source, observer, &epistemic, &promised,
        ),
        epistemic,
        connection: inferred.connection,
        connection_lines: support.connection_lines(),
        playable_now: inferred.playable_now.clone(),
        chop: inferred.chops[observer.index()],
        chop_moved: replay.cards.chop_moved.materialized().clone(),
        causal_cards: causal_cards(source, replay),
    }
}

/// What the clue giver (`source`) may credit from a projected replay.
///
/// Recipient hypotheses are alternatives, not simultaneous plays. A giver
/// who sees a purple focus cannot credit a green connector that exists only
/// in the recipient's hypothetical green-focus interpretation. Owner beliefs
/// stay intact; this filters only giver-visible accounting.
struct GiverSupport<'a> {
    source: &'a PlayerView,
    replay: &'a super::HGroupState,
}

impl GiverSupport<'_> {
    fn supports(&self, connection: &super::ConnectionObligation) -> bool {
        super::sight_of(self.source, connection.focus)
            .may_be(|actual| actual == connection.focus_identity)
    }

    /// A card held only by connections the giver cannot credit.
    fn unsupported(&self, card: CardId) -> bool {
        let pending = &self.replay.pending_connections;
        !self.replay.cards.explicitly_clued.contains(&card)
            && pending
                .iter()
                .any(|connection| connection.cards.contains(&card))
            && !pending
                .iter()
                .any(|connection| connection.cards.contains(&card) && self.supports(connection))
    }

    fn connection_lines(&self) -> Vec<(PlayerId, CardId, Card, Vec<CardId>)> {
        self.replay
            .pending_connections
            .iter()
            .filter(|connection| self.supports(connection))
            .map(|connection| {
                (
                    connection.actor,
                    connection.focus,
                    connection.expected,
                    connection.cards.clone(),
                )
            })
            .collect()
    }

    /// Exact useful notes the giver's view allows, plus visible playable
    /// cards the owner already knows to play.
    fn commitments(&self, inferred: &super::HGroupInferences) -> Vec<(CardId, Card)> {
        let source = self.source;
        let mut commitments = inferred
            .cards
            .iter()
            .filter(|note| !self.unsupported(note.card))
            .filter_map(|note| {
                note.identities
                    .single()
                    .filter(|identity| {
                        super::sight_of(source, note.card).may_be(|actual| actual == *identity)
                    })
                    .filter(|identity| is_eventually_useful(source, *identity))
                    .map(|identity| (note.card, identity))
            })
            .collect::<Vec<_>>();
        commitments.extend(
            inferred
                .playable_now
                .iter()
                .filter(|card| !self.unsupported(**card))
                .filter_map(|card| {
                    source
                        .identity(*card)
                        .filter(|identity| is_playable_now(source, *identity))
                        .map(|identity| (*card, identity))
                }),
        );
        commitments.sort_unstable_by_key(|(card, identity)| (card.index(), identity.index()));
        commitments.dedup();
        commitments
    }

    /// The useful identity of each promised card, as the giver sees it.
    fn promises(
        &self,
        inferred: &super::HGroupInferences,
        promised: &[CardId],
    ) -> Vec<(CardId, Card)> {
        let source = self.source;
        let replay = self.replay;
        let mut visible = promised
            .iter()
            .copied()
            .filter(|card| !self.unsupported(*card))
            .filter_map(|card| {
                source
                    .identity(card)
                    .or_else(|| {
                        inferred
                            .card(card)
                            .and_then(|note| note.identities.single())
                    })
                    .filter(|identity| is_eventually_useful(source, *identity))
                    // Invisible alternative slots promise the connection's
                    // identity, not every visible face in the candidate list.
                    // Otherwise a red-1 layer containing a red 4 manufactures
                    // an unrelated red-4 play once the lower stack is secured.
                    .filter(|identity| {
                        replay.cards.explicitly_clued.contains(&card)
                            || !replay
                                .pending_connections
                                .active()
                                .any(|connection| connection.cards.contains(&card))
                            || replay.pending_connections.active().any(|connection| {
                                connection.cards.contains(&card) && connection.expected == *identity
                            })
                    })
                    .map(|identity| (card, identity))
            })
            .collect::<Vec<_>>();
        visible.sort_unstable_by_key(|(card, identity)| (card.index(), identity.index()));
        visible.dedup();
        visible
    }
}

/// Cards the transition of the view's latest turn added to a fact.
fn causal_cards(source: &PlayerView, replay: &super::HGroupState) -> super::CardSet {
    replay
        .transitions
        .iter()
        .rev()
        .find(|transition| Some(transition.turn) == source.history.last().map(|entry| entry.turn))
        .into_iter()
        .flat_map(|transition| transition.delta.added_cards())
        .collect()
}

/// The useful identities the observer believes each of their promised
/// cards may be.
fn owner_promises(
    source: &PlayerView,
    observer: PlayerId,
    epistemic: &EpistemicState,
    promised: &[CardId],
) -> Vec<(CardId, IdentitySet)> {
    let mut owner_promises = promised
        .iter()
        .copied()
        .filter_map(|card| {
            if card_owner(source, card) != Some(observer) {
                return None;
            }
            epistemic
                .belief(card)
                .map(|belief| belief.identities)
                .map(|identities| {
                    identities
                        .iter()
                        .filter(|identity| is_eventually_useful(source, *identity))
                        .collect::<IdentitySet>()
                })
                .filter(|identities| !identities.is_empty())
                .map(|identities| (card, identities))
        })
        .collect::<Vec<_>>();
    owner_promises.sort_unstable_by_key(|(card, _)| card.index());
    owner_promises.dedup();
    owner_promises
}

fn collect_owner_clued_superpositions(
    source: &PlayerView,
    observer: PlayerId,
    epistemic: &EpistemicState,
    clued_cards: &[CardId],
) -> Vec<(CardId, IdentitySet)> {
    let mut superpositions = clued_cards
        .iter()
        .copied()
        .filter(|card| card_owner(source, *card) == Some(observer))
        .filter_map(|card| {
            epistemic
                .belief(card)
                .map(|belief| (card, belief.identities))
        })
        .collect::<Vec<_>>();
    superpositions.sort_unstable_by_key(|(card, _)| card.index());
    superpositions.dedup();
    superpositions
}
