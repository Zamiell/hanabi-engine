//! Compiled team projections of the current position and of prospective
//! clues, cached for one candidate compilation pass.

use super::{
    Action, Arc, CardId, Clue, HGroupClueInterpretation, HGroupInferences, HGroupMoveKind,
    HGroupProfile, HGroupState, IdentitySet, LogicalDeductions, PlayerId, PlayerView, Rc, RefCell,
    infer_h_group_from_replay, is_playable_now, projected_h_group_replay, prospective_clue_view,
};
use crate::h_group;

#[derive(Clone)]
pub(in crate::h_group) struct CompiledObserverProjection {
    pub(in crate::h_group) deductions: Arc<LogicalDeductions>,
    pub(in crate::h_group) replay: HGroupState,
    pub(in crate::h_group) inferred: HGroupInferences,
}

impl CompiledObserverProjection {
    /// Trash includes identities already secured elsewhere, not only completed
    /// stacks. Require the owner's whole domain and no outstanding play duty.
    pub(in crate::h_group) fn knows_trash(
        &self,
        card: CardId,
        prior_promises: &h_group::model::CardSet,
    ) -> bool {
        self.inferred.card(card).is_some_and(|note| {
            note.play_obligation.is_none()
                && note.identities.all_nonempty(|id| {
                    !h_group::identity::is_eventually_useful(self.deductions.view(), id)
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
    pub(in crate::h_group) fn knows_own_duplicate(
        &self,
        owner: PlayerId,
        card: CardId,
        prior_promises: &h_group::model::CardSet,
    ) -> bool {
        let note = |id: CardId| self.inferred.card(id);
        let own_exact = self.deductions.view().hands[owner.index()]
            .iter()
            .filter(|other| other.id != card && prior_promises.contains(&other.id))
            .filter_map(|other| note(other.id))
            .filter_map(|other| other.identities.single())
            .collect::<IdentitySet>();
        note(card).is_some_and(|note| {
            note.play_obligation.is_none()
                && !note.identities.intersection(own_exact).is_empty()
                && note.identities.all_nonempty(|id| {
                    !h_group::identity::is_eventually_useful(self.deductions.view(), id)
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
pub(in crate::h_group) struct TeamConventionSnapshot {
    pub(super) source: PlayerView,
    profile: HGroupProfile,
    projections: Rc<RefCell<Vec<Option<Rc<CompiledObserverProjection>>>>>,
}

impl TeamConventionSnapshot {
    pub(in crate::h_group) fn new(source: PlayerView, profile: HGroupProfile) -> Self {
        let player_count = source.hands.len();
        Self {
            source,
            profile,
            projections: Rc::new(RefCell::new(vec![None; player_count])),
        }
    }

    pub(in crate::h_group) fn projection(
        &self,
        observer: PlayerId,
    ) -> Option<Rc<CompiledObserverProjection>> {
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

/// A hypothetical clue from the observer of `source`: who receives it, what
/// it names, and which cards it touches. Every prospective query about the
/// same clue takes these together, under the same convention profile.
#[derive(Clone, Copy)]
pub(in crate::h_group) struct ProspectiveClue<'a> {
    pub(super) source: &'a PlayerView,
    pub(super) profile: HGroupProfile,
    pub(super) target: PlayerId,
    pub(super) clue: Clue,
    pub(super) touched: &'a [CardId],
}

impl<'a> ProspectiveClue<'a> {
    pub(in crate::h_group) const fn new(
        source: &'a PlayerView,
        profile: HGroupProfile,
        target: PlayerId,
        clue: Clue,
        touched: &'a [CardId],
    ) -> Self {
        Self {
            source,
            profile,
            target,
            clue,
            touched,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ProspectiveClueKey {
    pub(super) target: PlayerId,
    pub(super) clue: Clue,
    pub(super) touched: Vec<CardId>,
}

/// One hypothetical clue transition compiled exactly once by the normal
/// history reducer. Admission, recipient validation, hazard checks, and
/// strategic evaluation all query this immutable result rather than
/// independently reconstructing the clue's meaning.
#[derive(Clone)]
pub(in crate::h_group) struct CompiledProspectiveClue {
    action: Action,
    turn: u32,
    pub(super) after: PlayerView,
    pub(super) team: TeamConventionSnapshot,
    line_evidence: Rc<RefCell<CompiledLineCache>>,
    outcomes: Rc<RefCell<CompiledOutcomeCache>>,
}

type CompiledOutcomeCache = Vec<(
    Option<HGroupMoveKind>,
    Option<h_group::outcome::LineOutcome>,
)>;

type CompiledLineCache = Vec<(
    Option<HGroupMoveKind>,
    Option<Rc<h_group::compiled_line::CompiledLineEvidence>>,
)>;

impl CompiledProspectiveClue {
    pub(in crate::h_group) fn outcome(
        &self,
        source: &PlayerView,
        profile: HGroupProfile,
        baselines: &[h_group::line_state::ProjectedLineState],
        kind: Option<HGroupMoveKind>,
    ) -> Option<h_group::outcome::LineOutcome> {
        if let Some((_, result)) = self.outcomes.borrow().iter().find(|(key, _)| *key == kind) {
            return result.clone();
        }
        let result =
            h_group::clue_outcome::compile_uncached(source, profile, self, baselines, kind);
        self.outcomes.borrow_mut().push((kind, result.clone()));
        result
    }

    pub(in crate::h_group) const fn action(&self) -> Action {
        self.action
    }

    pub(in crate::h_group) fn line_evidence(
        &self,
        source: &PlayerView,
        kind: Option<HGroupMoveKind>,
    ) -> Option<Rc<h_group::compiled_line::CompiledLineEvidence>> {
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
        let compiled = h_group::compiled_line::compile(source, self, kind).map(Rc::new);
        self.line_evidence
            .borrow_mut()
            .push((kind, compiled.clone()));
        compiled
    }

    pub(in crate::h_group) const fn after(&self) -> &PlayerView {
        &self.after
    }

    pub(in crate::h_group) fn projection(
        &self,
        observer: PlayerId,
    ) -> Option<Rc<CompiledObserverProjection>> {
        self.team.projection(observer)
    }

    pub(in crate::h_group) fn signal_kinds(
        &self,
        observer: PlayerId,
    ) -> Option<Vec<HGroupMoveKind>> {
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

    /// Every signal kind any of the first `players` players records for
    /// this clue, in player order and without repeats.
    pub(in crate::h_group) fn team_signal_kinds(&self, players: usize) -> Vec<HGroupMoveKind> {
        let mut kinds = Vec::new();
        for player in 0..players {
            let Some(projection) = self.projection(PlayerId::from_index(player)) else {
                continue;
            };
            for signal in projection.replay.signals.iter() {
                if signal.turn == self.turn && !kinds.contains(&signal.kind) {
                    kinds.push(signal.kind);
                }
            }
        }
        kinds
    }

    /// An Unnecessary Trash Push must obtain distinct cards through its push
    /// and Ignition, not force two owners to play the same identity.
    /// Use only the giver's visible cards; unknown cards prove no collision.
    /// <https://hanabi.github.io/level-24/#unnecessary-moves-with-known-trash--ignition>
    /// <https://hanabi.github.io/beginner/good-touch-principle/>
    pub(in crate::h_group) fn unnecessary_ignition_duplicates_play(
        &self,
        source: &PlayerView,
    ) -> bool {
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
            let Some(identity) = source.identity(*card) else {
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

    /// A blind reactor's inferred obligation cannot license the giver to play
    /// visible trash. Check the reactor's own interpretation against only faces
    /// visible to the giver, including named meanings replacing the ordinary clue.
    /// <https://hanabi.github.io/extras/ejections/#the-trash-ejection>
    pub(in crate::h_group) fn forces_visible_trash(&self, source: &PlayerView) -> bool {
        source.hands.iter().enumerate().any(|(index, hand)| {
            let observer = PlayerId::from_index(index);
            let Some(projection) = self.projection(observer) else {
                return false;
            };
            hand.iter().any(|card| {
                card.identity
                    .is_some_and(|identity| h_group::identity::card_is_trash(source, identity))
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
    pub(in crate::h_group) fn ejection_is_demonstrable(
        &self,
        source: &PlayerView,
        target: PlayerId,
        kind: HGroupMoveKind,
    ) -> bool {
        // A recipient acting before any reactor cannot interpret this as a Fix
        // while candidate admission assumes they understand an Ejection.
        if target == source.observer.next_player(source.hands.len())
            && self
                .signal_kinds(target)
                .is_some_and(|kinds| kinds.contains(&HGroupMoveKind::FixClue))
        {
            return false;
        }
        (0..source.hands.len()).any(|player| {
            let actor = PlayerId::from_index(player);
            let Some(projection) = self.projection(actor) else {
                return false;
            };
            projection.replay.signals.iter().any(|signal| {
                signal.turn == source.turn
                    && signal.kind == kind
                    && signal.target == Some(actor)
                    && signal.cards.first().is_some_and(|card| {
                        h_group::identity::sight_of(source, *card)
                            .is_seen_as(|identity| is_playable_now(source, identity))
                            && projection.inferred.playable_now.contains(card)
                    })
            })
        })
    }

    /// Card ordered to blind-play by a team-recognized Stacked Ejection or
    /// Stacked Discharge.
    pub(in crate::h_group) fn stacked_ejection_card(&self, source: &PlayerView) -> Option<CardId> {
        (0..source.hands.len()).find_map(|player| {
            let observer = PlayerId::from_index(player);
            self.projection(observer)?
                .replay
                .signals
                .iter()
                .find(|signal| {
                    signal.turn == source.turn
                        && matches!(
                            signal.kind,
                            HGroupMoveKind::StackedEjection | HGroupMoveKind::StackedDischarge
                        )
                })
                .and_then(|signal| signal.cards.first().copied())
        })
    }

    pub(super) fn primary_interpretation(&self) -> Option<HGroupClueInterpretation> {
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
pub(super) struct ProspectiveSaveKey {
    pub(super) clue: ProspectiveClueKey,
    pub(super) focus: CardId,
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
    pub(super) static PROSPECTIVE_SNAPSHOT_REDUCTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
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

pub(in crate::h_group) fn with_prospective_analysis_cache<T>(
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

pub(super) fn prospective_baseline_projection(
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

impl ProspectiveClue<'_> {
    /// A Fix must repair the recipient's actual dangerous note, not just match
    /// the true identity of a card while focusing a different slot.
    /// <https://hanabi.github.io/level-3/#the-fix-clue>
    pub(in crate::h_group) fn repairs_recipient_connection(self, giver: &HGroupInferences) -> bool {
        let Self {
            source,
            profile,
            target,
            clue,
            touched,
        } = self;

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
                || giver.cards.iter().any(|card| {
                    card.card == own.card && card.identities.contains(connection.identity)
                })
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
        let Some(actual) = source.identity(connection.card) else {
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
        let Some(after) = self.compile() else {
            return false;
        };
        let Some(owner) = after.team.projection(target) else {
            return false;
        };
        owner.inferred.card(connection.card).is_some_and(|card| {
            card.focused
                && card.identities.contains(actual)
                && card.play_obligation.is_none()
                && !owner.inferred.playable_now.contains(&card.card)
        })
    }

    /// A new clue marking is not information if convention knowledge already
    /// implies it. Fill-Ins require a strict, nonempty reduction in an owner's
    /// effective superposition on at least one touched card.
    /// <https://hanabi.github.io/level-9/#the-fill-in-clue>
    pub(in crate::h_group) fn fill_in_narrows_superposition(self) -> bool {
        let Self {
            source,
            profile,
            target,
            touched,
            ..
        } = self;
        let Some(before) = compiled_baseline_team(source, profile).projection(target) else {
            return false;
        };
        let Some(after) = self
            .compile()
            .and_then(|snapshot| snapshot.projection(target))
        else {
            return false;
        };
        touched.iter().any(|id| {
            let old = before.inferred.card(*id);
            let new = after.inferred.card(*id);
            old.zip(new).is_some_and(|(old, new)| {
                h_group::primary::strictly_narrows(old.identities, new.identities)
            })
        })
    }

    /// Applies a hypothetical clue once and materializes the recipient-relative
    /// convention snapshot consumed by candidate admission, hazard checking, and
    /// strategic evaluation. All consumers therefore observe the same reducer
    /// result instead of independently replaying the hypothetical history.
    pub(in crate::h_group) fn compile(self) -> Option<CompiledProspectiveClue> {
        let Self {
            source,
            profile,
            target,
            clue,
            touched,
        } = self;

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
            if let Some(cache) = cache.as_mut()
                && cache.matches(source, profile)
            {
                cache.clue_snapshots.push((key, computed.clone()));
            }
        });
        computed
    }

    /// Exact convention signals the recipient would attach to a hypothetical
    /// clue. Candidate generation uses the same reducer as replay instead of
    /// maintaining a second, inevitably incomplete catalog of Max-only moves.
    pub(in crate::h_group) fn signal_kinds(self) -> Vec<HGroupMoveKind> {
        let Self { target, .. } = self;
        let Some(snapshot) = self.compile() else {
            return Vec::new();
        };
        snapshot.signal_kinds(target).unwrap_or_default()
    }

    /// The giver's own recognition of a Tempo Clue, compiled prospectively. This
    /// is the single meaning candidate generation and Minimum Clue Value use.
    /// <https://hanabi.github.io/level-6/#the-tempo-clue>
    pub(in crate::h_group) fn tempo_reading(self) -> Option<h_group::facts::TempoRecord> {
        let Self { source, .. } = self;
        self.compile()?
            .projection(source.current_player)?
            .replay
            .cards
            .facts
            .tempo_reading(source.turn)
    }

    /// Convention names recognized anywhere on the team after a hypothetical
    /// clue. Some moves are deliberately hidden from the clue receiver: the
    /// Bluff actor recognizes a Bluff, while observers who can see a layered
    /// connector recognize a Clandestine Finesse. Candidate classification must
    /// retain those signals even when the recipient can only write the ordinary
    /// delayed Play interpretation.
    pub(in crate::h_group) fn team_signal_kinds(self) -> Vec<HGroupMoveKind> {
        let Self { source, .. } = self;
        let Some(snapshot) = self.compile() else {
            return Vec::new();
        };
        snapshot.team_signal_kinds(source.hands.len())
    }

    /// Primary meaning assigned by the same replay reducer that handles a real
    /// clue. Candidate admission uses this instead of maintaining a second
    /// Play/Save/Fix precedence ladder.
    pub(in crate::h_group) fn primary_kind(self) -> Option<h_group::model::HGroupClueKind> {
        self.compile()?
            .primary_interpretation()
            .map(|interpretation| interpretation.kind)
    }

    /// Complete primary interpretation assigned by the recipient-side replay.
    /// Candidate construction uses this when convention focus differs from the
    /// raw physical focus (for example, a Focus Inversion).
    pub(in crate::h_group) fn primary_interpretation(
        self,
    ) -> Option<h_group::model::HGroupClueInterpretation> {
        self.compile()?.primary_interpretation()
    }
}

/// Reuses the current position's team projection inside one candidate
/// compilation pass. Strategic comparison and safety validation therefore
/// share the same observer reductions instead of building parallel baselines.
pub(in crate::h_group) fn compiled_baseline_team(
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

pub(super) fn cached_save_validation(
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

pub(super) fn cache_save_validation(
    source: &PlayerView,
    profile: HGroupProfile,
    key: ProspectiveSaveKey,
    safe: bool,
) {
    PROSPECTIVE_ANALYSIS_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(cache) = cache.as_mut()
            && cache.matches(source, profile)
        {
            cache.save_validations.push((key, safe));
        }
    });
}
