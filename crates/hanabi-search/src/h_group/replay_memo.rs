//! Request- and replay-scoped memoization of H-Group history reductions.

use std::{cell::RefCell, collections::HashMap};

use hanabi_core::PlayerView;

use super::{
    history_reducer::replay_h_group_inner_uncached,
    model::{HGroupState, PerspectiveDepth},
};
use crate::{HGroupProfile, LogicalDeductions};

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ReplayMemoKey {
    pub(super) view: PlayerView,
    pub(super) profile: HGroupProfile,
    pub(super) perspective_depth: PerspectiveDepth,
    pub(super) allow_blind_reverse_empathy: bool,
    pub(super) counterfactual: bool,
}

thread_local! {
    pub(super) static H_GROUP_REPLAY_MEMO: RefCell<Option<ReplayMemo>> =
        const { RefCell::new(None) };
}

#[cfg(test)]
use test_knobs::BYPASS_REQUEST_REPLAY_MEMO;
#[cfg(test)]
use test_knobs::LEGACY_REPLAY_MEMO;

pub(super) struct ReplayMemo {
    pub(super) entries: HashMap<ReplayMemoKey, HGroupState>,
    pub(super) previous: HashMap<ReplayMemoKey, HGroupState>,
    pub(super) limit: usize,
    #[cfg(test)]
    pub(super) legacy: bool,
}

impl ReplayMemo {
    pub(super) fn get(&mut self, key: &ReplayMemoKey) -> Option<HGroupState> {
        if let Some(value) = self.entries.get(key) {
            return Some(value.clone());
        }
        let (key, value) = self.previous.remove_entry(key)?;
        let result = value.clone();
        self.insert(key, value);
        Some(result)
    }

    pub(super) fn insert(&mut self, key: ReplayMemoKey, value: HGroupState) {
        #[cfg(test)]
        if self.legacy {
            if self.entries.len() >= self.limit {
                self.entries.clear();
                crate::test_profile::replay_flush();
            }
            self.entries.insert(key, value);
            return;
        }
        // Promote hits from the previous generation. At capacity, retire only
        // that older generation, retaining the current working set. Both maps
        // together remain within the request's original entry bound.
        self.previous.remove(&key);
        let generation_limit = (self.limit / 2).max(1);
        if self.entries.len() >= generation_limit && !self.entries.contains_key(&key) {
            #[cfg(test)]
            crate::test_profile::replay_rotation(self.previous.len());
            self.previous.clear();
            if self.limit > 1 {
                std::mem::swap(&mut self.entries, &mut self.previous);
            } else {
                self.entries.clear();
            }
        }
        self.entries.insert(key, value);
    }
}

/// Entry bound, not a search budget: reaching it drops cached values only.
const REQUEST_REPLAY_MEMO_LIMIT: usize = 1_024;

#[must_use = "hold the guard until the analysis completes"]
pub(crate) struct ReplayMemoGuard(pub(super) bool);

impl Drop for ReplayMemoGuard {
    fn drop(&mut self) {
        if self.0 {
            H_GROUP_REPLAY_MEMO.with(|memo| {
                memo.replace(None);
            });
            super::history_reducer::clear_checkpoints();
        }
    }
}

pub(super) fn replay_memo_active() -> bool {
    H_GROUP_REPLAY_MEMO.with_borrow(Option::is_some)
}

pub(super) fn begin_replay_memo(limit: usize) -> ReplayMemoGuard {
    let owns_scope = H_GROUP_REPLAY_MEMO.with_borrow_mut(|memo| {
        if memo.is_some() {
            return false;
        }
        *memo = Some(ReplayMemo {
            entries: HashMap::new(),
            previous: HashMap::new(),
            limit,
            #[cfg(test)]
            legacy: LEGACY_REPLAY_MEMO.get()
                || std::env::var_os("HANABI_REPLAY_MEMO").is_some_and(|mode| mode == "clear"),
        });
        true
    });
    ReplayMemoGuard(owns_scope)
}
/// Share exact immutable reductions through one analysis, including all
/// hypothetical perspectives. Never keep entries between requests. The key
/// includes the lower-order/inverse-planning stage as well as the full view.
pub(crate) fn begin_analysis_replay_memo() -> ReplayMemoGuard {
    #[cfg(test)]
    if BYPASS_REQUEST_REPLAY_MEMO.get()
        || std::env::var_os("HANABI_REPLAY_MEMO").is_some_and(|mode| mode == "recursive")
    {
        return ReplayMemoGuard(false);
    }
    begin_replay_memo(REQUEST_REPLAY_MEMO_LIMIT)
}

/// Shares immutable prefix reductions across one recursive replay. Historical
/// actor-perspective queries repeatedly ask for overlapping prefixes; without
/// this scope, a length-N replay recursively rebuilds the same length-0..N
/// histories for every later discard.
pub(super) fn with_replay_memo<T>(operation: impl FnOnce() -> T) -> T {
    let _guard = begin_replay_memo(usize::MAX);
    operation()
}

#[allow(clippy::too_many_lines)]
pub(super) fn replay_h_group_inner(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    perspective_depth: PerspectiveDepth,
    allow_blind_reverse_empathy: bool,
) -> HGroupState {
    with_replay_memo(|| {
        crate::budget::checkpoint();
        #[cfg(test)]
        let _profile = crate::test_profile::span("history_replay");
        let key = ReplayMemoKey {
            view: deductions.view().clone(),
            profile,
            perspective_depth,
            allow_blind_reverse_empathy,
            counterfactual: super::inverse_planning::is_active(),
        };
        let cached = H_GROUP_REPLAY_MEMO
            .with(|memo| memo.borrow_mut().as_mut().and_then(|memo| memo.get(&key)));
        #[cfg(test)]
        crate::test_profile::replay_lookup(&key, cached.is_some());
        if let Some(replay) = cached {
            return replay;
        }
        let mut replay = super::inverse_planning::baseline(|| {
            replay_h_group_inner_uncached(
                deductions,
                profile,
                perspective_depth,
                allow_blind_reverse_empathy,
            )
        });
        super::inverse_planning::enrich(deductions, &mut replay, profile);
        H_GROUP_REPLAY_MEMO.with(|memo| {
            let mut borrow = memo.borrow_mut();
            let memo = borrow.as_mut().expect("replay memo scope is active");
            memo.insert(key, replay.clone());
            #[cfg(test)]
            crate::test_profile::replay_peak(memo.entries.len() + memo.previous.len());
        });
        replay
    })
}

/// Test-only switches for comparing cache policies on identical inputs.
#[cfg(test)]
pub(super) mod test_knobs {
    thread_local! {
        /// Skip the request-scoped memo, leaving only recursive replay scopes.
        pub(in crate::h_group) static BYPASS_REQUEST_REPLAY_MEMO: std::cell::Cell<bool> =
            const { std::cell::Cell::new(false) };
        /// Use the former clear-on-full policy instead of two generations.
        pub(in crate::h_group) static LEGACY_REPLAY_MEMO: std::cell::Cell<bool> =
            const { std::cell::Cell::new(false) };
    }
}
