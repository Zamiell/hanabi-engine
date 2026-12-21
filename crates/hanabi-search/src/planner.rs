mod discard_assignment;
mod majority;

use core::{cmp::Ordering, fmt, str::FromStr};
use std::{borrow::Cow, collections::HashMap};

use hanabi_core::{Action, Clue, FullState, GameStatus, MAX_SCORE, PlayerView, RuleError};

use crate::{
    ConventionAction, ConventionAnalysis, ConventionPolicyTier, EnumerateWorldsError,
    InformationSet, InformationSetError, LogicalDeductions, ProjectionEvidence,
    SupportedConvention, WorldCount, assess_card,
};

/// The result the planner should optimize during exact endgame analysis.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum PlanningObjective {
    /// Maximize expected official score.
    #[default]
    ExpectedScore,
    /// Maximize the chance of scoring 25 before preferring lesser outcomes.
    PerfectScore,
}

impl fmt::Display for PlanningObjective {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::ExpectedScore => "expected-score",
            Self::PerfectScore => "perfect-score",
        })
    }
}

impl FromStr for PlanningObjective {
    type Err = ParsePlanningObjectiveError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "expected-score" => Ok(Self::ExpectedScore),
            "perfect-score" => Ok(Self::PerfectScore),
            _ => Err(ParsePlanningObjectiveError(value.to_owned())),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParsePlanningObjectiveError(String);

impl fmt::Display for ParsePlanningObjectiveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "unknown planning objective {:?}; expected expected-score or perfect-score",
            self.0
        )
    }
}

impl std::error::Error for ParsePlanningObjectiveError {}

/// Highest score still reachable after accounting for exhausted identities.
#[must_use]
fn score_ceiling(state: &FullState) -> u8 {
    state.max_reachable_ranks().iter().sum()
}

/// Deterministic belief-state planner configuration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlannerConfig {
    pub objective: PlanningObjective,
    /// Maximum complete identity worlds admitted to the exact endgame.
    pub exact_world_limit: u64,
    /// Maximum observation-group/action nodes admitted to an exact solve.
    pub exact_node_limit: u64,
    /// Total move-calculation budget, including inference; capped at two minutes
    /// (unit tests use a higher ceiling; see `budget::MAX_MOVE_TIME`).
    pub move_time_limit: std::time::Duration,
}

impl Default for PlannerConfig {
    fn default() -> Self {
        Self {
            objective: PlanningObjective::ExpectedScore,
            exact_world_limit: 4_096,
            exact_node_limit: 50_000,
            move_time_limit: crate::budget::MAX_MOVE_TIME,
        }
    }
}

/// Which representation produced a planner decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlannerPhase {
    /// Unknown identities stayed as constrained domains and public counts.
    Symbolic,
    /// Every convention-consistent identity world was used for an exhaustive
    /// solve or a mathematically conclusive terminal-action proof.
    Exact,
}

/// Exact outcome distribution for one root action.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExactActionValue {
    pub worlds: u64,
    pub perfect_worlds: u64,
    pub score_sum: u64,
    pub strikeout_worlds: u64,
    pub score_ceiling_sum: u64,
}

impl ExactActionValue {
    #[must_use]
    pub fn perfect_rate(self) -> f64 {
        ratio(self.perfect_worlds, self.worlds)
    }

    #[must_use]
    pub fn expected_score(self) -> f64 {
        ratio(self.score_sum, self.worlds)
    }

    #[must_use]
    pub fn strikeout_rate(self) -> f64 {
        ratio(self.strikeout_worlds, self.worlds)
    }

    #[must_use]
    pub fn expected_score_ceiling(self) -> f64 {
        ratio(self.score_ceiling_sum, self.worlds)
    }

    fn add(&mut self, other: Self) {
        self.worlds += other.worlds;
        self.perfect_worlds += other.perfect_worlds;
        self.score_sum += other.score_sum;
        self.strikeout_worlds += other.strikeout_worlds;
        self.score_ceiling_sum += other.score_ceiling_sum;
    }

    fn compare(self, other: Self, objective: PlanningObjective) -> Ordering {
        let primary = match objective {
            PlanningObjective::ExpectedScore => self
                .score_sum
                .cmp(&other.score_sum)
                .then_with(|| self.perfect_worlds.cmp(&other.perfect_worlds)),
            PlanningObjective::PerfectScore => self
                .perfect_worlds
                .cmp(&other.perfect_worlds)
                .then_with(|| self.score_sum.cmp(&other.score_sum)),
        };
        primary
            .then_with(|| other.strikeout_worlds.cmp(&self.strikeout_worlds))
            .then_with(|| self.score_ceiling_sum.cmp(&other.score_ceiling_sum))
    }
}

/// Deterministic evidence for one root candidate.
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::struct_excessive_bools)] // Independent card facts and evaluation availability.
pub struct PlannerActionEvaluation {
    /// A complete projection computation (which may itself stop at uncertainty).
    /// False for unevaluated or interrupted roots; never treat them as zero-value lines.
    pub projection_evaluated: bool,
    pub action: Action,
    pub preference: crate::ActionPreference,
    pub certainly_playable: bool,
    pub certainly_useless: bool,
    /// This action introduces an unknown replacement before later clues.
    pub draws_card: bool,
    pub newly_touched: u8,
    pub immediately_playable_touched: u8,
    pub critical_touched: u8,
    pub oldest_card_touched: bool,
    /// Convention-policy continuation with unresolved draws kept blank.
    pub symbolic_line: SymbolicLineOutcome,
    pub projection: crate::ProjectionEvidence,
    pub exact: Option<ExactActionValue>,
    /// Admitted clues that this clue outranks as the same convention move
    /// as the color clue of the pair (see `same_move_preferences`).
    pub outranks_same_move: Vec<Action>,
    /// This clue Chop Moves a needed card with no other known copy.
    pub chop_moves_bottom_deck_risk: bool,
}

/// Consequences of the deterministic policy before an unresolved identity
/// or another explicit projection frontier interrupts its line.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SymbolicLineOutcome {
    pub actions: u8,
    pub score_gain: u8,
    pub discards: u8,
    pub clues_spent: u8,
    pub clues_gained: u8,
    pub strikes: u8,
    pub stop_reason: SymbolicStopReason,
    /// Resource and opportunity assessment at the known projection frontier.
    pub position_value: Option<ProjectedPositionValue>,
    /// A shared elapsed-time comparison, even when full lines stop at
    /// different unknown identities later. This does not truncate search.
    pub first_rotation: Option<RotationCheckpoint>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RotationCheckpoint {
    pub actions: u8,
    pub discards: u8,
    pub value: ProjectedPositionValue,
}

/// Which cards `exposed_bottom_deck_chops` counts, one bit per card order.
///
/// This names the cards; it is not a dimension of value. Two positions that
/// expose different cards but agree on every count are equally good, so all
/// values compare equal.
#[derive(Clone, Copy, Debug, Default)]
pub struct ExposedChopCards(u64);

impl ExposedChopCards {
    pub(crate) const fn insert(&mut self, card: hanabi_core::CardId) {
        self.0 |= 1_u64 << card.index();
    }

    pub(crate) const fn contains(self, card: hanabi_core::CardId) -> bool {
        self.0 & (1_u64 << card.index()) != 0
    }
}

impl PartialEq for ExposedChopCards {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for ExposedChopCards {}

/// Observable resources and conditional opportunities, not a sampled world.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ProjectedPositionValue {
    pub score: u8,
    pub clues: u8,
    pub exposed_critical_chops: u8,
    /// Chops holding a still-needed card of which the observer knows no
    /// other copy: discarding it risks the other copy being at the bottom of
    /// the deck. The observer's own exactly-known cards count as copies.
    pub exposed_bottom_deck_chops: u8,
    /// Those chop cards, so a comparison can tell a risk one line took from
    /// the same risk another line only postponed.
    pub exposed_bottom_deck_chop_cards: ExposedChopCards,
    pub blocked_clued_cards: u8,
    pub secured_future_plays: u8,
    /// Distinct future points established by owner knowledge, with every
    /// predecessor already played or established too. Unlike secured cards,
    /// these do not need another identity/connection clue to become plays.
    pub committed_future_plays: u8,
    /// Useful identities established for their owners, including cards whose
    /// predecessors still need to be obtained. Never counted as ready plays.
    pub identified_future_plays: u8,
    pub secured_card_quality: crate::SecuredCardQuality,
    /// Needed cards newly exposed by a worsening chop-protection exchange,
    /// including behind a queued play. Not an executed discard.
    pub exposed_chop_quality: crate::SecuredCardQuality,
    pub protected_bottom_deck_risks: u8,
    pub visible_successors: u8,
    pub finesse_opportunities: u8,
    /// Presence (0 or 1) of a checked hidden-successor alternative. Independent
    /// alternatives are not counted as simultaneous plays or probabilities.
    pub conditional_successors: u8,
    /// Bounded near-term reserve: a productive clue plus known save/repair needs.
    pub clue_demand: u8,
    pub save_pressure: u8,
    pub foregone_touch_opportunities: u8,
    /// Visible, unpromised playable identities currently on finesse position.
    /// Opportunities, not secured points or assumptions about blank draws.
    pub playable_finesse_opportunities: u8,
    /// Pang of Guilt: directly consuming an available positional blind play.
    pub foregone_blind_plays: u8,
    /// Known plays held by teammates whose chop is a Bottom Deck Risk card
    /// (useful, with no other visible copy): turns before that chop must go.
    pub bottom_deck_chop_runway: u8,
    /// A saved connector could support a clue through a hidden successor.
    /// An option only, not an established card identity or future point.
    pub conditional_prompt_chains: u8,
}

impl ProjectedPositionValue {
    /// At the same elapsed turn, realized points and executable commitments
    /// outrank manufacturing surplus tokens. With that work preserved, useful
    /// identity clarification is also progress, without being counted as an
    /// executable point or excusing an earlier critical Save.
    fn productive_preference(self, other: Self) -> bool {
        if self.occupies_bottom_deck_chop(other) {
            return true;
        }
        self.preserves_funded_progress(other)
            && !other.occupies_bottom_deck_chop(self)
            && (self.score > other.score
                // Clarification alone is not enough to bring a critical Save
                // forward. Funding covers its token cost, not its timing cost.
                || (self.committed_future_plays > other.committed_future_plays
                    && self.exposed_critical_chops <= other.exposed_critical_chops)
                || (self.score.saturating_add(self.identified_future_plays)
                    > other.score.saturating_add(other.identified_future_plays)
                    && self.exposed_critical_chops <= other.exposed_critical_chops
                    && self.foregone_touch_opportunities <= other.foregone_touch_opportunities))
    }

    /// A clue given instead of a play leads only in timing when the play's
    /// line has the same plays scored or committed, at least as many clue
    /// tokens, and nothing more exposed. User ruling, p4v0s2 #8: Alice plays
    /// her known blue 1 rather than clue blue to Cathy first, because cluing
    /// first gains nothing overall.
    fn leads_only_in_timing(self, play: Self) -> bool {
        self.score.saturating_add(self.committed_future_plays)
            <= play.score.saturating_add(play.committed_future_plays)
            && self.clues <= play.clues
            && self.exposed_critical_chops >= play.exposed_critical_chops
            && self.exposed_bottom_deck_chops >= play.exposed_bottom_deck_chops
            && self.save_pressure >= play.save_pressure
    }

    /// A deferred but committed point equals a realized one when it keeps a
    /// teammate busy before they must discard a Bottom Deck Risk chop. In
    /// p4v0s2 #13 (user ruling), Alice's Gentleman's Discard gives Bob a known
    /// purple 4; playing it herself leaves Bob only green 2 and yellow 1
    /// before he discards his blue 4.
    fn occupies_bottom_deck_chop(self, other: Self) -> bool {
        // At most one point deferred, never a broader tempo loss.
        self.bottom_deck_chop_runway > other.bottom_deck_chop_runway
            && self.score.saturating_add(1) >= other.score
            && self.clues >= other.clues
            && self.score.saturating_add(self.committed_future_plays)
                >= other.score.saturating_add(other.committed_future_plays)
            && self.score.saturating_add(self.secured_future_plays)
                >= other.score.saturating_add(other.secured_future_plays)
            && self.exposed_critical_chops <= other.exposed_critical_chops
            && self.save_pressure <= other.save_pressure
            && other
                .exposed_chop_quality
                .no_worse_than(self.exposed_chop_quality)
    }

    /// Apply after scheduled five refunds when an action draws before a later
    /// clue. A possible replacement can disrupt that clue (p4v0s9 T32), so
    /// clarification alone cannot dominate current work at greater clue cost.
    /// This does not penalize two immediate clues or assume a particular draw.
    fn preserves_clarification_funding(self, other: Self) -> bool {
        self.score > other.score
            || self.committed_future_plays > other.committed_future_plays
            || self.clues.saturating_sub(self.clue_demand)
                >= other.clues.saturating_sub(other.clue_demand)
    }

