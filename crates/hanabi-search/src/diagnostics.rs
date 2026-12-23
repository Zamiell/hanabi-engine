//! Opt-in, thread-local capture of evidence produced by the real planner.
//! This observes decisions; it never invokes inference or changes selection.
use std::{cell::RefCell, collections::HashMap};

use hanabi_core::{Action, Card, CardId, ObservedEvent, PlayerId, PlayerView};

use crate::{CandidateComparison, ConventionAnalysis, PlannerActionEvaluation};

#[derive(Clone, Debug)]
pub struct ProjectedDecision {
    pub root: Option<Action>,
    pub view: PlayerView,
    pub convention: ConventionAnalysis,
    pub candidates: Vec<PlannerActionEvaluation>,
    pub comparisons: Vec<CandidateComparison>,
    pub selected: Option<Action>,
}

/// A card whose identity a forecast frontier counted as secured (clued or
/// otherwise promised). Identities count once even when two cards share one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SecuredCard {
    pub player: PlayerId,
    pub card: CardId,
    pub identity: Card,
    /// Also counted as an identified future play (an established promise).
    pub identified: bool,
    /// The forecasting observer cannot see this card's face.
    pub unseen: bool,
}

/// The secured cards behind one frontier's `secured_future_plays` count,
/// keyed by the actions taken since the forecast's source position.
#[derive(Clone, Debug)]
pub struct SecuredCardsRecord {
    pub source_turn: u32,
    pub actions: Vec<(PlayerId, Action)>,
    pub cards: Vec<SecuredCard>,
}

/// What a forecast clue means to its giver: the convention move it is admitted
/// as and the signals the giver's own inference reads from it, keyed like
/// [`SecuredCardsRecord`] by the actions since the source position (ending
/// with this clue).
#[derive(Clone, Debug)]
pub struct ClueMeaningRecord {
    pub source_turn: u32,
    pub actions: Vec<(PlayerId, Action)>,
    pub kind: Option<crate::HGroupMoveKind>,
    /// The blind-play the giver's admitted clue requires next (a Bluff's
    /// target card), when it has one.
    pub response: Option<(PlayerId, CardId)>,
    pub signals: Vec<crate::HGroupSignal>,
    /// What the giver's inference reads once `response` plays a card that
    /// another gotten card already duplicates, such as a Duplicitous
    /// Blind-Play, with the duplicated identity.
    pub duplication: Option<(crate::HGroupMoveKind, Card)>,
}

/// Everything captured while analyzing one position.
#[derive(Clone, Debug, Default)]
pub struct CapturedEvidence {
    pub decisions: Vec<ProjectedDecision>,
    pub secured: Vec<SecuredCardsRecord>,
    pub clue_meanings: Vec<ClueMeaningRecord>,
}

#[derive(Default)]
struct Capture {
    root: Option<Action>,
    decisions: Vec<ProjectedDecision>,
    secured: Vec<SecuredCardsRecord>,
    clue_meanings: Vec<ClueMeaningRecord>,
    safety_continuations: ByView<crate::ClueSafetyContinuation>,
    meanings: ByView<crate::HGroupClueInterpretation>,
}

/// Per-action records keyed by view first, so a lookup borrows the view
/// instead of cloning it into a composite key.
type ByView<T> = HashMap<PlayerView, HashMap<Action, T>>;

fn insert_by_view<T>(map: &mut ByView<T>, view: &PlayerView, action: Action, value: T) {
    if let Some(actions) = map.get_mut(view) {
        actions.insert(action, value);
    } else {
        map.insert(view.clone(), HashMap::from([(action, value)]));
    }
}

fn get_by_view<T: Clone>(map: &ByView<T>, view: &PlayerView, action: Action) -> Option<T> {
    map.get(view)?.get(&action).cloned()
}

/// Runs `operation` on the active capture, if any.
fn with_capture<T>(operation: impl FnOnce(&mut Capture) -> T) -> Option<T> {
    CAPTURE.with(|state| state.borrow_mut().as_mut().map(operation))
}

/// Records one forecast frontier's evidence unless the same source turn and
/// actions were already recorded.
fn push_unique<R>(
    records: &mut Vec<R>,
    source_turn: u32,
    actions: Vec<(PlayerId, Action)>,
    key: impl Fn(&R) -> (u32, &[(PlayerId, Action)]),
    record: impl FnOnce(u32, Vec<(PlayerId, Action)>) -> R,
) {
    if !records
        .iter()
        .any(|existing| key(existing) == (source_turn, actions.as_slice()))
    {
        records.push(record(source_turn, actions));
    }
}

pub(crate) fn record_safety_continuation(
    view: &PlayerView,
    action: Action,
    witness: &crate::ClueSafetyContinuation,
) {
    with_capture(|capture| {
        insert_by_view(
            &mut capture.safety_continuations,
            view,
            action,
            witness.clone(),
        );
    });
}

pub(crate) fn safety_continuation(
    view: &PlayerView,
    action: Action,
) -> Option<crate::ClueSafetyContinuation> {
    with_capture(|capture| get_by_view(&capture.safety_continuations, view, action)).flatten()
}

pub(crate) fn record_meaning(
    view: &PlayerView,
    action: Action,
    meaning: &crate::HGroupClueInterpretation,
) {
    with_capture(|capture| insert_by_view(&mut capture.meanings, view, action, meaning.clone()));
}

pub(crate) fn meaning(
    view: &PlayerView,
    action: Action,
) -> Option<crate::HGroupClueInterpretation> {
    with_capture(|capture| get_by_view(&capture.meanings, view, action)).flatten()
}

