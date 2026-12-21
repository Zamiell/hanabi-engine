//! Bounded lookahead and the replay checkpoints it lets views share.
use super::ReplayReducer;
use crate::h_group::{PlayerView, ReplayMemoKey};
use hanabi_core::{EndReason, GameStatus};

/// How many full rounds after an entry its reduction may see. With one round,
/// three reviewed readings changed; two rounds keep every reviewed reading.
const LOOKAHEAD_ROUNDS: u32 = 2;

/// The first turn whose start view no longer limits what `entry_index` may see.
pub(super) fn entry_horizon(view: &PlayerView, entry_index: usize) -> u32 {
    let players = u32::from(view.player_count());
    view.history[entry_index].turn + 1 + LOOKAHEAD_ROUNDS * players
}

/// The state after the entries settled by a round boundary, keyed like a
/// whole replay by the view truncated there: views that share that past
/// share the state.
pub(super) type CheckpointKey = ReplayMemoKey;

/// Two generations of at most `CHECKPOINT_LIMIT` entries each; reaching the
/// bound drops cached states only. Lives only within a replay memo scope.
#[derive(Default)]
struct Checkpoints {
    entries: std::collections::HashMap<CheckpointKey, ReplayReducer>,
    previous: std::collections::HashMap<CheckpointKey, ReplayReducer>,
}

const CHECKPOINT_LIMIT: usize = 4_096;

impl Checkpoints {
    fn get(&mut self, key: &CheckpointKey) -> Option<ReplayReducer> {
        if let Some(state) = self.entries.get(key) {
            return Some(state.clone());
        }
        let state = self.previous.remove(key)?;
        self.insert(key.clone(), state.clone());
        Some(state)
    }

    fn insert(&mut self, key: CheckpointKey, state: ReplayReducer) {
        if self.entries.len() >= CHECKPOINT_LIMIT {
            self.previous = std::mem::take(&mut self.entries);
        }
        self.entries.insert(key, state);
    }
}

thread_local! {
    static CHECKPOINTS: std::cell::RefCell<Checkpoints> = std::cell::RefCell::default();
}