    fn preserves_funded_progress(self, other: Self) -> bool {
        // A funded pending critical Save is an obligation, not a lost card.
        // Allow only the excess pending Saves to account for a protection
        // deficit. This never adds executable points or changes reported facts.
        let pending = self
            .exposed_critical_chops
            .saturating_sub(other.exposed_critical_chops);
        // Only the preferred line must fund its own pending clues. The other
        // line's shortfall cannot make this line's progress worse: requiring
        // both to be funded made a funded line incomparable with an unfunded
        // one (p4v0s1 #24 Chop Move Ignition branch, red's line at 0 tokens).
        self.clues >= self.clue_demand
            && self.score >= other.score
            && self.score.saturating_add(self.committed_future_plays)
                >= other.score.saturating_add(other.committed_future_plays)
            // The reserve already charges every pending critical Save.
            // Do not charge the same fully funded obligation again merely
            // because one line reaches the exposed chop earlier (reviewed
            // p4v0s1 turn 35). Actual losses are compared independently.
            && self.clue_demand >= self.exposed_critical_chops
            && other.clue_demand >= other.exposed_critical_chops
            && other
                .exposed_chop_quality
                .no_worse_than(self.exposed_chop_quality)
            && self.protected_bottom_deck_risks.saturating_add(pending) >= other.protected_bottom_deck_risks
            && self.score.saturating_add(self.secured_future_plays).saturating_add(pending)
                >= other.score.saturating_add(other.secured_future_plays)
            && self.save_pressure <= other.save_pressure
    }
    fn funded_completion_reserve(self, rotation: u8) -> Option<u8> {
        if rotation == 0
            || self.score.saturating_add(self.secured_future_plays) != MAX_SCORE
            || self.blocked_clued_cards != 0
            || self.exposed_critical_chops != 0
        {
            return None;
        }
        // Even waiting a complete rotation between each secured play needs
        // at most this many Burns. Do not reward discards for surplus tokens
        // after this conservative reserve has already been funded.
        Some(
            self.clue_demand
                .max(self.secured_future_plays.saturating_mul(rotation - 1)),
        )
    }
    /// At equal immediate resources, protecting an additional endangered
    /// future play is progress even if that newly saved card cannot play yet.
    /// Do not waive existing congestion: only the additional secured cards
    /// may account for the increase in blocked cards.
    fn protection_development_preference(self, other: Self) -> bool {
        self.score == other.score
            && other
                .exposed_chop_quality
                .no_worse_than(self.exposed_chop_quality)
            && self.clues >= other.clues
            && self.secured_future_plays > other.secured_future_plays
            && self.protected_bottom_deck_risks > other.protected_bottom_deck_risks
            && self.exposed_critical_chops < other.exposed_critical_chops
            && self
                .blocked_clued_cards
                .saturating_sub(other.blocked_clued_cards)
                <= self.secured_future_plays - other.secured_future_plays
            && self.visible_successors >= other.visible_successors
            && self.save_pressure <= other.save_pressure
            && self.foregone_touch_opportunities <= other.foregone_touch_opportunities
    }
    /// Heuristic access comparison at a common turn, not a proof of score.
    /// A ready positional card can be obtained efficiently; surplus tokens
    /// need not beat that opportunity or an already secured future play.
    pub(crate) fn development_preference(
        self,
        other: Self,
        discards: u8,
        other_discards: u8,
    ) -> bool {
        let demand = self.clue_demand.max(other.clue_demand);
        let accessible = |value: Self| {
            value
                .secured_future_plays
                .saturating_add(value.playable_finesse_opportunities)
        };
        self.score == other.score
            && other
                .exposed_chop_quality
                .no_worse_than(self.exposed_chop_quality)
            && accessible(self) >= accessible(other)
            && self.exposed_critical_chops <= other.exposed_critical_chops
            && self.blocked_clued_cards <= other.blocked_clued_cards
            && self.save_pressure <= other.save_pressure
            && self.foregone_touch_opportunities <= other.foregone_touch_opportunities
            && self.clues.min(demand) >= other.clues.min(demand)
            && self.playable_finesse_opportunities >= other.playable_finesse_opportunities
            && (accessible(self) > accessible(other)
                || self.clues.min(demand) > other.clues.min(demand)
                || self.playable_finesse_opportunities > other.playable_finesse_opportunities
                || (self.secured_future_plays >= other.secured_future_plays
                    && discards < other_discards))
    }
    fn without_speculative_finesse(mut self) -> Self {
        self.playable_finesse_opportunities = 0;
        self.finesse_opportunities = 0;
        self.conditional_successors = 0;
        self.clue_demand = 0;
        self
    }

    /// Compare developed points at equal elapsed time, including held useful
    /// cards. This is a strategic preference, not a guaranteed-score proof.
    /// A surplus refund must not outweigh an additional developed card; only
    /// new secured cards may account for additional hand congestion.
    /// Held cards do not compensate for less realized progress at this cutoff.
    /// Otherwise a one-action clue frontier can indefinitely postpone an
    /// available play merely by adding another card to the team's queue.
    /// This guards the development shortcut, not the general clue/play order:
    /// a clue can still win on safety, policy, or its longer observed line.
    fn developed_points_preference(self, other: Self) -> bool {
        // A critical Save the other line has funded but not yet given is an
        // obligation, not a card this line developed and the other did not
        // (p4v0s9 #20: Cathy's blue 5 is saved one action later, with five
        // clue tokens in hand). `preserves_funded_progress` allows the same.
        let pending = if other.clue_demand >= other.exposed_critical_chops {
            other
                .exposed_critical_chops
                .saturating_sub(self.exposed_critical_chops)
        } else {
            0
        };
        self.score >= other.score
            && other
                .exposed_chop_quality
                .no_worse_than(self.exposed_chop_quality)
            && self.score.saturating_add(self.secured_future_plays)
                > other
                    .score
                    .saturating_add(other.secured_future_plays)
                    .saturating_add(pending)
            && self.clues >= self.clue_demand
            && other.clues >= other.clue_demand
            && self.exposed_critical_chops <= other.exposed_critical_chops
            && self.save_pressure <= other.save_pressure
            && self.foregone_touch_opportunities <= other.foregone_touch_opportunities
            && self
                .blocked_clued_cards
                .saturating_sub(other.blocked_clued_cards)
                <= self
                    .secured_future_plays
                    .saturating_sub(other.secured_future_plays)
    }

    /// Unknown successors can break a genuine progress tie, but cannot buy
    /// away a token needed for a save, repair, or the follow-up clue itself.
    fn conditional_continuation_preference(self, other: Self) -> Option<bool> {
        let demand = self.clue_demand.max(other.clue_demand);
        if self.clues < demand
            || other.clues < demand
            || self.conditional_successors == other.conditional_successors
        {
            return None;
        }
        let mut left = self.without_speculative_finesse();
        let mut right = other.without_speculative_finesse();
        left.clues = 0;
        right.clues = 0;
        left.clue_demand = 0;
        right.clue_demand = 0;
        (left == right).then_some(self.conditional_successors > other.conditional_successors)
    }

    pub(crate) fn dominates(self, other: Self) -> bool {
        let (self_value, other) = (
            self.without_speculative_finesse(),
            other.without_speculative_finesse(),
        );
        self_value.dominates_resources(other)
    }

    /// Equal-cost clues with equal realized progress should prefer more
    /// newly secured cards over the readiness of already secured cards.
    /// The caller verifies elapsed time and the actual clue bill.
    fn clue_efficiency_preference(self, other: Self) -> bool {
        if self.score != other.score
            || self.clues != other.clues
            || self.secured_future_plays <= other.secured_future_plays
            || self.clue_demand > other.clue_demand
        {
            return false;
        }
        let normalize = |mut value: Self| {
            value.committed_future_plays = 0;
            value.visible_successors = 0;
            value
        };
        normalize(self).dominates(normalize(other))
    }

    fn dominates_resources(self, other: Self) -> bool {
        self != other
            && other.exposed_chop_quality.no_worse_than(self.exposed_chop_quality)
            && self.foregone_blind_plays <= other.foregone_blind_plays
            && self.conditional_prompt_chains >= other.conditional_prompt_chains
            && self.score >= other.score
            && self.clues >= other.clues
            && self.score.saturating_add(self.identified_future_plays)
                >= other.score.saturating_add(other.identified_future_plays)
            && self.exposed_critical_chops <= other.exposed_critical_chops
            && self.exposed_bottom_deck_chops <= other.exposed_bottom_deck_chops
            && self.blocked_clued_cards <= other.blocked_clued_cards
            && self.score.saturating_add(self.secured_future_plays)
                >= other.score.saturating_add(other.secured_future_plays)
            && self.score.saturating_add(self.committed_future_plays)
                >= other.score.saturating_add(other.committed_future_plays)
            // Rank/distance preferences compare equal amounts of present
            // and future progress. They must not forbid converting a secured
            // card into a stack point or obtaining additional future plays.
            && (self.score != other.score
                || self.secured_future_plays != other.secured_future_plays
                || self.committed_future_plays != other.committed_future_plays
                || self.secured_card_quality.no_worse_than(other.secured_card_quality))
            && self.protected_bottom_deck_risks >= other.protected_bottom_deck_risks
            && self.visible_successors >= other.visible_successors
            && self.save_pressure <= other.save_pressure
            && self.foregone_touch_opportunities <= other.foregone_touch_opportunities
    }
}

/// Why a deterministic symbolic continuation stopped.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SymbolicStopReason {
    /// The game ended; no subsequent action exists.
    Terminal,
    /// No convention-policy action remained.
    #[default]
    Choice,
    /// The next action depended on an unresolved card identity.
    UnknownIdentity,
    /// Hidden information can change the next player's convention interpretation.
    UnknownInterpretation,
    /// The configured symbolic-action bound was reached.
    Limit,
    /// A nested player perspective could not be reconstructed.
    ProjectionUnavailable,
}

impl SymbolicLineOutcome {
    fn compare(self, other: Self) -> Ordering {
        other
            .strikes
            .cmp(&self.strikes)
            .then_with(|| self.score_gain.cmp(&other.score_gain))
            .then_with(|| self.net_clues().cmp(&other.net_clues()))
            .then_with(|| other.discards.cmp(&self.discards))
            .then_with(|| self.actions.cmp(&other.actions))
    }

    fn net_clues(self) -> i16 {
        i16::from(self.clues_gained) - i16::from(self.clues_spent)
    }
}

/// Result of deterministic symbolic planning or an exhaustive endgame solve.
#[derive(Clone, Debug, PartialEq)]
pub struct PlannerResult {
    pub best_action: Action,
    /// True when the returned move is best-so-far, not a completed comparison.
    pub budget_exhausted: bool,
    pub phase: PlannerPhase,
    /// Exact belief size when known, otherwise the first count beyond the
    /// configured exact-world limit.
    pub world_count: WorldCount,
    pub exact_nodes: u64,
    /// Why exhaustive solving completed, was skipped, or was abandoned.
    pub exact_status: ExactSearchStatus,
    pub root_actions: Vec<PlannerActionEvaluation>,
    /// Pairwise symbolic comparisons, retained rather than reconstructed by diagnostics.
    pub comparisons: Vec<CandidateComparison>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExactSearchStatus {
    TerminalProof,
    Completed,
    WorldLimit,
    SingleCandidate,
    PreflightLimit,
    ConditionalAdmission,
    NodeLimit,
    DepthLimit,
    TimeLimit,
}

/// The strongest applicable dimension in a symbolic comparison.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ComparisonReason {
    SavePrinciple,
    BottomDeckRisk,
    ForecastBottomDeckRisk,
    ExposedBottomDeckChops,
    RotationDevelopment,
    FundedProgress,
    ClueEfficiency,
    ProgressTiming,
    ProtectedDevelopment,
    PolicyTier,
    TerminalProgress,
    PerfectFinish,
    KnownStrikes,
    ConditionalStrikes,
    EndpointResources,
    ConventionPlayOrder,
    PriorityRefundTiming,
    ConditionalOpportunity,
    SpeculativeFinesse,
    SavePressure,
    WaitingOpportunity,
    TeammateClueHandoff,
    MajorityCoverage,
    KnownCoverageScheduling,
    /// Otherwise equal lines: the player with the fewest useful cards discards.
    DiscardAssignment,
    ConventionPreference,
    /// Same touched cards and convention line; color over rank.
    SameMoveInformation,
    PreferredAction,
    LineProgress,
    PlayCertainty,
    TrashCertainty,
    CriticalTouch,
    OldestTouch,
    PlayableTouch,
    NewTouch,
    StableOrder,
}

/// Authority of an ordering edge. Heuristics never establish forecast dominance.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ComparisonAuthority {
    Policy,
    Forecast,
    Heuristic,
}

impl ComparisonReason {
    #[must_use]
    pub const fn authority(self) -> ComparisonAuthority {
        match self {
            Self::SavePrinciple
            | Self::PolicyTier
            | Self::ConventionPlayOrder
            | Self::DiscardAssignment
            | Self::SameMoveInformation => ComparisonAuthority::Policy,
            Self::BottomDeckRisk
            | Self::ForecastBottomDeckRisk
            | Self::ExposedBottomDeckChops
            | Self::FundedProgress
            | Self::ClueEfficiency
            | Self::PriorityRefundTiming
            | Self::ProgressTiming
            | Self::KnownStrikes
            | Self::ConditionalStrikes
            | Self::EndpointResources
            | Self::LineProgress
            | Self::TerminalProgress
            | Self::PerfectFinish => ComparisonAuthority::Forecast,
            Self::RotationDevelopment
            | Self::ProtectedDevelopment
            | Self::ConditionalOpportunity
            | Self::SpeculativeFinesse
            | Self::SavePressure
            | Self::WaitingOpportunity
            | Self::TeammateClueHandoff
            | Self::MajorityCoverage
            | Self::KnownCoverageScheduling
            | Self::ConventionPreference
            | Self::PreferredAction
            | Self::PlayCertainty
            | Self::TrashCertainty
            | Self::CriticalTouch
            | Self::OldestTouch
            | Self::PlayableTouch
            | Self::NewTouch
            | Self::StableOrder => ComparisonAuthority::Heuristic,
        }
    }
}

/// Partial endpoint order. Incomparable does not mean equivalent or inferior.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EndpointComparison {
    PreferLeft(ComparisonReason),
    PreferRight(ComparisonReason),
    Equivalent,
    Incomparable,
}

impl EndpointComparison {
    /// `Greater` prefers the left line and `Less` the right one; `Equal`
    /// decides nothing.
    const fn from_ordering(ordering: Ordering, reason: ComparisonReason) -> Option<Self> {
        match ordering {
            Ordering::Greater => Some(Self::PreferLeft(reason)),
            Ordering::Less => Some(Self::PreferRight(reason)),
            Ordering::Equal => None,
        }
    }