fn actions_since(source: &PlayerView, frontier: &PlayerView) -> Vec<(PlayerId, Action)> {
    frontier
        .history
        .iter()
        .filter(|entry| entry.turn >= source.turn)
        .filter_map(|entry| match &entry.event {
            ObservedEvent::Clued {
                giver,
                target,
                clue,
                ..
            } => Some((
                *giver,
                Action::Clue {
                    target: *target,
                    clue: *clue,
                },
            )),
            ObservedEvent::Played { player, card, .. } => Some((*player, Action::Play(*card))),
            ObservedEvent::Discarded { player, card, .. } => {
                Some((*player, Action::Discard(*card)))
            }
            ObservedEvent::Drew { .. } => None,
        })
        .collect()
}

pub(crate) fn record_clue_meaning(
    source: &PlayerView,
    before: &PlayerView,
    (giver, action): (PlayerId, Action),
    kind: Option<crate::HGroupMoveKind>,
    response: Option<(PlayerId, CardId)>,
    signals: Vec<crate::HGroupSignal>,
    duplication: Option<(crate::HGroupMoveKind, Card)>,
) {
    with_capture(|capture| {
        let mut actions = actions_since(source, before);
        actions.push((giver, action));
        push_unique(
            &mut capture.clue_meanings,
            source.turn,
            actions,
            |record| (record.source_turn, &record.actions),
            |source_turn, actions| ClueMeaningRecord {
                source_turn,
                actions,
                kind,
                response,
                signals,
                duplication,
            },
        );
    });
}

pub(crate) fn record_secured(source: &PlayerView, frontier: &PlayerView, cards: Vec<SecuredCard>) {
    with_capture(|capture| {
        push_unique(
            &mut capture.secured,
            source.turn,
            actions_since(source, frontier),
            |record| (record.source_turn, &record.actions),
            |source_turn, actions| SecuredCardsRecord {
                source_turn,
                actions,
                cards,
            },
        );
    });
}

thread_local! {
    static CAPTURE: RefCell<Option<Capture>> = const { RefCell::new(None) };
}

pub(crate) fn enabled() -> bool {
    CAPTURE.with(|state| state.borrow().is_some())
}

/// The decisions [`capture_evidence`] records.
#[cfg(test)]
pub(crate) fn capture_decisions<T>(analyze: impl FnOnce() -> T) -> (T, Vec<ProjectedDecision>) {
    let (result, evidence) = capture_evidence(analyze);
    (result, evidence.decisions)
}

/// Collect detailed evidence only for this closure, restoring any enclosing
/// capture even if analysis panics. Ordinary gameplay allocates no trace.
///
/// # Panics
/// Propagates a panic from `analyze`, restoring the enclosing capture first.
pub fn capture_evidence<T>(analyze: impl FnOnce() -> T) -> (T, CapturedEvidence) {
    struct Restore(Option<Capture>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CAPTURE.with(|state| *state.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(CAPTURE.with(|state| state.replace(Some(Capture::default()))));
    let result = analyze();
    let evidence = CAPTURE.with(|state| {
        let mut state = state.borrow_mut();
        let capture = state.as_mut().expect("active capture");
        CapturedEvidence {
            decisions: std::mem::take(&mut capture.decisions),
            secured: std::mem::take(&mut capture.secured),
            clue_meanings: std::mem::take(&mut capture.clue_meanings),
        }
    });
    (result, evidence)
}

pub(crate) struct RootScope(Option<Action>);

pub(crate) fn root(action: Action) -> RootScope {
    RootScope(with_capture(|capture| capture.root.replace(action)).flatten())
}

impl Drop for RootScope {
    fn drop(&mut self) {
        with_capture(|capture| capture.root = self.0);
    }
}

pub(crate) fn record(
    view: &PlayerView,
    convention: &ConventionAnalysis,
    candidates: &[PlannerActionEvaluation],
    comparisons: &[CandidateComparison],
    selected: Option<Action>,
) {
    with_capture(|capture| {
        capture.decisions.push(ProjectedDecision {
            root: capture.root,
            view: view.clone(),
            convention: convention.clone(),
            candidates: candidates.to_vec(),
            comparisons: comparisons.to_vec(),
            selected,
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_is_scoped_and_restored_after_panic() {
        assert!(!enabled());
        capture_decisions(|| {
            assert!(enabled());
            let panic = std::panic::catch_unwind(|| capture_decisions(|| panic!("test")));
            assert!(panic.is_err());
            assert!(enabled());
        });
        assert!(!enabled());
    }

    #[test]
    fn tracing_preserves_reviewed_position_decision_and_hidden_information() {
        let replay = crate::test_fixtures::p4v0s1_before_turn18();
        let state = replay.state_at_turn(2).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let run = || {
            crate::analyze_position(
                &view,
                crate::SupportedConvention::HGroup(crate::HGroupProfile::Max),
                crate::PlannerConfig {
                    exact_world_limit: 1,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let plain = run();
        assert_eq!(plain.convention_analysis.clue_explanations, []);
        let (mut traced, decisions) = capture_decisions(run);
        for comparison in &mut traced.planner.comparisons {
            comparison.basis = None;
        }
        assert_eq!(plain.planner, traced.planner);
        assert_eq!(
            plain.convention_analysis.inferences,
            traced.convention_analysis.inferences
        );
        assert_ne!(traced.convention_analysis.clue_explanations, []);
        assert!(!decisions.is_empty());
        for decision in decisions {
            assert!(
                decision.view.hands[decision.view.observer.index()]
                    .iter()
                    .all(|card| card.identity.is_none())
            );
        }
        assert!(!enabled());
    }
}
