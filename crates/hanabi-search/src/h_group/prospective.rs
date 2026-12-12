use super::{
    Action, Arc, Card, CardId, Clue, ClueFacts, ConnectionObligation, GameStatus,
    HGroupCardInference, HGroupClueInterpretation, HGroupClueKind, HGroupInferences,
    HGroupMoveKind, HGroupProfile, HGroupSaveKind, HGroupState, IdentitySet, LogicalDeductions,
    MAX_CLUE_TOKENS, ObservedCard, ObservedEvent, ObservedHistoryEntry, PerspectiveDepth,
    PerspectiveProjector, PlayerId, PlayerView, ProspectiveTransition, Rank, RefCell, chop,
    convention_card_inferences, identity_of, infer_h_group, infer_h_group_from_replay,
    is_playable_now, next_player, replay_h_group_inner, replay_identity_is_queued,
};
use crate::information_set::HandAssignmentVisitEnd;
use std::rc::Rc;

pub(super) fn subjective_convention_cards(
    source: &PlayerView,
    profile: HGroupProfile,
    observer: PlayerId,
) -> Option<Vec<HGroupCardInference>> {
    let (deductions, replay) = subjective_h_group_replay(source, profile, observer)?;
    Some(convention_card_inferences(&deductions, &replay))
}

/// Cards that one named player is already convention-bound to play from their
/// own information. Candidate generation uses this projection instead of the
/// clue giver's visible card faces when deciding whether a proposed clue
/// creates a genuinely new Prompt.
pub(super) fn subjective_playable_cards(
    source: &PlayerView,
    profile: HGroupProfile,
    observer: PlayerId,
) -> Option<Vec<CardId>> {
    let (deductions, replay) = subjective_h_group_replay(source, profile, observer)?;
    Some(infer_h_group_from_replay(&deductions, replay, profile).playable_now)
}

fn subjective_h_group_replay(
    source: &PlayerView,
    profile: HGroupProfile,
    observer: PlayerId,
) -> Option<(LogicalDeductions, HGroupState)> {
    projected_h_group_replay_inner(
        source,
        profile,
        observer,
        PerspectiveDepth::NestedRecipients,
    )
}

pub(super) fn projected_h_group_replay(
    source: &PlayerView,
    profile: HGroupProfile,
    observer: PlayerId,
) -> Option<(LogicalDeductions, HGroupState)> {
    projected_h_group_replay_inner(
        source,
        profile,
        observer,
        PerspectiveDepth::NestedRecipients,
    )
}

#[derive(Clone)]
pub(super) struct CompiledObserverProjection {
    pub(super) deductions: Arc<LogicalDeductions>,
    pub(super) replay: HGroupState,
    pub(super) inferred: HGroupInferences,
}

impl CompiledObserverProjection {
    /// Trash includes identities already secured elsewhere, not only completed
    /// stacks. Require the owner's whole domain and no outstanding play duty.
    pub(super) fn knows_trash(&self, card: CardId, prior_promises: &super::CardSet) -> bool {
        self.inferred
            .cards
            .iter()
            .find(|note| note.card == card)
            .is_some_and(|note| {
                note.play_obligation.is_none()
                    && !note.identities.is_empty()
                    && note.identities.iter().all(|id| {
                        !super::is_eventually_useful(self.deductions.view(), id)
                            || self.deductions.view().hands.iter().flatten().any(|other| {
                                other.id != card
                                    && prior_promises.contains(&other.id)
                                    && other.identity == Some(id)
                            })
                    })
            })
    }

    /// Every identity the owner allows for this card is either useless or the
    /// exact identity of another card already promised in their own hand.
    /// They cannot see which copy is the duplicate, but they play the known
    /// copy first and then know the other is trash, so it never misplays.
    /// `knows_trash` cannot see this: the owner's own faces are hidden.
    pub(super) fn knows_own_duplicate(
        &self,
        owner: PlayerId,
        card: CardId,
        prior_promises: &super::CardSet,
    ) -> bool {
        let note = |id: CardId| self.inferred.cards.iter().find(|note| note.card == id);
        let own_exact = self.deductions.view().hands[owner.index()]
            .iter()
            .filter(|other| other.id != card && prior_promises.contains(&other.id))
            .filter_map(|other| note(other.id))
            .filter(|other| other.identities.len() == 1)
            .fold(IdentitySet::default(), |set, other| {
                set.union(other.identities)
            });
        note(card).is_some_and(|note| {
            note.play_obligation.is_none()
                && !note.identities.is_empty()
                && !note.identities.intersection(own_exact).is_empty()
                && note.identities.iter().all(|id| {
                    !super::is_eventually_useful(self.deductions.view(), id)
                        || own_exact.contains(id)
                })
        })
    }
}

/// One coherent public position with lazily materialized epistemic overlays
/// for every player. All consumers of a hypothetical share this object, so an
/// observer projection cannot be reconstructed under a different convention
/// lifecycle halfway through candidate evaluation.
#[derive(Clone)]
pub(super) struct TeamConventionSnapshot {
    source: PlayerView,
    profile: HGroupProfile,
    projections: Rc<RefCell<Vec<Option<Rc<CompiledObserverProjection>>>>>,
}

impl TeamConventionSnapshot {
    pub(super) fn new(source: PlayerView, profile: HGroupProfile) -> Self {
        let player_count = source.hands.len();
        Self {
            source,
            profile,
            projections: Rc::new(RefCell::new(vec![None; player_count])),
        }
    }