    /// The left line when `left` holds, otherwise the right line when
    /// `right` holds. `right` is evaluated only when `left` fails.
    fn prefer(
        reason: ComparisonReason,
        left: impl FnOnce() -> bool,
        right: impl FnOnce() -> bool,
    ) -> Option<Self> {
        if left() {
            Some(Self::PreferLeft(reason))
        } else if right() {
            Some(Self::PreferRight(reason))
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CandidateComparison {
    pub authority: ComparisonAuthority,
    /// Exact checkpoint operands retained only when diagnostic tracing is enabled.
    pub basis: Option<ComparisonBasis>,
    pub left: Action,
    pub right: Action,
    pub endpoint: EndpointComparison,
    pub preferred: Action,
    pub reason: ComparisonReason,
    /// The preference graph contains a path back across this edge.
    pub in_cycle: bool,
}

fn exact_skip_status(
    count: WorldCount,
    conditional_clues: bool,
    candidates: usize,
) -> ExactSearchStatus {
    if !count.is_exact() {
        ExactSearchStatus::WorldLimit
    } else if conditional_clues {
        ExactSearchStatus::ConditionalAdmission
    } else if candidates == 1 {
        ExactSearchStatus::SingleCandidate
    } else {
        ExactSearchStatus::PreflightLimit
    }
}

fn has_conditional_clues(analysis: &ConventionAnalysis) -> bool {
    analysis.clue_explanations.iter().any(|clue| {
        clue.validation
            .is_some_and(|checks| checks.any_unresolved())
    })
}

/// The planner comparison stage that decided a pairwise preference.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ComparisonStage {
    PriorityRefundTiming,
    FundedProgress,
    ClueEfficiency,
    ProgressTiming,
    FirstRotation,
    SharedHorizon,
    NormalizedEndpoints,
    DiscardAssignment,
    KnownCoverageScheduling,
    MajorityCoverage,
}

impl ComparisonStage {
    /// The stable name used in explanations and JSON output.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PriorityRefundTiming => "priorityRefundTiming",
            Self::FundedProgress => "fundedProgress",
            Self::ClueEfficiency => "clueEfficiency",
            Self::ProgressTiming => "progressTiming",
            Self::FirstRotation => "firstRotation",
            Self::SharedHorizon => "sharedHorizon",
            Self::NormalizedEndpoints => "normalizedEndpoints",
            Self::DiscardAssignment => "discardAssignment",
            Self::KnownCoverageScheduling => "knownCoverageScheduling",
            Self::MajorityCoverage => "majorityCoverage",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ComparisonBasis {
    pub stage: ComparisonStage,
    pub horizon: usize,
    pub left: Vec<RotationCheckpoint>,
    pub right: Vec<RotationCheckpoint>,
    pub clue_cost_bounds: Option<((u8, u8), (u8, u8))>,
    pub scheduled_refunds: Option<(u8, u8)>,
    /// Physical assignment mass for a conditional replacement; not known identity.
    pub coverage_probability: Option<(hanabi_core::Card, u64, u64)>,
}

fn retain_comparison_basis(
    basis: &mut Option<ComparisonBasis>,
    stage: ComparisonStage,
    horizon: usize,
    left: impl FnOnce() -> Vec<RotationCheckpoint>,
    right: impl FnOnce() -> Vec<RotationCheckpoint>,
) {
    if crate::diagnostics::enabled() {
        *basis = Some(ComparisonBasis {
            stage,
            horizon,
            left: left(),
            right: right(),
            clue_cost_bounds: None,
            scheduled_refunds: None,
            coverage_probability: None,
        });
    }
}

/// Plans from known information without random world construction.
///
/// Early and midgame positions remain symbolic: hidden cards are identity
/// domains constrained by clues, convention inferences, and remaining copy
/// counts. When world and estimated node counts fit their limits, exact
/// search enumerates identity permutations within the move-time budget. Exact
/// recursion groups worlds by the acting player's observation before choosing an action, so it
/// never conditions a decision on simulator truth that the player cannot see.
///
/// # Errors
///
/// Returns [`PlannerError`] for invalid observations, convention failures,
/// illegal transitions, or an unactionable position.
pub fn plan_move(
    information_set: &InformationSet,
    convention: SupportedConvention,
    config: PlannerConfig,
) -> Result<PlannerResult, PlannerError> {
    let control = crate::AnalysisControl::default();
    let _budget = crate::budget::Scope::enter(config.move_time_limit, &control);
    let _memo = crate::h_group::begin_analysis_replay_memo();
    crate::budget::run(|| {
        crate::budget::checkpoint();
        let analysis = convention.analyze(information_set.deductions());
        plan_move_in_scope(information_set, convention, &analysis, config, &control)
    })
    .map_err(|stop| PlannerError::Stopped(stop.reason()))?
}

/// Plans from an already compiled convention analysis. The caller has
/// entered the request's move budget ([`crate::budget::Scope`]) and replay
/// memo, which also cover the inference that produced `analysis`.
pub(crate) fn plan_move_in_scope(
    information_set: &InformationSet,
    convention: SupportedConvention,
    analysis: &ConventionAnalysis,
    config: PlannerConfig,
    control: &crate::AnalysisControl,
) -> Result<PlannerResult, PlannerError> {
    #[cfg(test)]
    let _profile = crate::test_profile::span("planner");
    let candidates = planning_candidates(analysis);
    if candidates.is_empty() {
        return Err(PlannerError::NoCandidateActions);
    }
    let mut progress = PlanningProgress {
        evaluations: candidates
            .iter()
            .copied()
            .map(|action| {
                with_same_move_preferences(
                    symbolic_evaluation(information_set.deductions(), action),
                    analysis,
                )
            })
            .collect(),
        count: None,
        exact_nodes: 0,
        exact_status: ExactSearchStatus::TimeLimit,
    };
    let request = PlanningRequest {
        information_set,
        convention,
        analysis,
        config,
        control,
        candidates: candidates.len(),
        conditional_clues: has_conditional_clues(analysis),
    };
    match crate::budget::run(|| plan_move_inner(&request, &mut progress)) {
        Ok(result) => result,
        Err(crate::budget::Stop::MoveDeadline) => {
            #[cfg(test)]
            crate::budget::assert_explicit_test_limit(config.move_time_limit);
            progress.fallback(analysis.preferred_action, information_set.view())
        }
        Err(stop) => Err(PlannerError::Stopped(stop.reason())),
    }
}

/// One root planning request, with the facts every phase shares.
struct PlanningRequest<'a> {
    information_set: &'a InformationSet,
    convention: SupportedConvention,
    analysis: &'a ConventionAnalysis,
    config: PlannerConfig,
    control: &'a crate::AnalysisControl,
    /// The number of [`planning_candidates`].
    candidates: usize,
    /// See [`has_conditional_clues`].
    conditional_clues: bool,
}

struct PlanningProgress {
    evaluations: Vec<PlannerActionEvaluation>,
    count: Option<WorldCount>,
    exact_nodes: u64,
    exact_status: ExactSearchStatus,
}
impl PlanningProgress {
    /// A completed exact decision for the root candidate at `best`.
    fn exact_result(
        &mut self,
        best: usize,
        world_count: WorldCount,
        exact_nodes: u64,
        exact_status: ExactSearchStatus,
    ) -> PlannerResult {
        PlannerResult {
            budget_exhausted: false,
            best_action: self.evaluations[best].action,
            phase: PlannerPhase::Exact,
            world_count,
            exact_nodes,
            exact_status,
            root_actions: std::mem::take(&mut self.evaluations),
            comparisons: Vec::new(),
        }
    }

    fn fallback(
        mut self,
        preferred: Option<Action>,
        source: &PlayerView,
    ) -> Result<PlannerResult, PlannerError> {
        // A contradictory belief must never become an admitted fallback merely
        // because its enumeration timed out before finding any world.
        let count = self
            .count
            .ok_or(PlannerError::Stopped(crate::AnalysisStopped::Deadline))?;
        let completed = self
            .evaluations
            .iter()
            .filter(|candidate| candidate.projection_evaluated)
            .cloned()
            .collect::<Vec<_>>();
        let (best, comparisons) =
            compare_symbolic_candidates_in_view(&completed, preferred, source);
        let best_action = best
            .map(|index| completed[index].action)
            .or_else(|| {
                preferred.filter(|action| {
                    self.evaluations
                        .iter()
                        .any(|candidate| candidate.action == *action)
                })
            })
            .or_else(|| {
                self.evaluations
                    .iter()
                    .max_by_key(|candidate| candidate.preference)
                    .map(|candidate| candidate.action)
            })
            .ok_or(PlannerError::NoCandidateActions)?;
        for candidate in &mut self.evaluations {
            candidate.exact = None;
        }
        Ok(PlannerResult {
            best_action,
            budget_exhausted: true,
            phase: PlannerPhase::Symbolic,
            world_count: count,
            exact_nodes: self.exact_nodes,
            exact_status: self.exact_status,
            root_actions: self.evaluations,
            comparisons,
        })
    }
}

fn plan_move_inner(
    request: &PlanningRequest<'_>,
    progress: &mut PlanningProgress,
) -> Result<PlannerResult, PlannerError> {
    let PlanningRequest {
        information_set,
        convention,
        analysis,
        config,
        control,
        candidates,
        conditional_clues,
    } = *request;
    control.checkpoint().map_err(PlannerError::Stopped)?;
    let objective = config.objective;
    let deductions = information_set.deductions();
    let preferred = analysis.preferred_action;
    let count = request.count_worlds(progress)?;
    let counted_worlds = count.worlds();
    // Enumerated at most once, by whichever exact phase needs them first.
    let mut worlds = None;

    if count.is_exact()
        && !conditional_clues
        && counted_worlds > 0
        && objective == PlanningObjective::PerfectScore
        && information_set
            .view()
            .play_stacks
            .iter()
            .map(Vec::len)
            .sum::<usize>()
            == usize::from(MAX_SCORE) - 1
    {
        let proof = prove_unanimous_terminal_perfect(
            request.worlds(&mut worlds, counted_worlds)?,
            &mut progress.evaluations,
            preferred,
        )
        .map_err(PlannerError::Rule)?;
        control.checkpoint().map_err(PlannerError::Stopped)?;
        if let Some((best_index, tested_actions)) = proof {
            return Ok(progress.exact_result(
                best_index,
                count,
                tested_actions,
                ExactSearchStatus::TerminalProof,
            ));
        }
    }
    // With one admissible action, searching its continuations cannot change
    // the choice. Still validate current beliefs and retain terminal proofs
    // above; only omit the otherwise unnecessary exhaustive continuation.
    let full_exact_search = candidates > 1
        && !conditional_clues
        && count.is_exact()
        && counted_worlds > 0
        && exact_preflight(
            information_set.view(),
            counted_worlds,
            candidates,
            config.exact_node_limit,
        );
    let mut exact_nodes = 0;
    let mut exact_status = exact_skip_status(count, conditional_clues, candidates);
    progress.exact_status = exact_status;
    if full_exact_search {
        progress.exact_status = ExactSearchStatus::TimeLimit;
        let (best, nodes, status) = run_exact_search(
            request.worlds(&mut worlds, counted_worlds)?,
            convention,
            config,
            preferred,
            &mut progress.evaluations,
            control,
        )?;
        exact_nodes = nodes;
        exact_status = status;
        progress.exact_status = status;
        progress.exact_nodes = nodes;
        if let Some(index) = best {
            return Ok(progress.exact_result(index, count, exact_nodes, exact_status));
        }
    }

    // The admitted policy move is the initial incumbent. Complete it first.
    project_symbolic_roots(
        deductions,
        convention,
        &mut progress.evaluations,
        preferred,
        control,
    )?;
    symbolic_result(
        deductions.view(),
        std::mem::take(&mut progress.evaluations),
        preferred,
        count,
        exact_nodes,
        exact_status,
    )
}

impl PlanningRequest<'_> {
    /// Checks that the belief admits a world, then counts its worlds up to
    /// the exact-search limit. `progress` records each count as it is
    /// established, for a deadline fallback.
    fn count_worlds(&self, progress: &mut PlanningProgress) -> Result<WorldCount, PlannerError> {
        let belief = &self.analysis.belief_constraints;
        let exists = self
            .information_set
            .world_count_with_control(belief, 0, self.control)
            .map_err(PlannerError::Stopped)?;
        if exists == WorldCount::Exact(0) {
            return Err(PlannerError::ConventionBeliefConflict);
        }
        progress.count = Some(exists);
        let count = self
            .information_set
            .world_count_with_control(belief, self.config.exact_world_limit, self.control)
            .map_err(PlannerError::Stopped)?;
        progress.count = Some(count);
        if count == WorldCount::Exact(0) {
            return Err(PlannerError::ConventionBeliefConflict);
        }
        Ok(count)
    }

    /// The belief's complete worlds, enumerated on first use after the
    /// bounded count found `counted_worlds` of them.
    fn worlds<'w>(
        &self,
        worlds: &'w mut Option<Vec<FullState>>,
        counted_worlds: u64,
    ) -> Result<&'w [FullState], PlannerError> {
        if worlds.is_none() {
            *worlds = Some(
                self.information_set
                    .collect_worlds_after_count(
                        &self.analysis.belief_constraints,
                        usize::try_from(counted_worlds).unwrap_or(usize::MAX),
                        self.control,
                    )
                    .map_err(PlannerError::EnumerateWorlds)?,
            );
        }
        Ok(worlds.as_deref().unwrap_or_default())
    }
}

fn run_exact_search(
    worlds: &[FullState],
    convention: SupportedConvention,
    config: PlannerConfig,
    preferred: Option<Action>,
    evaluations: &mut [PlannerActionEvaluation],
    control: &crate::AnalysisControl,
) -> Result<(Option<usize>, u64, ExactSearchStatus), PlannerError> {
    #[cfg(test)]
    let _profile = crate::test_profile::span("exact_search");
    let mut budget = ExactBudget {
        used: 0,
        limit: config.exact_node_limit,
        control,
    };
    let searched = crate::budget::run(|| {
        evaluate_exact_root(
            worlds,
            convention,
            config.objective,
            evaluations,
            preferred,
            &mut budget,
        )
    });
    let searched = match searched {
        Ok(result) => result,
        Err(crate::budget::Stop::MoveDeadline) => {
            return Ok((None, budget.used, ExactSearchStatus::TimeLimit));
        }
        Err(crate::budget::Stop::Request(reason)) => return Err(PlannerError::Stopped(reason)),
    };
    let status = match searched {
        Ok((values, proven)) => {
            for (evaluation, value) in evaluations.iter_mut().zip(values) {
                evaluation.exact = value;
            }
            let best = proven
                .or_else(|| best_exact_index(evaluations, config.objective, preferred))
                .ok_or(PlannerError::NoCandidateActions)?;
            return Ok((Some(best), budget.used, ExactSearchStatus::Completed));
        }
        Err(ExactAbort::BudgetExceeded) => ExactSearchStatus::NodeLimit,
        Err(ExactAbort::DepthExceeded) => ExactSearchStatus::DepthLimit,
        Err(ExactAbort::InvalidCurrentPlayer | ExactAbort::NoCandidateActions) => {
            return Err(PlannerError::NoCandidateActions);
        }
        Err(ExactAbort::InformationSet(error)) => return Err(PlannerError::InformationSet(error)),
        Err(ExactAbort::Rule(error)) => return Err(PlannerError::Rule(error)),
        Err(ExactAbort::Stopped(error)) => return Err(PlannerError::Stopped(error)),
    };
    Ok((None, budget.used, status))
}

