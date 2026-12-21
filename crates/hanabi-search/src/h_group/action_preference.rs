use crate::ConventionPolicyTier;

/// The raw action-priority ladder of H-Group action selection: a higher value
/// is chosen first within one [`ActionPreference`] category. From the top:
///
/// 1. Forced plays (Bluff, Ejection or Ignition obligations).
/// 2. A clue that defers a demonstrated connection by starting another one.
/// 3. The play that a paused Priority Finesse schedules.
/// 4. The current connection's play.
/// 5. A conventionally required discard.
/// 6. A clue allowed to preempt a known play (at least
///    [`PREEMPTING_CLUE_FLOOR`]).
/// 7. A known play.
/// 8. A clue that yields to a play obligation (capped at
///    [`YIELDING_CLUE_CAP`]).
/// 9. Clue candidates at [`CLUE_BASE`] plus their clue score. Discards that
///    hand a clue to the next player sit one point above the clue they
///    preserve ([`CLUE_TIEBREAK`]), and an ordinary chop discard competes at
///    [`CLUE_BASE`] plus its discard score.
/// 10. A Double Discard chop, below every clue.
/// 11. A clue that no convention admits.
pub(super) mod priority {
    pub(in crate::h_group) const FORCED_PLAY: i32 = 900;
    pub(in crate::h_group) const DEFERRING_CONNECTION_CLUE: i32 = 850;
    pub(in crate::h_group) const PAUSED_PRIORITY_PLAY: i32 = 825;
    pub(in crate::h_group) const CONNECTION_PLAY: i32 = 800;
    pub(in crate::h_group) const REQUIRED_DISCARD: i32 = 600;
    pub(in crate::h_group) const PREEMPTING_CLUE_FLOOR: i32 = 550;
    /// A guaranteed play beats a non-urgent Save (clue score 400), while an
    /// emergency Save for the very next player (450+) still preempts it.
    pub(in crate::h_group) const KNOWN_PLAY: i32 = 525;
    pub(in crate::h_group) const YIELDING_CLUE_CAP: i32 = 500;
    pub(in crate::h_group) const CLUE_BASE: i32 = 100;
    /// One point above [`CLUE_BASE`]: a one-action scheduling tiebreak over
    /// the clue whose value it carries.
    pub(in crate::h_group) const CLUE_TIEBREAK: i32 = CLUE_BASE + 1;
    /// Added per extra action a deferred clue lets the next player obtain.
    pub(in crate::h_group) const DEFERRED_TEAMWORK_PER_ACTION: i32 = 40;
    /// Below every clue (`CLUE_BASE` + score), so any stall wins, while the
    /// discard stays legal when no clue exists.
    pub(in crate::h_group) const DOUBLE_DISCARD: i32 = 50;
    pub(in crate::h_group) const UNADMITTED_CLUE: i32 = 25;
}

/// Structured comparison key for convention actions. Numeric priority remains
/// available for planner diagnostics, but semantic categories are compared
/// explicitly by H-Group action selection.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ActionPreference {
    policy_tier: ConventionPolicyTier,
    advances_terminal_plan: bool,
    within_category: i32,
    play_order: Option<core::cmp::Reverse<usize>>,
    teammate_play_priority: bool,
}

impl ActionPreference {
    pub(crate) const fn new(within_category: i32, advances_terminal_plan: bool) -> Self {
        Self {
            policy_tier: ConventionPolicyTier::Admitted,
            advances_terminal_plan,
            within_category,
            play_order: None,
            teammate_play_priority: false,
        }
    }

    pub(crate) const fn with_play_order(mut self, order: Option<usize>) -> Self {
        self.play_order = match order {
            Some(order) => Some(core::cmp::Reverse(order)),
            None => None,
        };
        self
    }

    pub(crate) const fn with_teammate_play_priority(mut self, value: bool) -> Self {
        self.teammate_play_priority = value;
        self
    }

    /// Only compares two scheduled plays; clues and discards are unaffected.
    pub(crate) fn compare_play_order(self, other: Self) -> core::cmp::Ordering {
        self.play_order
            .zip(other.play_order)
            .map_or(core::cmp::Ordering::Equal, |(left, right)| left.cmp(&right))
    }

    pub(crate) const fn with_policy_tier(mut self, tier: ConventionPolicyTier) -> Self {
        self.policy_tier = tier;
        self
    }

    /// Whether this play is one a teammate's Priority needs first.
    pub(crate) const fn teammate_play_priority(self) -> bool {
        self.teammate_play_priority
    }

    #[must_use]
    pub const fn policy_tier(self) -> ConventionPolicyTier {
        self.policy_tier
    }

    #[must_use]
    pub const fn advances_terminal_plan(self) -> bool {
        self.advances_terminal_plan
    }

    #[must_use]
    pub const fn within_category(self) -> i32 {
        self.within_category
    }
}

/// Named terminal-progress components. The scalar encoding remains available
/// for diagnostics; decision ordering consumes the structured preference.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct TerminalPlanProgress {
    discard_threshold: i32,
    clue_value: i32,
}

impl TerminalPlanProgress {
    pub(super) const fn within_category(self) -> i32 {
        priority::CLUE_BASE + self.clue_value
    }

    pub(super) const fn new(discard_threshold: i32, clue_value: i32) -> Self {
        Self {
            discard_threshold,
            clue_value,
        }
    }

    pub(super) const fn encoded_priority(self) -> i32 {
        priority::CLUE_TIEBREAK + self.discard_threshold + self.clue_value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_plan_progress_is_a_distinct_comparison_dimension() {
        assert!(ActionPreference::new(1, true) > ActionPreference::new(10_000, false));
    }
}