    pub(super) fn projection(&self, observer: PlayerId) -> Option<Rc<CompiledObserverProjection>> {
        if let Some(cached) = self.projections.borrow()[observer.index()].clone() {
            return Some(cached);
        }
        let (deductions, replay) = projected_h_group_replay(&self.source, self.profile, observer)?;
        let deductions = Arc::new(deductions);
        let inferred = infer_h_group_from_replay(&deductions, replay.clone(), self.profile);
        let projection = Rc::new(CompiledObserverProjection {
            deductions,
            replay,
            inferred,
        });
        self.projections.borrow_mut()[observer.index()] = Some(projection.clone());
        Some(projection)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ProspectiveClueKey {
    target: PlayerId,
    clue: Clue,
    touched: Vec<CardId>,
}

/// One hypothetical clue transition compiled exactly once by the normal
/// history reducer. Admission, recipient validation, hazard checks, and
/// strategic evaluation all query this immutable result rather than
/// independently reconstructing the clue's meaning.
#[derive(Clone)]
pub(super) struct CompiledProspectiveClue {
    action: Action,
    turn: u32,
    after: PlayerView,
    team: TeamConventionSnapshot,
    line_evidence: Rc<RefCell<CompiledLineCache>>,
    outcomes: Rc<RefCell<CompiledOutcomeCache>>,
}

type CompiledOutcomeCache = Vec<(Option<HGroupMoveKind>, Option<super::LineOutcome>)>;

type CompiledLineCache = Vec<(
    Option<HGroupMoveKind>,
    Option<Rc<super::compiled_line::CompiledLineEvidence>>,
)>;

impl CompiledProspectiveClue {
    pub(super) fn outcome(
        &self,
        source: &PlayerView,
        profile: HGroupProfile,
        baselines: &[super::line_state::ProjectedLineState],
        kind: Option<HGroupMoveKind>,
    ) -> Option<super::LineOutcome> {
        if let Some((_, result)) = self.outcomes.borrow().iter().find(|(key, _)| *key == kind) {
            return result.clone();
        }
        let result = super::clue_outcome::compile_uncached(source, profile, self, baselines, kind);
        self.outcomes.borrow_mut().push((kind, result.clone()));
        result
    }

    pub(super) const fn action(&self) -> Action {
        self.action
    }

    pub(super) fn line_evidence(
        &self,
        source: &PlayerView,
        kind: Option<HGroupMoveKind>,
    ) -> Option<Rc<super::compiled_line::CompiledLineEvidence>> {
        debug_assert_eq!(source.turn, self.turn);
        debug_assert_eq!(source.observer, self.after.observer);
        if let Some((_, cached)) = self
            .line_evidence
            .borrow()
            .iter()
            .find(|(key, _)| *key == kind)
        {
            return cached.clone();
        }
        let compiled = super::compiled_line::compile(source, self, kind).map(Rc::new);
        self.line_evidence
            .borrow_mut()
            .push((kind, compiled.clone()));
        compiled
    }

    pub(super) const fn after(&self) -> &PlayerView {
        &self.after
    }

    pub(super) fn projection(&self, observer: PlayerId) -> Option<Rc<CompiledObserverProjection>> {
        self.team.projection(observer)
    }

    pub(super) fn signal_kinds(&self, observer: PlayerId) -> Option<Vec<HGroupMoveKind>> {
        let projection = self.projection(observer)?;
        Some(
            projection
                .replay
                .signals
                .iter()
                .filter(|signal| signal.turn == self.turn)
                .map(|signal| signal.kind)
                .collect(),
        )
    }

    /// An Unnecessary Trash Push must obtain distinct cards through its push
    /// and Ignition, not force two owners to play the same identity.
    /// Use only the giver's visible cards; unknown cards prove no collision.
    /// <https://hanabi.github.io/level-24/#unnecessary-moves-with-known-trash--ignition>
    /// <https://hanabi.github.io/beginner/good-touch-principle/>
    pub(super) fn unnecessary_ignition_duplicates_play(&self, source: &PlayerView) -> bool {
        let Some(projection) = self.projection(source.observer) else {
            return false;
        };
        let mut promises = Vec::new();
        for card in projection
            .replay
            .signals
            .iter()
            .filter(|signal| {
                signal.turn == source.turn
                    && matches!(
                        signal.kind,
                        HGroupMoveKind::UnnecessaryIgnition | HGroupMoveKind::UnnecessaryMove
                    )
            })
            .flat_map(|signal| &signal.cards)
        {
            let Some(identity) = identity_of(source, *card) else {
                continue;
            };
            if promises
                .iter()
                .any(|(prior, known)| *prior != *card && *known == identity)
            {
                return true;
            }
            promises.push((*card, identity));
        }
        false
    }

    fn primary_interpretation(&self) -> Option<HGroupClueInterpretation> {
        let Action::Clue { target, .. } = self.action else {
            return None;
        };
        self.projection(target)?
            .replay
            .clues
            .iter()
            .rev()
            .find(|interpretation| interpretation.turn == self.turn)
            .cloned()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ProspectiveSaveKey {
    clue: ProspectiveClueKey,
    focus: CardId,
}

struct ProspectiveAnalysisCache {
    profile: HGroupProfile,
    baseline_team: TeamConventionSnapshot,
    clue_snapshots: Vec<(ProspectiveClueKey, Option<CompiledProspectiveClue>)>,
    save_validations: Vec<(ProspectiveSaveKey, bool)>,
}

impl ProspectiveAnalysisCache {
    fn matches(&self, source: &PlayerView, profile: HGroupProfile) -> bool {
        self.profile == profile && self.baseline_team.source == *source
    }
}

thread_local! {
    static PROSPECTIVE_ANALYSIS_CACHE: RefCell<Option<ProspectiveAnalysisCache>> =
        const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    static PROSPECTIVE_SNAPSHOT_REDUCTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct ProspectiveAnalysisCacheGuard(Option<ProspectiveAnalysisCache>);

impl Drop for ProspectiveAnalysisCacheGuard {
    fn drop(&mut self) {
        let previous = self.0.take();
        PROSPECTIVE_ANALYSIS_CACHE.with(|cache| {
            cache.replace(previous);
        });
    }
}

pub(super) fn with_prospective_analysis_cache<T>(
    source: &PlayerView,
    profile: HGroupProfile,
    operation: impl FnOnce() -> T,
) -> T {
    let replacement = ProspectiveAnalysisCache {
        profile,
        baseline_team: TeamConventionSnapshot::new(source.clone(), profile),
        clue_snapshots: Vec::new(),
        save_validations: Vec::new(),
    };
    let previous = PROSPECTIVE_ANALYSIS_CACHE.with(|cache| cache.replace(Some(replacement)));
    let _guard = ProspectiveAnalysisCacheGuard(previous);
    operation()
}

fn prospective_baseline_projection(
    source: &PlayerView,
    profile: HGroupProfile,
    observer: PlayerId,
) -> Option<Rc<CompiledObserverProjection>> {
    let cached_team = PROSPECTIVE_ANALYSIS_CACHE.with(|cache| {
        let cache = cache.borrow();
        let cache = cache.as_ref()?;
        if !cache.matches(source, profile) {
            return None;
        }
        Some(cache.baseline_team.clone())
    });
    if let Some(team) = cached_team {
        return team.projection(observer);
    }
    TeamConventionSnapshot::new(source.clone(), profile).projection(observer)
}

/// A Fix must repair the recipient's actual dangerous note, not just match
/// the true identity of a card while focusing a different slot.
/// <https://hanabi.github.io/level-3/#the-fix-clue>
pub(super) fn repairs_recipient_connection(
    source: &PlayerView,
    profile: HGroupProfile,
    giver: &HGroupInferences,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> bool {
    let Some(before) = prospective_baseline_projection(source, profile, target) else {
        return false;
    };
    let Some(connection) = before.inferred.connection else {
        return false;
    };
    // Playing our own pending layer can resolve the recipient's apparent
    // obligation. Their projection cannot see our hidden connector; do not
    // turn that uncertainty into a mandatory Fix that interrupts the layer.
    if giver.connection.is_some_and(|own| {
        own.identity == connection.identity
            || giver
                .cards
                .iter()
                .any(|card| card.card == own.card && card.identities.contains(connection.identity))
    }) {
        return false;
    }
    // A projected teammate cannot see an unknown focus in our hand. A
    // connector inferred only by filling in that missing focus is a possible
    // branch, not proof that the teammate is about to misplay.
    if giver
        .cards
        .iter()
        .any(|card| card.card == connection.focus && card.identities.iter().count() != 1)
    {
        return false;
    }
    let Some(actual) = identity_of(source, connection.card) else {
        return false;
    };
    if !before.inferred.playable_now.contains(&connection.card)
        || !is_playable_now(source, connection.identity)
        || is_playable_now(source, actual)
        || clue.matches(connection.identity)
        || !touched.contains(&connection.card)
    {
        return false;
    }
    let Some(after) = compiled_prospective_clue(source, profile, target, clue, touched) else {
        return false;
    };
    let Some(owner) = after.team.projection(target) else {
        return false;
    };
    owner.inferred.cards.iter().any(|card| {
        card.card == connection.card
            && card.focused
            && card.identities.contains(actual)
            && card.play_obligation.is_none()
            && !owner.inferred.playable_now.contains(&card.card)
    })
}

/// Reuses the current position's team projection inside one candidate
/// compilation pass. Strategic comparison and safety validation therefore
/// share the same observer reductions instead of building parallel baselines.
pub(super) fn compiled_baseline_team(
    source: &PlayerView,
    profile: HGroupProfile,
) -> TeamConventionSnapshot {
    PROSPECTIVE_ANALYSIS_CACHE.with(|cache| {
        cache
            .borrow()
            .as_ref()
            .filter(|cache| cache.matches(source, profile))
            .map_or_else(
                || TeamConventionSnapshot::new(source.clone(), profile),
                |cache| cache.baseline_team.clone(),
            )
    })
}

/// A new clue marking is not information if convention knowledge already
/// implies it. Fill-Ins require a strict, nonempty reduction in an owner's
/// effective superposition on at least one touched card.
/// <https://hanabi.github.io/level-9/#the-fill-in-clue>
pub(super) fn fill_in_narrows_superposition(
    source: &PlayerView,
    profile: HGroupProfile,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> bool {
    let Some(before) = compiled_baseline_team(source, profile).projection(target) else {
        return false;
    };
    let Some(after) = compiled_prospective_clue(source, profile, target, clue, touched)
        .and_then(|snapshot| snapshot.projection(target))
    else {
        return false;
    };
    touched.iter().any(|id| {
        let old = before.inferred.cards.iter().find(|card| card.card == *id);
        let new = after.inferred.cards.iter().find(|card| card.card == *id);
        old.zip(new).is_some_and(|(old, new)| {
            super::primary::strictly_narrows(old.identities, new.identities)
        })
    })
}

/// Applies a hypothetical clue once and materializes the recipient-relative
/// convention snapshot consumed by candidate admission, hazard checking, and
/// strategic evaluation. All consumers therefore observe the same reducer
/// result instead of independently replaying the hypothetical history.
pub(super) fn compiled_prospective_clue(
    source: &PlayerView,
    profile: HGroupProfile,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> Option<CompiledProspectiveClue> {
    let key = ProspectiveClueKey {
        target,
        clue,
        touched: touched.to_vec(),
    };
    if let Some(cached) = PROSPECTIVE_ANALYSIS_CACHE.with(|cache| {
        let cache = cache.borrow();
        let cache = cache.as_ref()?;
        (cache.matches(source, profile))
            .then(|| {
                cache
                    .clue_snapshots
                    .iter()
                    .find(|(candidate, _)| candidate == &key)
                    .map(|(_, snapshot)| snapshot.clone())
            })
            .flatten()
    }) {
        return cached;
    }

    let after = prospective_clue_view(source, target, clue, touched);
    #[cfg(test)]
    PROSPECTIVE_SNAPSHOT_REDUCTIONS.with(|count| count.set(count.get() + 1));
    let team = TeamConventionSnapshot::new(after.clone(), profile);
    let computed = team.projection(target).map(|_| CompiledProspectiveClue {
        action: Action::Clue { target, clue },
        turn: source.turn,
        after,
        team,
        line_evidence: Rc::new(RefCell::new(Vec::new())),
        outcomes: Rc::new(RefCell::new(Vec::new())),
    });
    PROSPECTIVE_ANALYSIS_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(cache) = cache.as_mut() {
            if cache.matches(source, profile) {
                cache.clue_snapshots.push((key, computed.clone()));
            }
        }
    });
    computed
}

#[cfg(test)]
mod tests {
    use hanabi_core::{FullState, standard_deck};

    use super::*;

    #[test]
    fn candidate_consumers_share_one_convention_snapshot() {
        let state = FullState::new_standard(3, standard_deck()).expect("standard game");
        let source = state.view_for(PlayerId::new(0)).expect("observer exists");
        let target = PlayerId::new(1);
        let identity = source.hands[target.index()][0]
            .identity
            .expect("teammate card is visible");
        let clue = Clue::Suit(identity.suit);
        let touched = source.hands[target.index()]
            .iter()
            .filter(|card| card.identity.is_some_and(|card| clue.matches(card)))
            .map(|card| card.id)
            .collect::<Vec<_>>();
        let focus = touched[0];

        with_prospective_analysis_cache(&source, HGroupProfile::Max, || {
            PROSPECTIVE_SNAPSHOT_REDUCTIONS.with(|count| count.set(0));
            let _ =
                prospective_clue_signal_kinds(&source, HGroupProfile::Max, target, clue, &touched);
            let _ = prospective_clue_hazard(
                &source,
                HGroupProfile::Max,
                target,
                focus,
                clue,
                &touched,
                false,
            );
            PROSPECTIVE_SNAPSHOT_REDUCTIONS.with(|count| assert_eq!(count.get(), 1));
            let first =
                compiled_prospective_clue(&source, HGroupProfile::Max, target, clue, &touched)
                    .unwrap();
            let same_position = source.clone();
            let second = compiled_prospective_clue(
                &same_position,
                HGroupProfile::Max,
                target,
                clue,
                &touched,
            )
            .unwrap();
            assert!(Rc::ptr_eq(
                &first.projection(target).unwrap(),
                &second.projection(target).unwrap()
            ));
            let first_line = first.line_evidence(&source, None).unwrap();
            let second_line = second.line_evidence(&same_position, None).unwrap();
            assert!(Rc::ptr_eq(&first_line, &second_line));
            PROSPECTIVE_SNAPSHOT_REDUCTIONS.with(|count| assert_eq!(count.get(), 1));
        });
    }

    #[test]
    fn incomplete_world_traversal_cannot_prove_contextual_save_safety() {
        assert!(exhaustive_world_validation_is_safe(
            HandAssignmentVisitEnd::Exhausted,
            false
        ));
        assert!(!exhaustive_world_validation_is_safe(
            HandAssignmentVisitEnd::Exhausted,
            true
        ));
        assert!(!exhaustive_world_validation_is_safe(
            HandAssignmentVisitEnd::LimitReached,
            false
        ));
        assert!(!exhaustive_world_validation_is_safe(
            HandAssignmentVisitEnd::VisitorStopped,
            true
        ));
    }
}

fn cached_save_validation(
    source: &PlayerView,
    profile: HGroupProfile,
    key: &ProspectiveSaveKey,
) -> Option<bool> {
    PROSPECTIVE_ANALYSIS_CACHE.with(|cache| {
        let cache = cache.borrow();
        let cache = cache.as_ref()?;
        if !cache.matches(source, profile) {
            return None;
        }
        cache
            .save_validations
            .iter()
            .find_map(|(candidate, safe)| (candidate == key).then_some(*safe))
    })
}

fn cache_save_validation(
    source: &PlayerView,
    profile: HGroupProfile,
    key: ProspectiveSaveKey,
    safe: bool,
) {
    PROSPECTIVE_ANALYSIS_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(cache) = cache.as_mut() {
            if cache.matches(source, profile) {
                cache.save_validations.push((key, safe));
            }
        }
    });
}

const fn exhaustive_world_validation_is_safe(
    end: HandAssignmentVisitEnd,
    unsafe_world_found: bool,
) -> bool {
    !unsafe_world_found && matches!(end, HandAssignmentVisitEnd::Exhausted)
}

fn projected_h_group_replay_inner(
    source: &PlayerView,
    profile: HGroupProfile,
    observer: PlayerId,
    depth: PerspectiveDepth,
) -> Option<(LogicalDeductions, HGroupState)> {
    PerspectiveProjector::new(source, profile).project(observer, depth)
}

pub(super) fn prospective_play_has_unsafe_inference(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    card: CardId,
) -> bool {
    let source = deductions.view();
    let inferred = infer_h_group(deductions, profile);
    let identity = deductions
        .possible_identities(card)
        .filter(|identities| identities.len() == 1)
        .and_then(|identities| identities.iter().next())
        .or_else(|| {
            inferred
                .cards
                .iter()
                .find(|note| note.card == card && note.identities.len() == 1)
                .and_then(|note| note.identities.iter().next())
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
pub(super) fn assumed_play_has_unsafe_inference(
    source: &PlayerView,
    profile: HGroupProfile,
    card: CardId,
    identity: Card,
) -> bool {
    (0..source.hands.len()).any(|index| {
        let following = PlayerId::new(u8::try_from(index).expect("player index"));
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
        .collect::<super::CardSet>();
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
        let distance = (following.index() + player_count - source.observer.index()) % player_count;
        let Some(successor_rank) = Rank::ALL.get(usize::from(identity.rank.number())) else {
            return false;
        };
        let successor = Card::new(identity.suit, *successor_rank);
        distance >= 2
            && source.clue_tokens > 0
            && source.hands[following.index()]
                .iter()
                .any(|card| card.id != candidate && card.identity == Some(successor))
    };
    newly_promised.any(|candidate| {
        super::sight_of(source, candidate).is_seen_as(|actual| {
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

pub(super) fn prospective_clue_marks_focus_saved(
    source: &PlayerView,
    profile: HGroupProfile,
    target: PlayerId,
    focus: CardId,
    clue: Clue,
    touched: &[CardId],
) -> bool {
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
    let Some(compiled) = compiled_prospective_clue(source, profile, target, clue, touched) else {
        return false;
    };
    if !compiled.projection(target).is_some_and(|projection| {
        projection.inferred.is_saved(focus)
            && super::sight_of(source, focus).is_seen_as(|actual| {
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
                            HGroupSaveKind::Five | HGroupSaveKind::Two | HGroupSaveKind::Critical
                        )
                    ) || matches!(interpretation.kind, HGroupClueKind::PlayOrSave)
                        && !interpretation.save_identities.is_empty()
                        && (matches!(clue, Clue::Rank(Rank::Two | Rank::Five))
                            || interpretation.save_identities.iter().all(|identity| {
                                super::is_critical_save_identity(source, identity)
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
    let Some(visit) =
        PerspectiveProjector::new(source, profile).visit_source_hand_worlds(256, |world| {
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
        })
    else {
        cache_save_validation(source, profile, key, false);
        return false;
    };
    let safe = exhaustive_world_validation_is_safe(visit.end, unsafe_world_found);
    cache_save_validation(source, profile, key, safe);
    safe
}

/// Exact convention signals the recipient would attach to a hypothetical
/// clue. Candidate generation uses the same reducer as replay instead of
/// maintaining a second, inevitably incomplete catalog of Max-only moves.
pub(super) fn prospective_clue_signal_kinds(
    source: &PlayerView,
    profile: HGroupProfile,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> Vec<HGroupMoveKind> {
    let Some(snapshot) = compiled_prospective_clue(source, profile, target, clue, touched) else {
        return Vec::new();
    };
    snapshot.signal_kinds(target).unwrap_or_default()
}

/// Convention names recognized anywhere on the team after a hypothetical
/// clue. Some moves are deliberately hidden from the clue receiver: the
/// Bluff actor recognizes a Bluff, while observers who can see a layered
/// connector recognize a Clandestine Finesse. Candidate classification must
/// retain those signals even when the recipient can only write the ordinary
/// delayed Play interpretation.
/// The giver's own recognition of a Tempo Clue, compiled prospectively. This
/// is the single meaning candidate generation and Minimum Clue Value use.
/// <https://hanabi.github.io/level-6/#the-tempo-clue>
pub(super) fn prospective_tempo_reading(
    source: &PlayerView,
    profile: HGroupProfile,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> Option<super::facts::TempoRecord> {
    compiled_prospective_clue(source, profile, target, clue, touched)?
        .projection(source.current_player)?
        .replay
        .cards
        .facts
        .tempo_reading(source.turn)
}

pub(super) fn prospective_team_clue_signal_kinds(
    source: &PlayerView,
    profile: HGroupProfile,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> Vec<HGroupMoveKind> {
    let Some(snapshot) = compiled_prospective_clue(source, profile, target, clue, touched) else {
        return Vec::new();
    };
    let mut kinds = Vec::new();
    for player in 0..source.hands.len() {
        let observer =
            PlayerId::new(u8::try_from(player).expect("standard Hanabi has at most five players"));
        let Some(signals) = snapshot.signal_kinds(observer) else {
            continue;
        };
        for kind in signals {
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
    }
    kinds
}

/// A blind reactor's inferred obligation cannot license the giver to play
/// visible trash. Check the reactor's own interpretation against only faces
/// visible to the giver, including named meanings replacing the ordinary clue.
/// <https://hanabi.github.io/extras/ejections/#the-trash-ejection>
pub(super) fn prospective_clue_forces_visible_trash(
    source: &PlayerView,
    profile: HGroupProfile,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> bool {
    let Some(snapshot) = compiled_prospective_clue(source, profile, target, clue, touched) else {
        return false;
    };
    source.hands.iter().enumerate().any(|(index, hand)| {
        let observer = PlayerId::new(u8::try_from(index).expect("at most five players"));
        let Some(projection) = snapshot.projection(observer) else {
            return false;
        };
        hand.iter().any(|card| {
            card.identity
                .is_some_and(|identity| super::card_is_trash(source, identity))
                && projection.replay.cards.forced_playable.contains(&card.id)
                && projection.replay.signals.iter().any(|signal| {
                    signal.turn == source.turn
                        && signal.target == Some(observer)
                        && signal.cards.first() == Some(&card.id)
                })
        })
    })
}

/// An Ejection must have a demonstrable reactor, not merely appear in one
/// observer's speculative signal list. In a partial-world forecast, an unseen
/// teammate card cannot be credited as a successful blind play.
/// <https://hanabi.github.io/extras/ejection-extensions/#the-out-of-position-ejection>
pub(super) fn prospective_ejection_is_demonstrable(
    source: &PlayerView,
    profile: HGroupProfile,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
    kind: HGroupMoveKind,
) -> bool {
    let Some(snapshot) = compiled_prospective_clue(source, profile, target, clue, touched) else {
        return false;
    };
    // A recipient acting before any reactor cannot interpret this as a Fix
    // while candidate admission assumes they understand an Ejection.
    if target == next_player(source.observer, source.hands.len())
        && snapshot
            .signal_kinds(target)
            .is_some_and(|kinds| kinds.contains(&HGroupMoveKind::FixClue))
    {
        return false;
    }
    (0..source.hands.len()).any(|player| {
        let actor = PlayerId::new(u8::try_from(player).expect("at most five players"));
        let Some(projection) = snapshot.projection(actor) else {
            return false;
        };
        projection.replay.signals.iter().any(|signal| {
            signal.turn == source.turn
                && signal.kind == kind
                && signal.target == Some(actor)
                && signal.cards.first().is_some_and(|card| {
                    super::sight_of(source, *card)
                        .is_seen_as(|identity| is_playable_now(source, identity))
                        && projection.inferred.playable_now.contains(card)
                })
        })
    })
}

/// Card ordered to blind-play by a team-recognized Stacked Ejection or
/// Stacked Discharge in a hypothetical clue.
pub(super) fn prospective_stacked_ejection_card(
    source: &PlayerView,
    profile: HGroupProfile,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> Option<CardId> {
    let turn = source.turn;
    let snapshot = compiled_prospective_clue(source, profile, target, clue, touched)?;
    for player in 0..source.hands.len() {
        let observer =
            PlayerId::new(u8::try_from(player).expect("standard Hanabi has at most five players"));
        let Some(projection) = snapshot.team.projection(observer) else {
            continue;
        };
        if let Some(card) = projection
            .replay
            .signals
            .iter()
            .find(|signal| {
                signal.turn == turn
                    && matches!(
                        signal.kind,
                        HGroupMoveKind::StackedEjection | HGroupMoveKind::StackedDischarge
                    )
            })
            .and_then(|signal| signal.cards.first().copied())
        {
            return Some(card);
        }
    }
    None
}

/// Primary meaning assigned by the same replay reducer that handles a real
/// clue. Candidate admission uses this instead of maintaining a second
/// Play/Save/Fix precedence ladder.
pub(super) fn prospective_clue_primary_kind(
    source: &PlayerView,
    profile: HGroupProfile,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> Option<super::HGroupClueKind> {
    compiled_prospective_clue(source, profile, target, clue, touched)?
        .primary_interpretation()
        .map(|interpretation| interpretation.kind)
}

/// Complete primary interpretation assigned by the recipient-side replay.
/// Candidate construction uses this when convention focus differs from the
/// raw physical focus (for example, a Focus Inversion).
pub(super) fn prospective_clue_primary_interpretation(
    source: &PlayerView,
    profile: HGroupProfile,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> Option<super::HGroupClueInterpretation> {
    compiled_prospective_clue(source, profile, target, clue, touched)?.primary_interpretation()
}

pub(super) fn prospective_clue_has_unsafe_connection(
    source: &PlayerView,
    profile: HGroupProfile,
    target: PlayerId,
    focus: CardId,
    clue: Clue,
    touched: &[CardId],
    expect_immediate_focus: bool,
) -> bool {
    let hazard = prospective_clue_hazard(
        source,
        profile,
        target,
        focus,
        clue,
        touched,
        expect_immediate_focus,
    );
    hazard.is_some()
}

thread_local! {
    static CHECKING_RECIPIENT_ARRIVAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Admission may need the next player's response, not a static clue-time
/// note. Reuse the ordinary policy and symbolic transition: all draws stay
/// blank and each actor chooses from their own perspective. Nested candidate
/// checks retain conservative snapshot validation rather than recursively
/// launching another policy search. A missing transition is unknown, not safe.
pub(super) fn project_recipient_arrival(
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
        let action = super::select_h_group_action(&deductions, profile)?;
        if let Action::Play(card) = action {
            if super::sight_of(&position, card).is_seen_as(|identity| {
                touched.iter().any(|touched| {
                    *touched != card && identity_of(&position, *touched) == Some(identity)
                })
            }) {
                // Resolving a branch cannot erase the duplicate blind play
                // it actually executed while the other copy was touched.
                return None;
            }
        }
        let (after, consequence) = super::symbolic_line::apply_symbolic_action(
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

/// A clue may create a play by leaving a newly locked recipient at zero
/// tokens, rather than by immediately promising its focus. Use the ordinary
/// recipient policy at their actual arrival; never fill unknown draws.
/// <https://hanabi.github.io/level-9/#the-anxiety-play-forcing-a-locked-player-to-play>
pub(super) fn prospective_anxiety_play(
    source: &PlayerView,
    profile: HGroupProfile,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> Option<CardId> {
    if source.clue_tokens != 1 || !super::rule_enabled(profile, super::HGroupRuleId::Stalling) {
        return None;
    }
    let after = prospective_clue_view(source, target, clue, touched);
    let arrival = project_recipient_arrival(&after, profile, target, touched)?;
    let projection = arrival.projection(target)?;
    let Action::Play(card) = super::select_h_group_action(&projection.deductions, profile)? else {
        return None;
    };
    (projection.inferred.cards.iter().any(|note| {
        note.card == card && note.play_obligation == Some(super::HGroupPlayObligation::Anxiety)
    }) && super::sight_of(source, card)
        .is_seen_as(|identity| is_playable_now(projection.deductions.view(), identity)))
    .then_some(card)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ProspectiveClueHazard {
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
        let observer =
            PlayerId::new(u8::try_from(player).expect("standard Hanabi has at most five players"));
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
            let settled_identity = identity_of(source, interpretation.focus)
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
                        .cards
                        .iter()
                        .find(|card| {
                            card.card == interpretation.focus && card.identities.len() == 1
                        })
                        .and_then(|card| card.identities.iter().next())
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
                    baseline_possible_promises =
                        baseline_possible_promises.union(IdentitySet::singleton(identity));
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
    let next = next_player(source.current_player, source.hands.len());
    target != next
        && (0..source.hands.len()).any(|player| {
            let observer = PlayerId::new(u8::try_from(player).expect("player index"));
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

pub(super) fn prospective_clue_hazard(
    source: &PlayerView,
    profile: HGroupProfile,
    target: PlayerId,
    focus: CardId,
    clue: Clue,
    touched: &[CardId],
    expect_immediate_focus: bool,
) -> Option<ProspectiveClueHazard> {
    let Some(snapshot) = compiled_prospective_clue(source, profile, target, clue, touched) else {
        return Some(ProspectiveClueHazard::ProjectionFailed);
    };
    let Some(initial_recipient) = snapshot.team.projection(target) else {
        return Some(ProspectiveClueHazard::ProjectionFailed);
    };
    let Some(baseline) = prospective_baseline_projection(source, profile, target) else {
        return Some(ProspectiveClueHazard::ProjectionFailed);
    };
    let arrival = (expect_immediate_focus
        && snapshot.after.current_player != target
        && !initial_recipient.inferred.playable_now.contains(&focus))
    .then(|| project_recipient_arrival(&snapshot.after, profile, target, touched))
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
            source: if arrival.is_some() {
                after_clue
            } else {
                source
            },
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
        profile,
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
        && super::sight_of(source, focus).is_seen_as(|identity| is_playable_now(source, identity))
        && recipient_follow_up_is_unsafe(source, after_clue, profile, target, focus)
    {
        return Some(ProspectiveClueHazard::RecipientWrongConnection);
    }
    if other_player_projection_is_unsafe(source, after_clue, profile, target, team) {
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
            && touched.iter().any(|card| {
                !connection.cards.contains(card)
                    && identity_of(source, *card) == Some(connection.expected)
                    // A collateral card the recipient knows is trash carries
                    // no competing play promise. Keep checking genuinely new
                    // duplicate promises, using pre-clue Good Touch evidence.
                    && !recipient.knows_trash(*card, &baseline.replay.promptable())
            })
    }) {
        return Some(ProspectiveClueHazard::DuplicateGoodTouchPromise);
    }
    if touched.len() <= 1 {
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
                super::sight_of(source, card).is_seen_as(|actual| {
                    actual != connection.expected && !is_playable_now(source, actual)
                })
            })
        })
        .then_some(ProspectiveClueHazard::FalseConnectionIdentity)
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
    let Some(identity) = identity_of(source, focus) else {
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
        super::sight_of(source, card).is_seen_as(|actual| !is_playable_now(&after_play, actual))
    }) || inferred.connection.is_some_and(|connection| {
        super::sight_of(source, connection.card).is_seen_as(|actual| {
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
    inferred.cards.iter().any(|note| {
        note.card == focus
            && !note.identities.is_empty()
            && note
                .identities
                .iter()
                .all(|identity| is_playable_now(source, identity))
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
        && super::sight_of(source, focus).is_seen_as(|actual| is_playable_now(source, actual))
        && !inferred.playable_now.contains(&focus)
        && !focus_known_playable;
    let competing_connection = expect_immediate_focus
        && !focus_known_playable
        && super::sight_of(source, focus).is_seen_as(|actual| is_playable_now(source, actual))
        && [
            super::HGroupMoveKind::Prompt,
            super::HGroupMoveKind::Finesse,
            super::HGroupMoveKind::ReverseFinesse,
            super::HGroupMoveKind::SelfFinesse,
            super::HGroupMoveKind::LayeredFinesse,
            super::HGroupMoveKind::Bluff,
            super::HGroupMoveKind::DoubleBluff,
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
            super::sight_of(source, *card).is_seen_as(|actual| !identities.contains(actual))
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
                let after_note = inferred.cards.iter().find(|note| note.card == *card);
                let before_note = baseline_inferred
                    .cards
                    .iter()
                    .find(|note| note.card == *card);
                after_note.map(|note| note.identities) != before_note.map(|note| note.identities)
            })
            .any(|card| {
                super::sight_of(source, card).is_seen_as(|actual| !is_playable_now(source, actual))
            });
    let wrong_connection = !intervening_predecessor
        && inferred.connection.is_some_and(|connection| {
            super::sight_of(source, connection.card).is_seen_as(|actual| {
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
    identity_of(source, focus)
        .filter(|identity| identity.rank != Rank::One)
        .is_some_and(|focus_identity| {
            let predecessor = Card::new(
                focus_identity.suit,
                Rank::ALL[focus_identity.rank.index() - 1],
            );
            let target = source
                .hands
                .iter()
                .position(|hand| hand.iter().any(|candidate| candidate.id == focus));
            target.is_some_and(|target| {
                (1..source.hands.len())
                    .map(|distance| (source.current_player.index() + distance) % source.hands.len())
                    .take_while(|player| *player != target)
                    .any(|player| {
                        replay.hands[player].iter().copied().any(|card| {
                            (replay.cards.already_playing.contains(&card)
                                || replay.cards.explicitly_clued.contains(&card))
                                && identity_of(source, card) == Some(predecessor)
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
        let observer =
            PlayerId::new(u8::try_from(player).expect("standard Hanabi has at most five players"));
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
                super::sight_of(source, card)
                    .is_seen_as(|actual| !is_playable_now(after_clue, actual))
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
                .iter()
                .any(|pending| {
                    pending.actor == observer
                        && pending.cards.contains(&connection.card)
                        && pending.expected == connection.identity
                        && other_projection
                            .replay
                            .pending_connections
                            .is_active(pending)
                        && other_projection
                            .replay
                            .pending_connections
                            .provenance(pending.promise)
                            .is_some_and(|origin| origin.created_turn < source.turn)
                })
            {
                return false;
            }
            let height = other_projection.deductions.view().play_stacks
                [connection.identity.suit.index()]
            .len();
            let connection_is_reachable =
                (height + 1..usize::from(connection.identity.rank.number())).all(|rank| {
                    replay_identity_is_queued(
                        other_projection.deductions.view(),
                        &other_projection.replay,
                        Card::new(connection.identity.suit, Rank::ALL[rank - 1]),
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
                    || super::sight_of(source, connection.card).is_seen_as(|actual| {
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

pub(super) fn prospective_clue_view(
    source: &PlayerView,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> PlayerView {
    ProspectiveTransition::clue(source, target, clue, touched)
}

pub(super) fn prospective_play_view(
    source: &PlayerView,
    player: PlayerId,
    card: CardId,
    identity: Card,
) -> PlayerView {
    ProspectiveTransition::successful_play(source, player, card, identity)
}

/// Inputs for one actor-relative reconstruction immediately before a public
/// action. Bundling them prevents callers from pairing history, hands, clue
/// facts, or deck size from different temporal snapshots.
#[derive(Clone, Copy)]
pub(super) struct SubjectiveReplayRequest<'a> {
    pub(super) source: &'a PlayerView,
    pub(super) profile: HGroupProfile,
    pub(super) observer: PlayerId,
    pub(super) history: &'a [ObservedHistoryEntry],
    pub(super) hands: &'a [Vec<CardId>],
    pub(super) facts: &'a [ClueFacts],
    pub(super) deck_size: usize,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct SubjectiveActionContext {
    pub(super) chop: Option<CardId>,
    pub(super) known_identity: Option<Card>,
}

/// Reconstructs the actor's chop and exact knowledge in one replay. Special
/// discard rules must consume this result rather than an observing teammate's
/// visible card faces.
pub(super) fn subjective_action_context_before(
    request: SubjectiveReplayRequest<'_>,
    card: CardId,
) -> Option<SubjectiveActionContext> {
    let (deductions, replay) = subjective_h_group_replay_before_action(
        request.source,
        request.profile,
        request.observer,
        request.history,
        request.hands,
        request.facts,
        request.deck_size,
    )?;
    let promptable = replay.promptable();
    let gotten = replay.gotten_from(&promptable);
    let actor_chop = chop(&replay.hands[request.observer.index()], &gotten);
    let known_identity = convention_card_inferences(&deductions, &replay)
        .into_iter()
        .find(|inference| inference.card == card)
        .and_then(|inference| {
            (inference.identities.len() == 1)
                .then(|| inference.identities.iter().next())
                .flatten()
        });
    Some(SubjectiveActionContext {
        chop: actor_chop,
        known_identity,
    })
}

fn subjective_h_group_replay_before_action(
    source: &PlayerView,
    profile: HGroupProfile,
    observer: PlayerId,
    history: &[ObservedHistoryEntry],
    hands: &[Vec<CardId>],
    facts: &[ClueFacts],
    deck_size: usize,
) -> Option<(LogicalDeductions, HGroupState)> {
    let view = subjective_view_before_action(source, observer, history, hands, facts, deck_size);
    let deductions = LogicalDeductions::new(view).ok()?;
    let replay = replay_h_group_inner(&deductions, profile, PerspectiveDepth::ObserverOnly, false);
    Some((deductions, replay))
}

/// Reconstructs a past legal observation without importing later actions or
/// the modeled player's hidden faces. The caller may supply a conditional
/// source hand, but that hand is hidden again if it belongs to `observer`.
pub(super) fn subjective_view_before_action(
    source: &PlayerView,
    observer: PlayerId,
    history: &[ObservedHistoryEntry],
    hands: &[Vec<CardId>],
    facts: &[ClueFacts],
    deck_size: usize,
) -> PlayerView {
    let observed_hands = hands
        .iter()
        .enumerate()
        .map(|(player, hand)| {
            hand.iter()
                .map(|card| ObservedCard {
                    id: *card,
                    identity: (player != observer.index())
                        .then(|| identity_of(source, *card))
                        .flatten(),
                    clues: facts[card.index()],
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let projected_history = history
        .iter()
        .cloned()
        .map(|mut entry| {
            if let ObservedEvent::Drew {
                player,
                card,
                identity,
            } = &mut entry.event
            {
                *identity = (*player != observer)
                    .then(|| identity_of(source, *card))
                    .flatten();
            }
            entry
        })
        .collect::<Vec<_>>();
    let mut play_stacks: [Vec<(CardId, Card)>; 5] = std::array::from_fn(|_| Vec::new());
    let mut discard_pile = Vec::new();
    let mut clue_tokens = MAX_CLUE_TOKENS;
    let mut strikes = 0;
    for entry in history {
        match entry.event {
            ObservedEvent::Clued { .. } => clue_tokens = clue_tokens.saturating_sub(1),
            ObservedEvent::Played {
                card,
                identity,
                successful: true,
                ..
            } => {
                play_stacks[identity.suit.index()].push((card, identity));
                if identity.rank == Rank::Five {
                    clue_tokens = clue_tokens.saturating_add(1).min(MAX_CLUE_TOKENS);
                }
            }
            ObservedEvent::Played {
                card,
                identity,
                successful: false,
                ..
            } => {
                discard_pile.push((card, identity));
                strikes += 1;
            }
            ObservedEvent::Discarded { card, identity, .. } => {
                discard_pile.push((card, identity));
                clue_tokens = clue_tokens.saturating_add(1).min(MAX_CLUE_TOKENS);
            }
            ObservedEvent::Drew { .. } => {}
        }
    }
    PlayerView {
        observer,
        current_player: observer,
        turn: history
            .last()
            .map_or(0, |entry| entry.turn.saturating_add(1)),
        hands: observed_hands,
        deck_size,
        play_stacks,
        discard_pile,
        clue_tokens,
        strikes,
        final_turns_remaining: None,
        status: GameStatus::InProgress,
        history: projected_history,
    }
}