fn project_symbolic_roots(
    deductions: &LogicalDeductions,
    convention: SupportedConvention,
    evaluations: &mut [PlannerActionEvaluation],
    preferred: Option<Action>,
    control: &crate::AnalysisControl,
) -> Result<(), PlannerError> {
    // Project the incumbent first without changing the final comparator's
    // stable candidate order or skipping any alternatives when time permits.
    // Then the few plays and discards, before the many clues: when every
    // clue is an interchangeable Burn, the budget must not run out before
    // the actor's own discard has a forecast to compare.
    let mut order = (0..evaluations.len()).collect::<Vec<_>>();
    order.sort_by_key(|index| {
        let action = evaluations[*index].action;
        (
            Some(action) != preferred,
            matches!(action, Action::Clue { .. }),
        )
    });
    for index in order {
        let evaluation = &mut evaluations[index];
        control.checkpoint().map_err(PlannerError::Stopped)?;
        (evaluation.symbolic_line, evaluation.projection) = convention
            .project_symbolic_projection(deductions.view(), evaluation.action, 32, control)
            .map_err(PlannerError::Stopped)?;
        evaluation.projection_evaluated = true;
    }
    control.checkpoint().map_err(PlannerError::Stopped)
}

fn symbolic_result(
    source: &PlayerView,
    evaluations: Vec<PlannerActionEvaluation>,
    preferred: Option<Action>,
    world_count: WorldCount,
    exact_nodes: u64,
    exact_status: ExactSearchStatus,
) -> Result<PlannerResult, PlannerError> {
    let (best_index, comparisons) =
        compare_symbolic_candidates_in_view(&evaluations, preferred, source);
    let best_index = best_index.ok_or(PlannerError::NoCandidateActions)?;
    Ok(PlannerResult {
        budget_exhausted: false,
        best_action: evaluations[best_index].action,
        phase: PlannerPhase::Symbolic,
        world_count,
        exact_nodes,
        exact_status,
        root_actions: evaluations,
        comparisons,
    })
}

/// One bounded strategic choice inside a forecast. Uses the same candidate
/// admission and endpoint comparator as the root; its leaf policy does not
/// recursively invoke this chooser.
#[cfg(test)]
pub(crate) fn choose_projected_follow_up(
    deductions: &LogicalDeductions,
    profile: crate::HGroupProfile,
    control: &crate::AnalysisControl,
) -> Result<Option<Action>, crate::AnalysisStopped> {
    choose_projected_follow_up_from(deductions.view(), deductions, profile, control)
}

/// Preserve the original observer separately from the modeled actor. The
/// optional majority response is a conditional forecast choice, not a change
/// to admission, card knowledge, or exact-search outcomes.
pub(crate) fn choose_projected_follow_up_from(
    source: &PlayerView,
    deductions: &LogicalDeductions,
    profile: crate::HGroupProfile,
    control: &crate::AnalysisControl,
) -> Result<Option<Action>, crate::AnalysisStopped> {
    choose_projected_follow_up_excluding(source, deductions, profile, control, &[])
}

/// As [`choose_projected_follow_up_from`], without the `excluded` actions: a
/// forecast drops a teammate's clue it cannot evaluate, because the response
/// runs through cards the forecaster cannot see, and takes their next choice.
pub(crate) fn choose_projected_follow_up_excluding(
    source: &PlayerView,
    deductions: &LogicalDeductions,
    profile: crate::HGroupProfile,
    control: &crate::AnalysisControl,
    excluded: &[Action],
) -> Result<Option<Action>, crate::AnalysisStopped> {
    let convention = SupportedConvention::HGroup(profile);
    let analysis = convention.analyze(deductions);
    let mut candidates = planning_candidates(&analysis).into_owned();
    candidates.retain(|candidate| !excluded.contains(&candidate.action));
    if candidates.is_empty() {
        return Ok(None);
    }
    // Try the ordinary preferred move first. A certified perfect finish
    // below reaches the score ceiling without branching or assumptions.
    candidates.sort_by_key(|candidate| Some(candidate.action) != analysis.preferred_action);
    if candidates.len() == 1 {
        crate::diagnostics::record(
            deductions.view(),
            &analysis,
            &[],
            &[],
            Some(candidates[0].action),
        );
        return Ok(Some(candidates[0].action));
    }
    let mut evaluations = Vec::with_capacity(candidates.len());
    for candidate in candidates.iter().copied() {
        control.checkpoint()?;
        let mut evaluation =
            with_same_move_preferences(symbolic_evaluation(deductions, candidate), &analysis);
        (evaluation.symbolic_line, evaluation.projection) =
            crate::h_group::symbolic_line::project_leaf_projection(
                deductions.view(),
                profile,
                candidate.action,
                control,
            )?;
        evaluation.projection_evaluated = true;
        let perfect = has_unconditional_perfect_finish(&evaluation);
        evaluations.push(evaluation);
        if perfect {
            // No alternative can improve on an unconditional, funded 25
            // without strikes. In particular, do not recursively expand
            // every interchangeable Burn after all useful cards are clued.
            crate::diagnostics::record(
                deductions.view(),
                &analysis,
                &evaluations,
                &[],
                Some(candidate.action),
            );
            return Ok(Some(candidate.action));
        }
    }
    let (mut best, mut comparisons) =
        compare_symbolic_candidates_in_view(&evaluations, analysis.preferred_action, source);
    if let Some(index) = best
        && let Some(majority) = majority::choose(
            source,
            deductions.view(),
            profile,
            &evaluations,
            index,
            &mut comparisons,
            control,
        )?
    {
        best = Some(majority);
    }
    let selected = best.map(|index| evaluations[index].action);
    crate::diagnostics::record(
        deductions.view(),
        &analysis,
        &evaluations,
        &comparisons,
        selected,
    );
    Ok(selected)
}

/// Applies convention-forced continuations identically at the root and at
/// every exact observation group. Borrowing the normal action list avoids an
/// allocation on the common path.
fn planning_candidates(analysis: &ConventionAnalysis) -> Cow<'_, [ConventionAction]> {
    analysis.forced_action.map_or_else(
        || Cow::Borrowed(analysis.actions.as_slice()),
        |forced| {
            Cow::Owned(vec![
                analysis
                    .actions
                    .iter()
                    .find(|candidate| candidate.action == forced)
                    .copied()
                    .unwrap_or(ConventionAction {
                        action: forced,
                        preference: crate::ActionPreference::new(0, false)
                            .with_policy_tier(ConventionPolicyTier::Required),
                        reason: crate::ConventionActionReason::Fallback,
                    }),
            ])
        },
    )
}

fn exact_preflight(view: &PlayerView, worlds: u64, root_actions: usize, node_limit: u64) -> bool {
    let remaining_turns = view.final_turns_remaining.map_or_else(
        || view.hands.len().saturating_add(view.deck_size),
        usize::from,
    );
    // A forced root can reveal several legal continuations. Eight is a
    // conservative floor without forbidding every tractable final-round solve.
    let branching = u64::try_from(root_actions.max(8)).unwrap_or(u64::MAX);
    let mut estimate = worlds;
    let mut frontier = worlds;
    for _ in 0..remaining_turns {
        frontier = frontier.saturating_mul(branching);
        estimate = estimate.saturating_add(frontier);
        if estimate > node_limit {
            return false;
        }
    }
    true
}

/// Finds a root play that ends every convention-consistent world at 25.
///
/// A unanimous perfect terminal result is globally maximal under the
/// perfect-score objective. Non-play actions cannot immediately increase a
/// score of 24, so only admitted plays need to be checked. Among multiple
/// proofs, ordinary convention ordering remains the deterministic tie-break.
fn prove_unanimous_terminal_perfect(
    worlds: &[FullState],
    evaluations: &mut [PlannerActionEvaluation],
    preferred: Option<Action>,
) -> Result<Option<(usize, u64)>, RuleError> {
    let mut tested_actions = 0_u64;
    let mut best: Option<(usize, crate::ActionPreference, bool)> = None;
    for (index, evaluation) in evaluations.iter_mut().enumerate() {
        if !matches!(evaluation.action, Action::Play(_)) {
            continue;
        }
        tested_actions += 1;
        let mut value = ExactActionValue {
            worlds: 0,
            perfect_worlds: 0,
            score_sum: 0,
            strikeout_worlds: 0,
            score_ceiling_sum: 0,
        };
        let mut unanimous = true;
        for world in worlds {
            crate::budget::checkpoint();
            let mut advanced = world.clone();
            advanced.apply(evaluation.action)?;
            if advanced.final_score() != Some(MAX_SCORE) {
                unanimous = false;
                break;
            }
            value.add(terminal_value(&advanced));
        }
        if !unanimous {
            continue;
        }
        evaluation.exact = Some(value);
        let priority = evaluation.preference;
        let is_preferred = preferred == Some(evaluation.action);
        let replace =
            best.as_ref()
                .is_none_or(|(current_index, current_priority, current_preferred)| {
                    priority
                        .cmp(current_priority)
                        .then_with(|| is_preferred.cmp(current_preferred))
                        .then_with(|| current_index.cmp(&index))
                        == Ordering::Greater
                });
        if replace {
            best = Some((index, priority, is_preferred));
        }
    }
    Ok(best.map(|(index, _, _)| (index, tested_actions)))
}

#[allow(clippy::cast_precision_loss)]
fn ratio(numerator: u64, denominator: u64) -> f64 {
    if denominator == 0 {
        0.0
    } else {
        numerator as f64 / denominator as f64
    }
}

fn symbolic_evaluation(
    deductions: &LogicalDeductions,
    convention_action: ConventionAction,
) -> PlannerActionEvaluation {
    let action = convention_action.action;
    let view = deductions.view();
    let assessment = match action {
        Action::Play(card) | Action::Discard(card) => assess_card(deductions, card),
        Action::Clue { .. } => None,
    };
    let (newly_touched, immediately_playable_touched, critical_touched, oldest_card_touched) =
        match action {
            Action::Clue { target, clue } => clue_effects(view, target.index(), clue),
            Action::Play(_) | Action::Discard(_) => (0, 0, 0, false),
        };
    PlannerActionEvaluation {
        projection_evaluated: false,
        action,
        preference: convention_action.preference,
        certainly_playable: assessment.is_some_and(|value| value.certainly_playable),
        certainly_useless: assessment.is_some_and(|value| value.certainly_useless),
        draws_card: view.deck_size > 0 && matches!(action, Action::Play(_) | Action::Discard(_)),
        newly_touched,
        immediately_playable_touched,
        critical_touched,
        oldest_card_touched,
        symbolic_line: SymbolicLineOutcome::default(),
        projection: crate::ProjectionEvidence::default(),
        exact: None,
        outranks_same_move: Vec::new(),
        chop_moves_bottom_deck_risk: false,
    }
}

fn with_same_move_preferences(
    mut evaluation: PlannerActionEvaluation,
    analysis: &ConventionAnalysis,
) -> PlannerActionEvaluation {
    evaluation.outranks_same_move = analysis
        .same_move_preferences
        .iter()
        .filter(|(better, _)| *better == evaluation.action)
        .map(|(_, worse)| *worse)
        .collect();
    evaluation.chop_moves_bottom_deck_risk =
        analysis.bottom_deck_chop_moves.contains(&evaluation.action);
    evaluation
}

fn clue_effects(view: &PlayerView, target: usize, clue: Clue) -> (u8, u8, u8, bool) {
    let Some(hand) = view.hands.get(target) else {
        return (0, 0, 0, false);
    };
    let oldest = hand.first().map(|card| card.id);
    let stack_heights = view.stack_heights();
    hand.iter()
        .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
        .fold((0_u8, 0_u8, 0_u8, false), |value, card| {
            let (new, playable, critical, touched_oldest) = value;
            let identity = card.identity.expect("another player's hand is visible");
            (
                new + u8::from(!card.clues.has_positive_clue(clue)),
                playable
                    + u8::from(identity.rank.number() == stack_heights[identity.suit.index()] + 1),
                critical + u8::from(is_publicly_critical(view, identity)),
                touched_oldest || oldest == Some(card.id),
            )
        })
}

fn is_publicly_critical(view: &PlayerView, identity: hanabi_core::Card) -> bool {
    if view.play_stacks[identity.suit.index()].len() >= usize::from(identity.rank.number()) {
        return false;
    }
    view.is_last_copy(identity)
}

/// Compares every pair of candidates from `source`'s perspective and selects
/// the best, falling back to observer-dependent evidence (known coverage and
/// discard assignment) where the forecasts alone do not decide.
fn compare_symbolic_candidates_in_view(
    evaluations: &[PlannerActionEvaluation],
    preferred: Option<Action>,
    source: &PlayerView,
) -> (Option<usize>, Vec<CandidateComparison>) {
    compare_symbolic_candidates_with(evaluations, preferred, |a, b, endpoint, basis| {
        observer_comparison(source, a, b, endpoint, basis)
    })
}

/// Lets `source`'s view decide a pair the forecasts left open.
fn observer_comparison(
    source: &PlayerView,
    a: &PlannerActionEvaluation,
    b: &PlannerActionEvaluation,
    mut endpoint: EndpointComparison,
    basis: &mut Option<ComparisonBasis>,
) -> EndpointComparison {
    if matches!(
        endpoint,
        EndpointComparison::Equivalent
            | EndpointComparison::Incomparable
            | EndpointComparison::PreferLeft(ComparisonReason::FundedProgress)
            | EndpointComparison::PreferRight(ComparisonReason::FundedProgress)
    ) && let Some(preference) = majority::known_coverage(source, a, b, basis)
    {
        endpoint = preference;
    }
    if matches!(
        endpoint,
        EndpointComparison::Equivalent | EndpointComparison::Incomparable
    ) && let Some(preference) = discard_assignment::compare(source, a, b, basis)
    {
        endpoint = preference;
    }
    endpoint
}