#[cfg(test)]
thread_local! {
    static DISABLE_CHECKPOINTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(super) fn checkpoints_enabled() -> bool {
    #[cfg(test)]
    if DISABLE_CHECKPOINTS.get() {
        return false;
    }
    crate::h_group::replay_memo_active()
}

pub(in crate::h_group) fn clear_checkpoints() {
    CHECKPOINTS.take();
}

/// The state cached for `key`, if any.
pub(super) fn cached_checkpoint(key: &CheckpointKey) -> Option<ReplayReducer> {
    CHECKPOINTS.with_borrow_mut(|memo| memo.get(key))
}

pub(super) fn store_checkpoint(key: CheckpointKey, state: ReplayReducer) {
    CHECKPOINTS.with_borrow_mut(|memo| memo.insert(key, state));
}

/// Round boundaries, oldest first, that settle at least one entry and lie
/// within `view`'s past.
pub(super) fn checkpoint_boundaries(view: &PlayerView) -> impl DoubleEndedIterator<Item = u32> {
    let players = u32::from(view.player_count());
    (LOOKAHEAD_ROUNDS + 1..=view.turn / players).map(move |round| round * players)
}

/// How many entries are reduced only with what was known by `boundary`.
pub(super) fn entries_settled_by(view: &PlayerView, boundary: u32) -> usize {
    let players = u32::from(view.player_count());
    view.history
        .partition_point(|entry| entry.turn + 1 + LOOKAHEAD_ROUNDS * players <= boundary)
}

/// The observer's view at the start of `turn`: what they knew then, with the
/// player who was to act then.
pub(super) fn known_before_turn(view: &PlayerView, turn: u32) -> PlayerView {
    let mut known = crate::h_group::chop_safety::before_historical_turn(view, turn);
    // The player to act then is whoever acted at that turn.
    known.current_player = view
        .history
        .iter()
        .find(|entry| entry.turn == turn)
        .map_or(view.current_player, |entry| entry.event.actor());
    // Once the deck is empty, each later turn counted the final round down by
    // one, except a last action that ended the game another way.
    let ended_otherwise = matches!(view.status, GameStatus::Finished(reason) if reason != EndReason::FinalRoundComplete);
    let counted = view.turn - turn - u32::from(ended_otherwise && turn < view.turn);
    known.final_turns_remaining = (known.deck_size == 0)
        .then_some(view.final_turns_remaining)
        .flatten()
        .map(|remaining| remaining.saturating_add(u8::try_from(counted).unwrap_or(u8::MAX)));
    // Identities of the observer's own cards revealed later stay known: a
    // card's identity never changes, and earlier readings already rely on it.
    let observer = known.observer.index();
    for card in &mut known.hands[observer] {
        if card.identity.is_none() {
            card.identity = view.identity(card.id);
        }
    }
    known
}

/// Checks for bounded lookahead and prefix reuse on the expert replays.
#[cfg(test)]
mod prefix_reuse {
    use super::super::replay_h_group_inner_uncached;
    use super::{DISABLE_CHECKPOINTS, known_before_turn};
    use crate::h_group::{
        HGroupProfile, HGroupState, LogicalDeductions, PerspectiveDepth, PlayerId,
        begin_analysis_replay_memo,
    };

    fn fixtures() -> Vec<(&'static str, hanabi_protocol::HanabiLiveReplay)> {
        ["p4v0s1", "p4v0s2", "p4v0s3", "p4v0s9", "p4v0s415"]
            .into_iter()
            .map(|name| {
                let path = format!(
                    "{}/../hanabi-protocol/tests/fixtures/game-{name}.json",
                    env!("CARGO_MANIFEST_DIR")
                );
                let replay = hanabi_protocol::HanabiLiveReplay::from_json(
                    &std::fs::read_to_string(path).unwrap(),
                )
                .unwrap();
                (name, replay)
            })
            .collect()
    }

    /// A truncated view must be the view the observer actually had then (plus
    /// their own cards' identities revealed later), and truncating twice must
    /// equal truncating once. Then the state after a
    /// prefix depends only on the view truncated at its horizon.
    #[test]
    fn truncated_views_are_the_observers_past_views() {
        for (name, replay) in fixtures() {
            let turn = u32::try_from(replay.actions.len()).unwrap();
            let state = replay.state_at_turn(turn).unwrap();
            for observer in 0..4 {
                let view = state.view_for(PlayerId::new(observer)).unwrap();
                for past in 1..turn {
                    let mut actual = replay
                        .state_at_turn(past)
                        .unwrap()
                        .view_for(PlayerId::new(observer))
                        .unwrap();
                    for card in &mut actual.hands[usize::from(observer)] {
                        card.identity = card.identity.or_else(|| view.identity(card.id));
                    }
                    let truncated = known_before_turn(&view, past);
                    assert_eq!(truncated, actual, "{name} observer {observer} turn {past}");
                    for earlier in 1..past {
                        assert_eq!(
                            known_before_turn(&truncated, earlier),
                            known_before_turn(&view, earlier),
                            "{name} observer {observer} turns {earlier} within {past}"
                        );
                    }
                }
            }
        }
    }

    /// Resuming from checkpoints must give the same states as reducing every
    /// view from the start, for every observer at every expert replay
    /// position (views at later positions resume from earlier ones).
    #[test]
    fn checkpoints_match_reducing_from_the_start() {
        use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
        let hash = |state: &HGroupState| {
            BuildHasherDefault::<DefaultHasher>::default().hash_one(format!("{state:?}"))
        };
        for (name, replay) in fixtures() {
            let views = (1..=u32::try_from(replay.actions.len()).unwrap())
                .flat_map(|turn| {
                    let state = replay.state_at_turn(turn).unwrap();
                    (0..4).map(move |observer| state.view_for(PlayerId::new(observer)).unwrap())
                })
                .collect::<Vec<_>>();
            let reduce_all = || {
                let _memo = begin_analysis_replay_memo();
                views
                    .iter()
                    .flat_map(|view| {
                        let deductions = LogicalDeductions::new(view.clone()).unwrap();
                        [
                            PerspectiveDepth::ObserverOnly,
                            PerspectiveDepth::NestedRecipients,
                        ]
                        .map(|depth| {
                            hash(&replay_h_group_inner_uncached(
                                &deductions,
                                HGroupProfile::Max,
                                depth,
                                false,
                            ))
                        })
                    })
                    .collect::<Vec<_>>()
            };
            let resumed = reduce_all();
            let previous = DISABLE_CHECKPOINTS.replace(true);
            let from_start = reduce_all();
            DISABLE_CHECKPOINTS.set(previous);
            let differing = resumed
                .iter()
                .zip(&from_start)
                .filter(|(a, b)| a != b)
                .count();
            assert_eq!(differing, 0, "{name}: {differing} states differ");
        }
    }
}