/// The pairwise comparison and cycle-safe selection, with `observer`
/// adjusting each pair's endpoint comparison.
fn compare_symbolic_candidates_with(
    evaluations: &[PlannerActionEvaluation],
    preferred: Option<Action>,
    observer: impl Fn(
        &PlannerActionEvaluation,
        &PlannerActionEvaluation,
        EndpointComparison,
        &mut Option<ComparisonBasis>,
    ) -> EndpointComparison,
) -> (Option<usize>, Vec<CandidateComparison>) {
    let count = evaluations.len();
    let mut reaches = vec![vec![false; count]; count];
    let mut evidence_reaches = reaches.clone();
    let mut comparisons = Vec::new();
    for left in 0..count {
        reaches[left][left] = true;
        evidence_reaches[left][left] = true;
        for right in left + 1..count {
            let a = &evaluations[left];
            let b = &evaluations[right];
            let (endpoint, mut basis) = same_move_comparison(a, b)
                .map_or_else(|| compare_endpoints_with_basis(a, b), |e| (e, None));
            let endpoint = observer(a, b, endpoint, &mut basis);
            match endpoint {
                EndpointComparison::PreferLeft(reason) if is_line_evidence(reason) => {
                    evidence_reaches[left][right] = true;
                }
                EndpointComparison::PreferRight(reason) if is_line_evidence(reason) => {
                    evidence_reaches[right][left] = true;
                }
                _ => {}
            }
            let (ordering, reason) = match endpoint {
                EndpointComparison::PreferLeft(reason) => (Ordering::Greater, reason),
                EndpointComparison::PreferRight(reason) => (Ordering::Less, reason),
                EndpointComparison::Equivalent | EndpointComparison::Incomparable => {
                    symbolic_fallback_comparison(a, b, preferred)
                }
            };
            reaches[left][right] = ordering.is_gt();
            reaches[right][left] = !ordering.is_gt();
            comparisons.push(CandidateComparison {
                authority: reason.authority(),
                basis,
                left: a.action,
                right: b.action,
                endpoint,
                preferred: if ordering.is_gt() { a.action } else { b.action },
                reason,
                in_cycle: false,
            });
        }
    }
    // Preserve the established cycle-safe selection. A partial endpoint order
    // plus heuristic fallback is not assumed to be transitive.
    for via in 0..count {
        for from in 0..count {
            for to in 0..count {
                reaches[from][to] |= reaches[from][via] && reaches[via][to];
                evidence_reaches[from][to] |=
                    evidence_reaches[from][via] && evidence_reaches[via][to];
            }
        }
    }
    let mut edge = 0;
    for (left, row) in reaches.iter().enumerate() {
        for (right, other) in reaches.iter().enumerate().skip(left + 1) {
            comparisons[edge].in_cycle = row[right] && other[left];
            edge += 1;
        }
    }
    // Start with the policy's ordering, then improve it using direct line
    // comparisons. A weak fallback edge must not form a cycle that restores
    // a candidate explicitly beaten by its projected alternative. If the
    // evidence itself cycles, retain its SCC and use the stable fallback.
    let fallback = |left: &usize, right: &usize| {
        symbolic_fallback_comparison(&evaluations[*left], &evaluations[*right], preferred).0
    };
    let baseline = (0..count)
        .filter(|index| reaches[*index].iter().all(|reachable| *reachable))
        .max_by(fallback);
    let selected = baseline.and_then(|seed| {
        (0..count)
            .filter(|index| evidence_reaches[*index][seed])
            .filter(|index| {
                (0..count).all(|other| {
                    !evidence_reaches[other][*index] || evidence_reaches[*index][other]
                })
            })
            .max_by(fallback)
    });
    (selected, comparisons)
}

/// Edges that may override the policy's baseline selection.
const fn is_line_evidence(reason: ComparisonReason) -> bool {
    matches!(
        reason,
        ComparisonReason::SameMoveInformation
            | ComparisonReason::PerfectFinish
            | ComparisonReason::FundedProgress
            | ComparisonReason::ClueEfficiency
            | ComparisonReason::ProgressTiming
            | ComparisonReason::BottomDeckRisk
    )
}

/// The same convention move as a color clue outranks its rank
/// twin before forecast noise between their otherwise identical lines.
fn same_move_comparison(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
) -> Option<EndpointComparison> {
    EndpointComparison::prefer(
        ComparisonReason::SameMoveInformation,
        || left.outranks_same_move.contains(&right.action),
        || right.outranks_same_move.contains(&left.action),
    )
}

fn compare_endpoints_with_basis(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
) -> (EndpointComparison, Option<ComparisonBasis>) {
    let mut basis = None;
    let comparison = compare_endpoint_evidence(left, right, &mut basis);
    let horizon = left
        .projection
        .risk_horizon()
        .min(right.projection.risk_horizon())
        .max(1);
    let risk = left
        .projection
        .recorded_bottom_deck_risks_at(horizon)
        .cmp(&right.projection.recorded_bottom_deck_risks_at(horizon));
    // A resource snapshot cannot dominate by trimming away a recorded loss.
    // Unexecuted discard possibilities belong to the assessed-risk comparison,
    // not this guard: reaching equal uncertainty earlier is not itself a loss.
    let guarded = match comparison {
        EndpointComparison::PreferLeft(
            ComparisonReason::EndpointResources
            | ComparisonReason::FundedProgress
            | ComparisonReason::ClueEfficiency
            | ComparisonReason::ProgressTiming,
        ) if risk == Ordering::Greater => EndpointComparison::Incomparable,
        EndpointComparison::PreferRight(
            ComparisonReason::EndpointResources
            | ComparisonReason::FundedProgress
            | ComparisonReason::ClueEfficiency
            | ComparisonReason::ProgressTiming,
        ) if risk == Ordering::Less => EndpointComparison::Incomparable,
        _ => comparison,
    };
    if guarded != comparison {
        basis = None;
    }
    (guarded, basis)
}

/// A funded, assumption-free terminal forecast reaches the game's score
/// ceiling. An unfinished alternative cannot earn precedence from tempo or
/// resource heuristics. This is forecast evidence, not an exhaustive-world solve.
fn has_unconditional_perfect_finish(candidate: &PlannerActionEvaluation) -> bool {
    perfect_finish_actions(&candidate.projection).is_some()
}

/// Actions until a certain 25, or `None` when the finish is not certain. A
/// discard of an unseen card branches on its identity; the finish is still
/// certain when every possible identity's line wins, and lasts as long as the
/// slowest of them.
fn perfect_finish_actions(p: &crate::ProjectionEvidence) -> Option<usize> {
    if !p.clue_branches.is_empty()
        || !p.private_branches.is_empty()
        || !p.assumptions.is_empty()
        || !p.alternatives.is_empty()
    {
        return None;
    }
    if !p.discard_branches.is_empty() {
        return p
            .discard_branches
            .iter()
            .map(|branch| perfect_finish_actions(&branch.continuation))
            .try_fold(0, |slowest, actions| Some(slowest.max(actions?)));
    }
    (p.frontier == crate::PlanFrontier::Terminal
        && p.dependencies
            .iter()
            .all(|dependency| dependency.status == crate::DependencyStatus::Supported)
        && p.unresolved_discard.is_none()
        && p.resources.unfunded_turn.is_none()
        && p.maximum_strikes() == 0
        && p.checkpoints
            .last()
            .is_some_and(|point| point.value.score == MAX_SCORE))
    .then_some(p.steps.len())
}

/// A small timing preference within teammate-leading Priority, using actual
/// scheduled plays before the actor returns, never merely a reachable five.
fn compare_priority_refund_timing(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
    basis: &mut Option<ComparisonBasis>,
) -> Option<EndpointComparison> {
    if !left.preference.teammate_play_priority || !right.preference.teammate_play_priority {
        return None;
    }
    let before_return = |candidate: &PlannerActionEvaluation| {
        let actor = candidate.projection.steps.first()?.projected.actor;
        Some(
            candidate
                .projection
                .steps
                .iter()
                .skip(1)
                .position(|step| step.projected.actor == actor)
                .map_or(candidate.projection.steps.len(), |index| index + 1),
        )
    };
    let horizon = before_return(left)?.min(before_return(right)?);
    let a = *left.projection.checkpoints.get(horizon.checked_sub(1)?)?;
    let b = *right.projection.checkpoints.get(horizon - 1)?;
    if usize::from(a.actions) != horizon
        || a.actions != b.actions
        || a.value.score != b.value.score
        || a.value.committed_future_plays != b.value.committed_future_plays
    {
        return None;
    }
    let refund = |candidate: &PlannerActionEvaluation| {
        if candidate.projection.steps.len() < horizon
            || candidate
                .projection
                .checkpoints
                .iter()
                .take(horizon)
                .any(|c| c.value.exposed_critical_chops != 0 || c.value.save_pressure != 0)
        {
            return None;
        }
        Some(
            candidate
                .projection
                .steps
                .iter()
                .take(horizon)
                .filter(|step| matches!(step.projected.action, Action::Play(_)))
                .map(|step| step.consequences.clues_gained)
                .sum::<u8>(),
        )
    };
    let refunds = (refund(left)?, refund(right)?);
    let preferred = EndpointComparison::prefer(
        ComparisonReason::PriorityRefundTiming,
        || {
            refunds.0 > refunds.1
                && a.value.clues > b.value.clues
                && a.value.preserves_funded_progress(b.value)
        },
        || {
            refunds.1 > refunds.0
                && b.value.clues > a.value.clues
                && b.value.preserves_funded_progress(a.value)
        },
    )?;
    retain_comparison_basis(
        basis,
        ComparisonStage::PriorityRefundTiming,
        horizon,
        || vec![a],
        || vec![b],
    );
    if let Some(basis) = basis {
        basis.scheduled_refunds = Some(refunds);
    }
    Some(preferred)
}

/// Compares two forecasts at the last checkpoint both reach: scheduled play
/// refunds first, then the clue cost each line still owes.
#[allow(clippy::too_many_lines)]
fn compare_at_common_horizon(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
    basis: &mut Option<ComparisonBasis>,
) -> Option<EndpointComparison> {
    let horizon = left
        .projection
        .common_horizon()
        .min(right.projection.common_horizon());
    let left_values = left.projection.checkpoints_at(horizon);
    let right_values = right.projection.checkpoints_at(horizon);
    if horizon > 0 && !left_values.is_empty() && !right_values.is_empty() {
        let refunds = (
            left.projection.play_refunds_after(horizon),
            right.projection.play_refunds_after(horizon),
        );
        let funded = |mut value: ProjectedPositionValue, refund: u8| {
            // A future 5 refund can fund discretionary follow-up work, but
            // cannot excuse an exposed critical card or an immediate Save.
            if value.exposed_critical_chops == 0 && value.save_pressure == 0 {
                value.clues = value.clues.saturating_add(refund);
            }
            value
        };
        let wins = |a: &[RotationCheckpoint],
                    b: &[RotationCheckpoint],
                    refunds: (u8, u8),
                    draws_before_clue: bool,
                    clue_over_play: bool| {
            a.iter().all(|a| {
                b.iter().all(|b| {
                    let a = funded(a.value, refunds.0);
                    let b = funded(b.value, refunds.1);
                    a.productive_preference(b)
                        && (!draws_before_clue || a.preserves_clarification_funding(b))
                        && !(clue_over_play && a.leads_only_in_timing(b))
                })
            })
        };
        let reason = EndpointComparison::prefer(
            ComparisonReason::FundedProgress,
            || {
                wins(
                    &left_values,
                    &right_values,
                    refunds,
                    left.draws_card && matches!(right.action, Action::Clue { .. }),
                    matches!(left.action, Action::Clue { .. })
                        && matches!(right.action, Action::Play(_)),
                )
            },
            || {
                wins(
                    &right_values,
                    &left_values,
                    (refunds.1, refunds.0),
                    right.draws_card && matches!(left.action, Action::Clue { .. }),
                    matches!(right.action, Action::Clue { .. })
                        && matches!(left.action, Action::Play(_)),
                )
            },
        );
        if let Some(reason) = reason {
            retain_comparison_basis(
                basis,
                ComparisonStage::FundedProgress,
                usize::from(horizon),
                || left_values,
                || right_values,
            );
            if let Some(basis) = basis {
                basis.scheduled_refunds = Some(refunds);
            }
            return Some(reason);
        }
        if let Some((a_cost, b_cost)) = left
            .projection
            .clue_cost_at(horizon)
            .zip(right.projection.clue_cost_at(horizon))
        {
            let efficient = |a: &[RotationCheckpoint], b: &[RotationCheckpoint]| {
                a.iter().all(|a| {
                    b.iter().all(|b| {
                        a.value.score == b.value.score
                            && a.value.committed_future_plays == b.value.committed_future_plays
                            && a.value.preserves_funded_progress(b.value)
                            // Clue tokens saved by leaving a needed,
                            // single-copy card on a chop are not efficiency
                            // (user ruling, p4v0s3 #7: the Chop Move that
                            // saves green 4 permanently is better).
                            && a.value.exposed_bottom_deck_chops
                                <= b.value.exposed_bottom_deck_chops
                    })
                })
            };
            // Include outstanding critical Saves in the clue bill. Deferring
            // a funded Save is not losing protection, but neither is it free
            // efficiency: compare completed plus still-required work.
            let costs = |values: &[RotationCheckpoint], bounds: (u8, u8)| {
                (
                    bounds.0.saturating_add(
                        values
                            .iter()
                            .map(|v| v.value.exposed_critical_chops)
                            .min()
                            .unwrap_or(0),
                    ),
                    bounds.1.saturating_add(
                        values
                            .iter()
                            .map(|v| v.value.exposed_critical_chops)
                            .max()
                            .unwrap_or(0),
                    ),
                )
            };
            let (a_cost, b_cost) = (costs(&left_values, a_cost), costs(&right_values, b_cost));
            let preference = EndpointComparison::prefer(
                ComparisonReason::ClueEfficiency,
                || a_cost.1 < b_cost.0 && efficient(&left_values, &right_values),
                || b_cost.1 < a_cost.0 && efficient(&right_values, &left_values),
            );
            if let Some(preference) = preference {
                retain_comparison_basis(
                    basis,
                    ComparisonStage::ClueEfficiency,
                    usize::from(horizon),
                    || left_values,
                    || right_values,
                );
                if let Some(basis) = basis {
                    basis.clue_cost_bounds = Some((a_cost, b_cost));
                }
                return Some(preference);
            }
            // A later equal score must not erase an earlier lead. Require
            // no score deficit at ANY shared checkpoint, strictly earlier
            // progress somewhere, and no extra completed/pending clue cost.
            let timing = |a: &PlannerActionEvaluation,
                          a_values: &[RotationCheckpoint],
                          b: &PlannerActionEvaluation,
                          b_values: &[RotationCheckpoint]| {
                // Earlier points are a scheduling preference, not permission
                // to replace an endpoint's ready successors with blocked work.
                // Only additional secured cards may account for additional
                // blocked cards (p4v0s1 #24 Chop Move Ignition branch).
                if !a_values.iter().all(|a| {
                    b_values.iter().all(|b| {
                        a.value
                            .blocked_clued_cards
                            .saturating_sub(b.value.blocked_clued_cards)
                            <= a.value
                                .secured_future_plays
                                .saturating_sub(b.value.secured_future_plays)
                            && a.value.visible_successors >= b.value.visible_successors
                            && (a.value.secured_future_plays != b.value.secured_future_plays
                                || a.value
                                    .secured_card_quality
                                    .no_worse_than(b.value.secured_card_quality))
                    })
                }) {
                    return false;
                }
                let mut ahead = false;
                for turn in 1..=horizon {
                    let a = a.projection.checkpoints_at(turn);
                    let b = b.projection.checkpoints_at(turn);
                    if a.is_empty() || b.is_empty() {
                        return false;
                    }
                    let minimum = a.iter().map(|v| v.value.score).min().unwrap();
                    let maximum = b.iter().map(|v| v.value.score).max().unwrap();
                    if minimum < maximum {
                        return false;
                    }
                    ahead |= minimum > maximum;
                }
                ahead
            };
            let preference = EndpointComparison::prefer(
                ComparisonReason::ProgressTiming,
                || {
                    a_cost.1 <= b_cost.0
                        && efficient(&left_values, &right_values)
                        && timing(left, &left_values, right, &right_values)
                },
                || {
                    b_cost.1 <= a_cost.0
                        && efficient(&right_values, &left_values)
                        && timing(right, &right_values, left, &left_values)
                },
            );
            if let Some(preference) = preference {
                retain_comparison_basis(
                    basis,
                    ComparisonStage::ProgressTiming,
                    usize::from(horizon),
                    || left_values,
                    || right_values,
                );
                if let Some(basis) = basis {
                    basis.clue_cost_bounds = Some((a_cost, b_cost));
                }
                return Some(preference);
            }
        }
    }
    None
}

#[allow(clippy::too_many_lines)]
fn compare_endpoint_evidence(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
    basis: &mut Option<ComparisonBasis>,
) -> EndpointComparison {
    if let (Some(left_actions), Some(right_actions)) = (
        perfect_finish_actions(&left.projection),
        perfect_finish_actions(&right.projection),
    ) {
        // A won game has no remaining clue demand, so leftover tokens cannot
        // distinguish two certain perfect finishes. The sooner finish is
        // better (user review of p4v0s2 #40, 2026-12-10).
        return EndpointComparison::from_ordering(
            right_actions.cmp(&left_actions),
            ComparisonReason::PerfectFinish,
        )
        .unwrap_or(EndpointComparison::Equivalent);
    }
    if let Some(preference) = EndpointComparison::from_ordering(
        has_unconditional_perfect_finish(left).cmp(&has_unconditional_perfect_finish(right)),
        ComparisonReason::PerfectFinish,
    )
    .or_else(|| {
        EndpointComparison::from_ordering(
            compare_save_histories(&left.projection, &right.projection).reverse(),
            ComparisonReason::SavePrinciple,
        )
    }) {
        return preference;
    }
    if left.preference.policy_tier() != right.preference.policy_tier()
        || left.preference.advances_terminal_plan() != right.preference.advances_terminal_plan()
        || left.symbolic_line.strikes != right.symbolic_line.strikes
        || left.projection.maximum_strikes() != right.projection.maximum_strikes()
    {
        return EndpointComparison::Incomparable;
    }
    if let Some(preference) = EndpointComparison::from_ordering(
        compare_bottom_deck_risks(left, right).reverse(),
        ComparisonReason::BottomDeckRisk,
    ) {
        return preference;
    }
    if let Some(preference) = compare_priority_refund_timing(left, right, basis) {
        return preference;
    }
    // Globally known transferred cards follow ordinary Priority, not urgent
    // blind-play priority. Preserve the convention's scheduled order rather
    // than letting endpoint resources silently reverse it.
    // https://hanabi.github.io/level-25/#3-playing-globally-known-cards
    if let Some(preference) = EndpointComparison::from_ordering(
        left.preference.compare_play_order(right.preference),
        ComparisonReason::ConventionPlayOrder,
    ) {
        return preference;
    }
    if let Some(comparison) = compare_at_common_horizon(left, right, basis) {
        return comparison;
    }
    // Positional-access development schedules a held play versus spending
    // the turn on a clue. Clue-versus-clue comparisons below additionally
    // require strictly more realized points: speculative access alone must
    // not replace a 2-for-1 clue with a speculative 1-for-1.
    let schedules_play_and_clue = matches!(
        (left.action, right.action),
        (Action::Play(_), Action::Clue { .. }) | (Action::Clue { .. }, Action::Play(_))
    );
    let compares_clues = matches!(
        (left.action, right.action),
        (Action::Clue { .. }, Action::Clue { .. })
    );
    if let Some((a, b)) = left
        .symbolic_line
        .first_rotation
        .zip(right.symbolic_line.first_rotation)
        && schedules_play_and_clue
        && a.actions == b.actions
    {
        let prefer_left = a
            .value
            .development_preference(b.value, a.discards, b.discards);
        let prefer_right = b
            .value
            .development_preference(a.value, b.discards, a.discards);
        if let Some(preference) = EndpointComparison::prefer(
            ComparisonReason::RotationDevelopment,
            || prefer_left && !prefer_right,
            || prefer_right && !prefer_left,
        ) {
            retain_comparison_basis(
                basis,
                ComparisonStage::FirstRotation,
                usize::from(a.actions),
                || vec![a],
                || vec![b],
            );
            return preference;
        }
    }
    if left.symbolic_line.actions != right.symbolic_line.actions
        || left.projection.has_branches()
        || right.projection.has_branches()
    {
        // Compare at the latest shared elapsed turn, retaining both tails.
        // A later observed strike is checked above and cannot be trimmed away.
        let horizon = left
            .projection
            .common_horizon()
            .min(right.projection.common_horizon());
        let left_values = left.projection.checkpoints_at(horizon);
        let right_values = right.projection.checkpoints_at(horizon);
        if !left_values.is_empty() && !right_values.is_empty() {
            retain_comparison_basis(
                basis,
                ComparisonStage::SharedHorizon,
                usize::from(horizon),
                || left_values.clone(),
                || right_values.clone(),
            );
            // Compare world by world: a branch that assumes a hidden card is
            // red 4 is weighed only against the other line's branches where
            // that card can also be red 4, never against a different deal.
            let left_worlds = left.projection.world_checkpoints_at(horizon);
            let right_worlds = right.projection.world_checkpoints_at(horizon);
            let mut pairs = Vec::new();
            for (left_world, a) in &left_worlds {
                for (right_world, b) in &right_worlds {
                    if crate::h_group::worlds_agree(left_world, right_world) {
                        pairs.push((a.value, b.value));
                    }
                }
            }
            if pairs.is_empty() {
                pairs = left_values
                    .iter()
                    .flat_map(|a| right_values.iter().map(|b| (a.value, b.value)))
                    .collect();
            }
            let every_pair =
                |predicate: fn(ProjectedPositionValue, ProjectedPositionValue) -> bool| {
                    pairs.iter().all(|(a, b)| predicate(*a, *b))
                };
            // Clue-versus-clue development requires strictly more *realized*
            // points in every branch, not speculative access or a longer queue.
            if let Some(preference) = EndpointComparison::prefer(
                ComparisonReason::RotationDevelopment,
                || {
                    (schedules_play_and_clue
                        || (compares_clues && every_pair(|a, b| a.score > b.score)))
                        && every_pair(ProjectedPositionValue::developed_points_preference)
                },
                || {
                    (schedules_play_and_clue
                        || (compares_clues && every_pair(|a, b| b.score > a.score)))
                        && every_pair(|a, b| b.developed_points_preference(a))
                },
            )
            .or_else(|| {
                EndpointComparison::prefer(
                    ComparisonReason::EndpointResources,
                    || every_pair(ProjectedPositionValue::dominates),
                    || every_pair(|a, b| b.dominates(a)),
                )
            }) {
                return preference;
            }
        }
    }
    if left.symbolic_line.actions != right.symbolic_line.actions
        || left.symbolic_line.stop_reason != right.symbolic_line.stop_reason
    {
        *basis = None;
        return EndpointComparison::Incomparable;
    }
    let Some((mut a, mut b)) = left
        .symbolic_line
        .position_value
        .zip(right.symbolic_line.position_value)
    else {
        return EndpointComparison::Incomparable;
    };
    if let Some((left_rotation, right_rotation)) = left
        .symbolic_line
        .first_rotation
        .zip(right.symbolic_line.first_rotation)
        && left_rotation.actions == right_rotation.actions
        && a.score == b.score
        && let Some((left_reserve, right_reserve)) = a
            .funded_completion_reserve(left_rotation.actions)
            .zip(b.funded_completion_reserve(right_rotation.actions))
    {
        let reserve = left_reserve.max(right_reserve);
        if a.clues >= reserve && b.clues >= reserve {
            a.clues = reserve;
            b.clues = reserve;
        }
    }
    retain_comparison_basis(
        basis,
        ComparisonStage::NormalizedEndpoints,
        usize::from(left.symbolic_line.actions),
        || {
            vec![RotationCheckpoint {
                actions: left.symbolic_line.actions,
                discards: left.symbolic_line.discards,
                value: a,
            }]
        },
        || {
            vec![RotationCheckpoint {
                actions: right.symbolic_line.actions,
                discards: right.symbolic_line.discards,
                value: b,
            }]
        },
    );
    // Reviewed p4v0s1 turn 19: two 2-for-1s beat a 2-for-1 plus a
    // 1-for-1 at equal realized points and clue cost. Previously secured
    // connectors becoming ready are tempo, not additional cards obtained.
    let horizon = left.symbolic_line.actions;
    if compares_clues
        && !left.projection.has_branches()
        && !right.projection.has_branches()
        && let Some((left_cost, right_cost)) = left
            .projection
            .clue_cost_at(horizon)
            .zip(right.projection.clue_cost_at(horizon))
        && let Some(preference) = EndpointComparison::prefer(
            ComparisonReason::ClueEfficiency,
            || left_cost.1 <= right_cost.0 && a.clue_efficiency_preference(b),
            || right_cost.1 <= left_cost.0 && b.clue_efficiency_preference(a),
        )
    {
        if let Some(basis) = basis {
            basis.clue_cost_bounds = Some((left_cost, right_cost));
        }
        return preference;
    }
    if let Some(preference) = EndpointComparison::prefer(
        ComparisonReason::ProtectedDevelopment,
        || a.protection_development_preference(b),
        || b.protection_development_preference(a),
    )
    .or_else(|| {
        EndpointComparison::prefer(
            ComparisonReason::RotationDevelopment,
            || compares_clues && a.score > b.score && a.developed_points_preference(b),
            || compares_clues && b.score > a.score && b.developed_points_preference(a),
        )
    })
    .or_else(|| {
        a.conditional_continuation_preference(b)
            .and_then(|prefers_left| {
                EndpointComparison::prefer(
                    ComparisonReason::ConditionalOpportunity,
                    || prefers_left,
                    || true,
                )
            })
    })
    .or_else(|| {
        EndpointComparison::prefer(
            ComparisonReason::EndpointResources,
            || a.dominates(b),
            || b.dominates(a),
        )
    })
    .or_else(|| {
        (left.preference == right.preference
            && a.without_speculative_finesse() == b.without_speculative_finesse())
        .then(|| {
            EndpointComparison::from_ordering(
                a.finesse_opportunities.cmp(&b.finesse_opportunities),
                ComparisonReason::SpeculativeFinesse,
            )
        })
        .flatten()
    }) {
        return preference;
    }
    if a == b {
        EndpointComparison::Equivalent
    } else {
        EndpointComparison::Incomparable
    }
}

fn compare_identified_losses(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
    horizon: usize,
) -> Ordering {
    // A possible loss at an unknown future discard is not the same evidence
    // as discarding an identified needed card. When total risk counts tie,
    // retain this distinction instead of letting speculative risk erase
    // demonstrated protection. Do not credit merely delaying a known loss
    // beyond the shared horizon, a required sacrifice, or a root discard.
    // Reviewed example: p4v0s1 turn 14, green protects Donald's p4 while red
    // discards it. This does not assume favorable future draws or claim that
    // the protected line is risk-free forever.
    let known_prefix = |candidate: &PlannerActionEvaluation| {
        candidate
            .projection
            .steps
            .iter()
            .take(horizon)
            .filter(|step| step.consequences.bottom_deck_risk.is_some())
            .count()
    };
    let known = known_prefix(left).cmp(&known_prefix(right));
    let preserves_protection = |candidate: &PlannerActionEvaluation| {
        !candidate.projection.steps.is_empty()
            && candidate
                .projection
                .unresolved_discard
                .is_some_and(|discard| discard.bottom_deck_risk && !discard.required_protection)
            && candidate.symbolic_line.position_value.is_some_and(|value| {
                value.exposed_chop_quality == crate::SecuredCardQuality::default()
            })
    };
    if known != Ordering::Equal
        && known
            == left
                .projection
                .maximum_bottom_deck_risks()
                .cmp(&right.projection.maximum_bottom_deck_risks())
        && match known {
            Ordering::Less => preserves_protection(left),
            Ordering::Greater => preserves_protection(right),
            Ordering::Equal => false,
        }
    {
        known
    } else {
        Ordering::Equal
    }
}

/// Bottom-deck-risk discards in `risky` that `safe` has not avoided.
///
/// A discard a player chose with a clue token in hand is no loss against a
/// line that stops with the same card unprotected on its chop and no token
/// left: that line is where the first one stood before choosing (p4v0s2 #6:
/// Alice discards yellow 4 with a clue available; the other line ends with
/// it on her chop and 0 clue tokens). A discard forced by an empty clue bank
/// stays a difference (p4v0s1 #14, Donald's purple 4).
fn chosen_and_only_postponed(
    risky: &PlannerActionEvaluation,
    safe: &PlannerActionEvaluation,
    horizon: usize,
) -> usize {
    let pending = safe
        .symbolic_line
        .position_value
        .filter(|value| value.clues == 0)
        .map_or_else(ExposedChopCards::default, |value| {
            value.exposed_bottom_deck_chop_cards
        });
    let Some(end_tokens) = risky.symbolic_line.position_value.map(|value| value.clues) else {
        return 0;
    };
    let steps = &risky.projection.steps;
    steps
        .iter()
        .enumerate()
        .take(horizon)
        .filter(|(index, step)| {
            let Action::Discard(card) = step.projected.action else {
                return false;
            };
            let later = steps[*index..].iter().fold(0_i32, |net, later| {
                net + i32::from(later.consequences.clues_gained)
                    - i32::from(later.consequences.clues_spent)
            });
            step.consequences.bottom_deck_risk.is_some()
                && pending.contains(card)
                && i32::from(end_tokens) - later >= 1
        })
        .count()
}

fn compare_bottom_deck_risks(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
) -> Ordering {
    fn assessed_tail(evidence: &crate::ProjectionEvidence, immediate_discard_risk: bool) -> usize {
        let local = evidence
            .unresolved_discard
            .filter(|discard| {
                discard.required_protection
                    || evidence.steps.is_empty()
                    || (discard.strategically_selected
                        && (!immediate_discard_risk || evidence.resources.tokens == 0))
            })
            .and_then(|_| evidence.forecast_discard_risk())
            .unwrap_or(0);
        evidence
            .branches()
            .map(|branch| assessed_tail(branch, immediate_discard_risk))
            .max()
            .unwrap_or(0)
            .max(local)
    }
    let horizon = left
        .projection
        .risk_horizon()
        .min(right.projection.risk_horizon())
        .max(1);
    // Optional unknown discards at different forecast frontiers are not
    // like-for-like decisions. One line may still clue instead; reaching
    // uncertainty sooner does not demonstrate an avoidable card loss.
    // Immediate root risk and convention-required discards remain relevant.
    let aligned_risk_frontiers = left.projection.risk_horizon() == right.projection.risk_horizon();
    let left_prefix = left
        .projection
        .comparable_bottom_deck_risks_at(horizon, aligned_risk_frontiers);
    let right_prefix = right
        .projection
        .comparable_bottom_deck_risks_at(horizon, aligned_risk_frontiers);
    let prefix = left_prefix.cmp(&right_prefix);
    if prefix == Ordering::Equal {
        let identified = compare_identified_losses(left, right, horizon);
        if identified != Ordering::Equal {
            return identified;
        }
    }
    // A worsened chop remains a liability when a short projection stops
    // before discarding it. It cannot prove risk avoidance, but also must
    // not be counted as an executed loss.
    let unresolved_exposure = |candidate: &PlannerActionEvaluation| {
        candidate.projection.forecast_discard_risk().is_none()
            || candidate.symbolic_line.position_value.is_some_and(|value| {
                value.exposed_chop_quality != crate::SecuredCardQuality::default()
            })
    };
    if (prefix == Ordering::Less && unresolved_exposure(left))
        || (prefix == Ordering::Greater && unresolved_exposure(right))
    {
        return Ordering::Equal;
    }
    if (prefix == Ordering::Less
        && chosen_and_only_postponed(right, left, horizon) >= right_prefix - left_prefix)
        || (prefix == Ordering::Greater
            && chosen_and_only_postponed(left, right, horizon) >= left_prefix - right_prefix)
    {
        return Ordering::Equal;
    }
    // A shared prefix prevents penalizing a longer forecast merely for seeing
    // farther. But it must not certify avoidance when the allegedly safer line
    // already predicts the same committed loss just beyond that cutoff.
    // Choosing an action in a bounded future forecast is not a commitment
    // by that player. When comparing a discard that takes risk NOW against
    // a reversible future choice, a still-available clue matters. Do not use
    // that future choice to cancel the immediate risk. When neither root
    // action takes that risk yet, retain the ordinary like-for-like forecast
    // comparison: simply postponing a forecast is not evidence of avoidance.
    // Preserve actual modeled losses and required protection discards, and
    // keep a selected discard when there is no token to spend instead.
    // Keep unresolved discard risk already inside the prefix: it is risk, not
    // a recorded known-card loss, so the full known-loss counter omits it.
    let immediate_discard_risk = [left, right].iter().any(|candidate| {
        matches!(candidate.action, Action::Discard(_))
            && candidate.projection.bottom_deck_risks_at(1) > 0
    });
    let complete = left
        .projection
        .maximum_bottom_deck_risks()
        .max(assessed_tail(&left.projection, immediate_discard_risk))
        .max(left_prefix)
        .cmp(
            &right
                .projection
                .maximum_bottom_deck_risks()
                .max(assessed_tail(&right.projection, immediate_discard_risk))
                .max(right_prefix),
        );
    if prefix == complete {
        prefix
    } else {
        Ordering::Equal
    }
}

fn compare_save_histories(left: &ProjectionEvidence, right: &ProjectionEvidence) -> Ordering {
    let left_horizon = usize::from(left.common_horizon()).max(1);
    let right_horizon = usize::from(right.common_horizon()).max(1);
    let risk = |line: &ProjectionEvidence, horizon| {
        (
            line.critical_losses_at(horizon),
            line.save_violations_at(horizon),
        )
    };
    let shared = left_horizon.min(right_horizon);
    let prefix = risk(left, shared).cmp(&risk(right, shared));
    if prefix != Ordering::Equal {
        return prefix;
    }
    // An unfinished sibling must not erase a witnessed conditional loss.
    // The competing line must be complete through that loss's time: a shorter
    // unknown forecast still cannot certify that it avoids a longer one's loss.
    let prefer_left = risk(left, left_horizon) < risk(right, left_horizon);
    let prefer_right = risk(right, right_horizon) < risk(left, right_horizon);
    match (prefer_left, prefer_right) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => Ordering::Equal,
    }
}

/// Prefer taking a certain play when the next teammate can spend their turn
/// on a funded clue with a demonstrated scoring response. This is only a
/// scheduling fallback: endpoint evidence, safety, and urgent policy tiers
/// still take precedence. An unknown or merely promised response earns nothing.
fn has_productive_teammate_handoff(candidate: &PlannerActionEvaluation) -> bool {
    if !matches!(candidate.action, Action::Play(_)) {
        return false;
    }
    let [play, clue, response, ..] = candidate.projection.steps.as_slice() else {
        return false;
    };
    // A settled convention identity is sufficient too: literal clue facts
    // alone need not identify a perfectly readable Play Clue's card.
    (candidate.certainly_playable
        || play
            .interpreted_identities
            .is_some_and(|identities| identities.len() == 1))
        && play.projected.action == candidate.action
        && play.consequences.score_gain == 1
        && clue.projected.actor != play.projected.actor
        && matches!(clue.projected.action, Action::Clue { .. })
        && clue.turn == play.turn + 1
        && response.turn == clue.turn + 1
        && response.projected.actor != play.projected.actor
        && matches!(response.projected.action, Action::Play(_))
        && response.consequences.score_gain == 1
        && [play, clue, response].iter().all(|step| {
            step.consequences.strikes == 0
                && step.consequences.bottom_deck_risk.is_none()
                && step.consequences.save_principle_violation.is_none()
        })
        && candidate
            .projection
            .resources
            .transitions
            .iter()
            .any(|transition| {
                transition.turn == clue.turn && transition.spent == 1 && transition.before >= 1
            })
}

/// Delegating a clue must not replace executable follow-up plays with merely
/// touched cards. Compare the immediate three-action handoff, before subsequent
/// scheduling diverges, and require no greater clue expenditure. Include realized
/// points so playing early cannot look like losing a commitment.
fn handoff_loses_committed_progress(
    play: &PlannerActionEvaluation,
    clue: &PlannerActionEvaluation,
) -> bool {
    let available = play
        .projection
        .common_horizon()
        .min(clue.projection.common_horizon());
    // has_productive_teammate_handoff recognizes play -> clue -> response.
    let horizon = 3;
    if available < horizon {
        return false;
    }
    let Some((play_cost, clue_cost)) = play
        .projection
        .clue_cost_at(horizon)
        .zip(clue.projection.clue_cost_at(horizon))
    else {
        return false;
    };
    let plays = play.projection.checkpoints_at(horizon);
    let clues = clue.projection.checkpoints_at(horizon);
    clue_cost.1 <= play_cost.0
        && !plays.is_empty()
        && !clues.is_empty()
        && clues.iter().all(|clue| {
            plays.iter().all(|play| {
                clue.value.committed_future_plays > play.value.committed_future_plays
                    && clue
                        .value
                        .score
                        .saturating_add(clue.value.committed_future_plays)
                        > play
                            .value
                            .score
                            .saturating_add(play.value.committed_future_plays)
            })
        })
}

fn compare_teammate_handoff(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
) -> Ordering {
    match (left.action, right.action) {
        (Action::Play(_), Action::Clue { .. })
            if has_productive_teammate_handoff(left)
                && !handoff_loses_committed_progress(left, right) =>
        {
            Ordering::Greater
        }
        (Action::Clue { .. }, Action::Play(_))
            if has_productive_teammate_handoff(right)
                && !handoff_loses_committed_progress(right, left) =>
        {
            Ordering::Less
        }
        _ => Ordering::Equal,
    }
}

/// Among lines nothing else separates, a clue that Chop Moves a bottom-deck
/// risk beats a line that leaves more needed, single-copy cards on a chop
/// (user ruling, p4v0s3 #7, 2026-12-13: "saving green 4 permanently with the
/// TCCM is better"; "cathy should be trying to find lines that minimizes BDR,
/// where lines are incomparable in other ways"). Exposure is compared after
/// the same number of actions, so a forecast that stops early is not
/// rewarded, and only a line whose own clue protects such a card can win:
/// chops exposed in passing during a long forecast decide nothing.
fn compare_exposed_bottom_deck_chops(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
) -> Ordering {
    let exposure = left.projection.checkpoints.iter().rev().find_map(|a| {
        right
            .projection
            .checkpoints
            .iter()
            .find(|b| b.actions == a.actions)
            .map(|b| {
                b.value
                    .exposed_bottom_deck_chops
                    .cmp(&a.value.exposed_bottom_deck_chops)
            })
    });
    // The Chop Move must not come at the price of a critical card: right
    // after it, no more critical chops may be exposed than after the other
    // action (a Save of a 5 on chop still comes first).
    let critical_after = |line: &PlannerActionEvaluation| {
        line.projection
            .checkpoints
            .iter()
            .find(|checkpoint| checkpoint.actions == 1)
            .map(|checkpoint| checkpoint.value.exposed_critical_chops)
    };
    // The ruling compared two clues. A known play still comes first and
    // leaves the Chop Move to a later turn (user rulings, p4v0s1 #18 and
    // p4v0s2 #8; p4v0s3 #18: Bob plays purple 2 and gives the green Tempo
    // Clue Chop Move to Cathy a round later).
    let safe = |winner: &PlannerActionEvaluation, loser: &PlannerActionEvaluation| {
        winner.chop_moves_bottom_deck_risk
            && !matches!(loser.action, Action::Play(_))
            && critical_after(winner)
                .zip(critical_after(loser))
                .is_some_and(|(winner, loser)| winner <= loser)
    };
    match exposure {
        Some(Ordering::Greater) if safe(left, right) => Ordering::Greater,
        Some(Ordering::Less) if safe(right, left) => Ordering::Less,
        _ => Ordering::Equal,
    }
}

#[allow(clippy::too_many_lines)]
fn symbolic_fallback_comparison(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
    preferred: Option<Action>,
) -> (Ordering, ComparisonReason) {
    // A line that stopped before projecting anything shows the current
    // board, not a future: an unfinished forecast is not evidence that the
    // action is good, so position values are compared only between lines
    // that each projected at least one action.
    let resources = left
        .symbolic_line
        .position_value
        .zip(right.symbolic_line.position_value)
        .filter(|_| left.symbolic_line.actions > 0 && right.symbolic_line.actions > 0);
    let dimensions = [
        (
            compare_save_histories(&right.projection, &left.projection),
            ComparisonReason::SavePrinciple,
        ),
        (
            left.preference
                .policy_tier()
                .cmp(&right.preference.policy_tier()),
            ComparisonReason::PolicyTier,
        ),
        (
            right
                .projection
                .maximum_strikes()
                .cmp(&left.projection.maximum_strikes()),
            ComparisonReason::ConditionalStrikes,
        ),
        (
            right.symbolic_line.strikes.cmp(&left.symbolic_line.strikes),
            ComparisonReason::KnownStrikes,
        ),
        (
            compare_bottom_deck_risks(left, right).reverse(),
            ComparisonReason::BottomDeckRisk,
        ),
        (
            left.preference
                .advances_terminal_plan()
                .cmp(&right.preference.advances_terminal_plan()),
            ComparisonReason::TerminalProgress,
        ),
        (
            left.preference.compare_play_order(right.preference),
            ComparisonReason::ConventionPlayOrder,
        ),
        (
            resources.map_or(Ordering::Equal, |(a, b)| compare_save_pressure(a, b)),
            ComparisonReason::SavePressure,
        ),
        (
            resources.map_or(Ordering::Equal, |(a, b)| {
                b.foregone_touch_opportunities
                    .cmp(&a.foregone_touch_opportunities)
            }),
            ComparisonReason::WaitingOpportunity,
        ),
        (
            // A checked discard frontier provides a local risk assessment;
            // an unfinished clue/play is not evidence of zero future losses.
            match (
                left.projection.forecast_discard_risk(),
                right.projection.forecast_discard_risk(),
            ) {
                // These totals cover the whole forecast, unlike the shared-
                // horizon comparison above. Comparing different durations
                // rewards stopping early at an unknown card. Keep full-tail
                // diagnostics without using them to bypass that cutoff.
                (Some(a), Some(b))
                    if left.projection.risk_horizon() == right.projection.risk_horizon() =>
                {
                    b.cmp(&a)
                }
                _ => Ordering::Equal,
            },
            ComparisonReason::ForecastBottomDeckRisk,
        ),
        (
            compare_teammate_handoff(left, right),
            ComparisonReason::TeammateClueHandoff,
        ),
        (
            compare_exposed_bottom_deck_chops(left, right),
            ComparisonReason::ExposedBottomDeckChops,
        ),
        (
            left.preference
                .within_category()
                .cmp(&right.preference.within_category()),
            ComparisonReason::ConventionPreference,
        ),
        (
            (preferred == Some(left.action)).cmp(&(preferred == Some(right.action))),
            ComparisonReason::PreferredAction,
        ),
        (
            left.symbolic_line.compare(right.symbolic_line),
            ComparisonReason::LineProgress,
        ),
        (
            left.certainly_playable.cmp(&right.certainly_playable),
            ComparisonReason::PlayCertainty,
        ),
        (
            left.certainly_useless.cmp(&right.certainly_useless),
            ComparisonReason::TrashCertainty,
        ),
        (
            left.critical_touched.cmp(&right.critical_touched),
            ComparisonReason::CriticalTouch,
        ),
        (
            left.oldest_card_touched.cmp(&right.oldest_card_touched),
            ComparisonReason::OldestTouch,
        ),
        (
            left.immediately_playable_touched
                .cmp(&right.immediately_playable_touched),
            ComparisonReason::PlayableTouch,
        ),
        (
            left.newly_touched.cmp(&right.newly_touched),
            ComparisonReason::NewTouch,
        ),
        (
            stable_action_key(right.action).cmp(&stable_action_key(left.action)),
            ComparisonReason::StableOrder,
        ),
    ];
    dimensions
        .into_iter()
        .find(|(order, _)| *order != Ordering::Equal)
        .unwrap_or((Ordering::Equal, ComparisonReason::StableOrder))
}

fn compare_save_pressure(a: ProjectedPositionValue, b: ProjectedPositionValue) -> Ordering {
    let preference = b.save_pressure.cmp(&a.save_pressure);
    // Pressure measures possible follow-up Saves. Avoiding that prospective
    // cost by leaving more *current critical chops* exposed is not an
    // improvement. Incomparable positions must use the remaining evidence.
    // Reproduced in p4v0s1 turn 23's rank-2 projection, at projected turn 34.
    // https://hanabi.github.io/beginner/save-principle/
    match preference {
        Ordering::Greater if a.exposed_critical_chops > b.exposed_critical_chops => Ordering::Equal,
        Ordering::Less if b.exposed_critical_chops > a.exposed_critical_chops => Ordering::Equal,
        _ => preference,
    }
}

fn stable_action_key(action: Action) -> (u8, usize, usize) {
    match action {
        Action::Play(card) => (0, card.index(), 0),
        Action::Discard(card) => (1, card.index(), 0),
        Action::Clue {
            target,
            clue: Clue::Suit(suit),
        } => (2, target.index(), suit.index()),
        Action::Clue {
            target,
            clue: Clue::Rank(rank),
        } => (3, target.index(), rank.index()),
    }
}

fn best_exact_index(
    evaluations: &[PlannerActionEvaluation],
    objective: PlanningObjective,
    preferred: Option<Action>,
) -> Option<usize> {
    evaluations
        .iter()
        .enumerate()
        .max_by(|(left_index, left), (right_index, right)| {
            let exact = left
                .exact
                .expect("exact selection follows a complete root solve")
                .compare(
                    right
                        .exact
                        .expect("exact selection follows a complete root solve"),
                    objective,
                );
            exact
                .then_with(|| {
                    left.preference
                        .policy_tier()
                        .cmp(&right.preference.policy_tier())
                })
                .then_with(|| left.preference.cmp(&right.preference))
                .then_with(|| {
                    (preferred == Some(left.action)).cmp(&(preferred == Some(right.action)))
                })
                .then_with(|| right_index.cmp(left_index))
        })
        .map(|(index, _)| index)
}

type ExactRootValues = (Vec<Option<ExactActionValue>>, Option<usize>);

fn evaluate_exact_root(
    worlds: &[FullState],
    convention: SupportedConvention,
    objective: PlanningObjective,
    candidates: &[PlannerActionEvaluation],
    preferred: Option<Action>,
    budget: &mut ExactBudget,
) -> Result<ExactRootValues, ExactAbort> {
    let mut values = vec![None; candidates.len()];
    let upper = exact_value_upper_bound(worlds);
    let mut ordered = candidates.iter().enumerate().collect::<Vec<_>>();
    ordered.sort_by_key(|(index, candidate)| {
        (
            core::cmp::Reverse(candidate.preference.policy_tier()),
            core::cmp::Reverse(candidate.preference),
            core::cmp::Reverse(preferred == Some(candidate.action)),
            *index,
        )
    });
    // Exact branches repeatedly converge on the same public observation.
    // Convention interpretation is a pure function of that observation, so
    // compile it once for the whole solve instead of replaying H-Group history
    // independently in every identity world and branch.
    let mut analysis_cache = ConventionAnalysisCache::default();
    for (index, candidate) in ordered {
        budget.consume()?;
        let mut advanced = Vec::with_capacity(worlds.len());
        for world in worlds {
            let mut state = world.clone();
            state.apply(candidate.action).map_err(ExactAbort::Rule)?;
            advanced.push(state);
        }
        let value = solve_partitioned(
            advanced,
            convention,
            objective,
            budget,
            &mut analysis_cache,
            1,
        )?;
        values[index] = Some(value);
        if value.compare(upper, objective) == Ordering::Equal {
            return Ok((values, Some(index)));
        }
    }
    Ok((values, None))
}

fn solve_partitioned(
    worlds: Vec<FullState>,
    convention: SupportedConvention,
    objective: PlanningObjective,
    budget: &mut ExactBudget,
    analysis_cache: &mut ConventionAnalysisCache,
    depth: u16,
) -> Result<ExactActionValue, ExactAbort> {
    if depth > 512 {
        return Err(ExactAbort::DepthExceeded);
    }
    let mut terminal = ExactActionValue {
        worlds: 0,
        perfect_worlds: 0,
        score_sum: 0,
        strikeout_worlds: 0,
        score_ceiling_sum: 0,
    };
    let mut groups: Vec<(PlayerView, Vec<FullState>)> = Vec::new();
    let mut group_indices: HashMap<PlayerView, usize> = HashMap::new();
    for world in worlds {
        if world.is_terminal() {
            terminal.add(terminal_value(&world));
            continue;
        }
        let view = world
            .view_for(world.current_player())
            .ok_or(ExactAbort::InvalidCurrentPlayer)?;
        if let Some(index) = group_indices.get(&view).copied() {
            groups[index].1.push(world);
        } else {
            group_indices.insert(view.clone(), groups.len());
            groups.push((view, vec![world]));
        }
    }
    for (view, group) in groups {
        terminal.add(solve_observation_group(
            view,
            &group,
            convention,
            objective,
            budget,
            analysis_cache,
            depth,
        )?);
    }
    Ok(terminal)
}

fn solve_observation_group(
    view: PlayerView,
    worlds: &[FullState],
    convention: SupportedConvention,
    objective: PlanningObjective,
    budget: &mut ExactBudget,
    analysis_cache: &mut ConventionAnalysisCache,
    depth: u16,
) -> Result<ExactActionValue, ExactAbort> {
    if let Some(value) = equivalent_terminal_actions(&view, worlds, objective)? {
        return Ok(value);
    }
    budget.control.checkpoint().map_err(ExactAbort::Stopped)?;
    let analysis = analysis_cache.compile(view, convention)?;
    budget.control.checkpoint().map_err(ExactAbort::Stopped)?;
    let preferred = analysis.preferred_action;
    let candidates = planning_candidates(&analysis);
    if candidates.is_empty() {
        return Err(ExactAbort::NoCandidateActions);
    }

    // No continuation can recover a lost stack or score above its current
    // ceiling. Visit tie-break-preferred actions first, so reaching this bound
    // proves that remaining candidates cannot improve either value or ties.
    let upper_bound = exact_value_upper_bound(worlds);
    let mut ordered = candidates.iter().copied().enumerate().collect::<Vec<_>>();
    ordered.sort_by_key(|(index, candidate)| {
        (
            core::cmp::Reverse(candidate.preference),
            core::cmp::Reverse(preferred == Some(candidate.action)),
            *index,
        )
    });
    let mut best: Option<(ExactActionValue, crate::ActionPreference, bool, usize)> = None;
    for (index, candidate) in ordered {
        let action = candidate.action;
        budget.consume()?;
        let mut advanced = Vec::with_capacity(worlds.len());
        for world in worlds {
            let mut state = world.clone();
            state.apply(action).map_err(ExactAbort::Rule)?;
            advanced.push(state);
        }
        let value = solve_partitioned(
            advanced,
            convention,
            objective,
            budget,
            analysis_cache,
            depth + 1,
        )?;
        let priority = candidate.preference;
        let is_preferred = preferred == Some(action);
        let replace = best.as_ref().is_none_or(
            |(current, current_priority, current_preferred, current_index)| {
                value
                    .compare(*current, objective)
                    .then_with(|| priority.cmp(current_priority))
                    .then_with(|| is_preferred.cmp(current_preferred))
                    .then_with(|| current_index.cmp(&index))
                    == Ordering::Greater
            },
        );
        if replace {
            best = Some((value, priority, is_preferred, index));
        }
        if value.compare(upper_bound, objective) == Ordering::Equal {
            break;
        }
    }
    best.map(|(value, _, _, _)| value)
        .ok_or(ExactAbort::NoCandidateActions)
}

/// Avoid convention compilation only when every rules-legal action ends every
/// world with the same utility. Any convention-admissible subset must then have
/// that value too; this does not relax the root player's convention constraints.
fn equivalent_terminal_actions(
    view: &PlayerView,
    worlds: &[FullState],
    objective: PlanningObjective,
) -> Result<Option<ExactActionValue>, ExactAbort> {
    if view.final_turns_remaining != Some(1) {
        return Ok(None);
    }
    let mut common: Option<ExactActionValue> = None;
    for action in view.legal_actions() {
        let mut value = ExactActionValue {
            worlds: 0,
            perfect_worlds: 0,
            score_sum: 0,
            strikeout_worlds: 0,
            score_ceiling_sum: 0,
        };
        for world in worlds {
            let mut advanced = world.clone();
            advanced.apply(action).map_err(ExactAbort::Rule)?;
            if !advanced.is_terminal() {
                return Ok(None);
            }
            value.add(terminal_value(&advanced));
        }
        if common.is_some_and(|previous| value.compare(previous, objective) != Ordering::Equal) {
            return Ok(None);
        }
        common = Some(value);
    }
    Ok(common)
}

/// Optimistic final-round score with omniscient players and free passes.
/// Each remaining player acts at most once and there are no further draws.
/// This is only an upper bound: actual decisions still share observations
/// across worlds and must obey their convention constraints.
fn exact_value_upper_bound(worlds: &[FullState]) -> ExactActionValue {
    let mut bound = ExactActionValue {
        worlds: 0,
        perfect_worlds: 0,
        score_sum: 0,
        strikeout_worlds: 0,
        score_ceiling_sum: 0,
    };
    for world in worlds {
        let ceiling = u64::from(score_ceiling(world));
        let reachable = final_round_score_bound(world).map_or(ceiling, |value| ceiling.min(value));
        bound.worlds += 1;
        bound.perfect_worlds += u64::from(reachable == u64::from(MAX_SCORE));
        bound.score_sum += reachable;
        bound.score_ceiling_sum += ceiling;
    }
    bound
}

fn final_round_score_bound(world: &FullState) -> Option<u64> {
    let remaining = world.final_turns_remaining()?;
    let heights = world.stack_heights();
    Some(
        u64::from(world.score())
            + u64::from(final_round_max_plays(
                world,
                heights,
                world.current_player().index(),
                remaining,
            )),
    )
}

fn final_round_max_plays(world: &FullState, heights: [u8; 5], actor: usize, remaining: u8) -> u8 {
    if remaining == 0 {
        return 0;
    }
    let next = (actor + 1) % world.hands().len();
    let mut best = final_round_max_plays(world, heights, next, remaining - 1);
    for card in &world.hands()[actor] {
        let identity = world.card(*card).expect("world hand card");
        if identity.rank.number() == heights[identity.suit.index()] + 1 {
            let mut advanced = heights;
            advanced[identity.suit.index()] += 1;
            best = best.max(1 + final_round_max_plays(world, advanced, next, remaining - 1));
        }
    }
    best
}

/// Per-solve cache for the pure observer-relative convention compiler.
/// Keeping this local to one exact search avoids global mutable state while
/// allowing identity-world branches with the same observation to share the
/// expensive history reduction.
#[derive(Default)]
struct ConventionAnalysisCache {
    entries: HashMap<PlayerView, std::rc::Rc<ConventionAnalysis>>,
    #[cfg(test)]
    compilations: usize,
}

impl ConventionAnalysisCache {
    fn compile(
        &mut self,
        view: PlayerView,
        convention: SupportedConvention,
    ) -> Result<std::rc::Rc<ConventionAnalysis>, ExactAbort> {
        if let Some(cached) = self.entries.get(&view) {
            return Ok(cached.clone());
        }
        let deductions =
            LogicalDeductions::new(view.clone()).map_err(ExactAbort::InformationSet)?;
        let compiled = std::rc::Rc::new(convention.analyze(&deductions));
        self.entries.insert(view, compiled.clone());
        #[cfg(test)]
        {
            self.compilations += 1;
        }
        Ok(compiled)
    }
}

fn terminal_value(state: &FullState) -> ExactActionValue {
    let score = state
        .final_score()
        .expect("terminal states have an official score");
    ExactActionValue {
        worlds: 1,
        perfect_worlds: u64::from(score == MAX_SCORE),
        score_sum: u64::from(score),
        strikeout_worlds: u64::from(matches!(
            state.status(),
            GameStatus::Finished(hanabi_core::EndReason::TooManyStrikes)
        )),
        score_ceiling_sum: u64::from(score_ceiling(state)),
    }
}

struct ExactBudget<'a> {
    used: u64,
    limit: u64,
    control: &'a crate::AnalysisControl,
}

impl ExactBudget<'_> {
    fn consume(&mut self) -> Result<(), ExactAbort> {
        self.control.checkpoint().map_err(ExactAbort::Stopped)?;
        if self.used >= self.limit {
            return Err(ExactAbort::BudgetExceeded);
        }
        self.used += 1;
        Ok(())
    }
}

#[derive(Debug)]
enum ExactAbort {
    Stopped(crate::AnalysisStopped),
    BudgetExceeded,
    DepthExceeded,
    InvalidCurrentPlayer,
    NoCandidateActions,
    InformationSet(InformationSetError),
    Rule(RuleError),
}

/// Failure returned by deterministic planning.
#[derive(Debug, PartialEq)]
pub enum PlannerError {
    Stopped(crate::AnalysisStopped),
    ConventionBeliefConflict,
    NoCandidateActions,
    EnumerateWorlds(EnumerateWorldsError),
    InformationSet(InformationSetError),
    Rule(RuleError),
}

impl fmt::Display for PlannerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped(error) => error.fmt(formatter),
            Self::ConventionBeliefConflict => formatter.write_str(
                "convention identity constraints contradict the logical information set",
            ),
            Self::NoCandidateActions => formatter.write_str("position has no candidate actions"),
            Self::EnumerateWorlds(error) => write!(formatter, "cannot enumerate belief: {error}"),
            Self::InformationSet(error) => write!(formatter, "invalid observation: {error}"),
            Self::Rule(error) => write!(formatter, "planned action was illegal: {error}"),
        }
    }
}

impl std::error::Error for PlannerError {}

#[cfg(test)]
mod tests;
