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
            _ => ComparisonAuthority::Heuristic,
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
    analysis: &ConventionAnalysis,
    candidates: usize,
) -> ExactSearchStatus {
    if !count.is_exact() {
        ExactSearchStatus::WorldLimit
    } else if has_conditional_clues(analysis) {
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
    crate::budget::run(|| {
        let deductions = information_set.deductions();
        let _memo = crate::h_group::begin_analysis_replay_memo();
        crate::budget::checkpoint();
        let analysis = convention.analyze(deductions);
        plan_move_with_control(information_set, convention, &analysis, config, &control)
    })
    .map_err(|stop| PlannerError::Stopped(stop.reason()))?
}

#[cfg(test)]
pub(crate) fn plan_move_with_analysis(
    information_set: &InformationSet,
    convention: SupportedConvention,
    analysis: &ConventionAnalysis,
    config: PlannerConfig,
) -> Result<PlannerResult, PlannerError> {
    plan_move_with_control(
        information_set,
        convention,
        analysis,
        config,
        &crate::AnalysisControl::default(),
    )
}

pub(crate) fn plan_move_with_control(
    information_set: &InformationSet,
    convention: SupportedConvention,
    analysis: &ConventionAnalysis,
    config: PlannerConfig,
    control: &crate::AnalysisControl,
) -> Result<PlannerResult, PlannerError> {
    let _budget = crate::budget::Scope::enter(config.move_time_limit, control);
    let _memo = crate::h_group::begin_analysis_replay_memo();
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
    match crate::budget::run(|| {
        plan_move_inner(
            information_set,
            convention,
            analysis,
            config,
            control,
            &mut progress,
        )
    }) {
        Ok(result) => result,
        Err(crate::budget::Stop::MoveDeadline) => {
            #[cfg(test)]
            crate::budget::assert_explicit_test_limit(config.move_time_limit);
            progress.fallback(analysis.preferred_action, Some(information_set.view()))
        }
        Err(stop) => Err(PlannerError::Stopped(stop.reason())),
    }
}

struct PlanningProgress {
    evaluations: Vec<PlannerActionEvaluation>,
    count: Option<WorldCount>,
    exact_nodes: u64,
    exact_status: ExactSearchStatus,
}
impl PlanningProgress {
    fn fallback(
        mut self,
        preferred: Option<Action>,
        source: Option<&PlayerView>,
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

#[allow(clippy::too_many_lines)]
fn plan_move_inner(
    information_set: &InformationSet,
    convention: SupportedConvention,
    analysis: &ConventionAnalysis,
    config: PlannerConfig,
    control: &crate::AnalysisControl,
    progress: &mut PlanningProgress,
) -> Result<PlannerResult, PlannerError> {
    control.checkpoint().map_err(PlannerError::Stopped)?;
    let objective = config.objective;
    let deductions = information_set.deductions();
    let candidates = planning_candidates(analysis);
    let preferred = analysis.preferred_action;
    let belief = &analysis.belief_constraints;
    let exists = information_set
        .world_count_with_control(belief, 0, control)
        .map_err(PlannerError::Stopped)?;
    if exists == WorldCount::Exact(0) {
        return Err(PlannerError::ConventionBeliefConflict);
    }
    progress.count = Some(exists);
    let count = information_set
        .world_count_with_control(belief, config.exact_world_limit, control)
        .map_err(PlannerError::Stopped)?;
    progress.count = Some(count);
    let counted_worlds = count.worlds();
    if count == WorldCount::Exact(0) {
        return Err(PlannerError::ConventionBeliefConflict);
    }

    if count.is_exact()
        && !has_conditional_clues(analysis)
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
        let proof = try_terminal_perfect_proof(
            information_set,
            analysis,
            counted_worlds,
            &mut progress.evaluations,
            preferred,
            control,
        )?;
        control.checkpoint().map_err(PlannerError::Stopped)?;
        if let Some((best_index, tested_actions)) = proof {
            return Ok(PlannerResult {
                budget_exhausted: false,
                best_action: progress.evaluations[best_index].action,
                phase: PlannerPhase::Exact,
                world_count: count,
                exact_nodes: tested_actions,
                exact_status: ExactSearchStatus::TerminalProof,
                root_actions: std::mem::take(&mut progress.evaluations),
                comparisons: Vec::new(),
            });
        }
    }
    // With one admissible action, searching its continuations cannot change
    // the choice. Still validate current beliefs and retain terminal proofs
    // above; only omit the otherwise unnecessary exhaustive continuation.
    let full_exact_search = candidates.len() > 1
        && !has_conditional_clues(analysis)
        && count.is_exact()
        && counted_worlds > 0
        && exact_preflight(
            information_set.view(),
            counted_worlds,
            candidates.len(),
            config.exact_node_limit,
        );
    let mut exact_nodes = 0;
    let mut exact_status = exact_skip_status(count, analysis, candidates.len());
    progress.exact_status = exact_status;
    if full_exact_search {
        progress.exact_status = ExactSearchStatus::TimeLimit;
        let (best, nodes, status) = run_exact_search(
            information_set,
            convention,
            config,
            analysis,
            counted_worlds,
            &mut progress.evaluations,
            control,
        )?;
        exact_nodes = nodes;
        exact_status = status;
        progress.exact_status = status;
        progress.exact_nodes = nodes;
        if let Some(index) = best {
            return Ok(PlannerResult {
                budget_exhausted: false,
                best_action: progress.evaluations[index].action,
                phase: PlannerPhase::Exact,
                world_count: count,
                exact_nodes,
                exact_status,
                root_actions: std::mem::take(&mut progress.evaluations),
                comparisons: Vec::new(),
            });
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

fn run_exact_search(
    information: &InformationSet,
    convention: SupportedConvention,
    config: PlannerConfig,
    analysis: &ConventionAnalysis,
    counted_worlds: u64,
    evaluations: &mut [PlannerActionEvaluation],
    control: &crate::AnalysisControl,
) -> Result<(Option<usize>, u64, ExactSearchStatus), PlannerError> {
    #[cfg(test)]
    let _profile = crate::test_profile::span("exact_search");
    let worlds = information
        .collect_worlds_after_count(
            &analysis.belief_constraints,
            usize::try_from(counted_worlds).unwrap_or(usize::MAX),
            control,
        )
        .map_err(PlannerError::EnumerateWorlds)?;
    let mut budget = ExactBudget {
        used: 0,
        limit: config.exact_node_limit,
        control,
    };
    let searched = crate::budget::run(|| {
        evaluate_exact_root(
            &worlds,
            convention,
            config.objective,
            evaluations,
            analysis.preferred_action,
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
                .or_else(|| {
                    best_exact_index(evaluations, config.objective, analysis.preferred_action)
                })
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

fn try_terminal_perfect_proof(
    information_set: &InformationSet,
    analysis: &ConventionAnalysis,
    world_count: u64,
    evaluations: &mut [PlannerActionEvaluation],
    preferred: Option<Action>,
    control: &crate::AnalysisControl,
) -> Result<Option<(usize, u64)>, PlannerError> {
    let worlds = information_set
        .collect_worlds_after_count(
            &analysis.belief_constraints,
            usize::try_from(world_count).unwrap_or(usize::MAX),
            control,
        )
        .map_err(PlannerError::EnumerateWorlds)?;
    prove_unanimous_terminal_perfect(&worlds, evaluations, preferred).map_err(PlannerError::Rule)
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
        compare_symbolic_candidates_in_view(&evaluations, preferred, Some(source));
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
        compare_symbolic_candidates_in_view(&evaluations, analysis.preferred_action, Some(source));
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

#[cfg(test)]
fn best_symbolic_index(
    evaluations: &[PlannerActionEvaluation],
    preferred: Option<Action>,
) -> Option<usize> {
    compare_symbolic_candidates(evaluations, preferred).0
}

#[cfg(test)]
fn compare_symbolic_candidates(
    evaluations: &[PlannerActionEvaluation],
    preferred: Option<Action>,
) -> (Option<usize>, Vec<CandidateComparison>) {
    compare_symbolic_candidates_in_view(evaluations, preferred, None)
}

fn compare_symbolic_candidates_in_view(
    evaluations: &[PlannerActionEvaluation],
    preferred: Option<Action>,
    source: Option<&PlayerView>,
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
            let (mut endpoint, mut basis) = same_move_comparison(a, b)
                .map_or_else(|| compare_endpoints_with_basis(a, b), |e| (e, None));
            if matches!(
                endpoint,
                EndpointComparison::Equivalent
                    | EndpointComparison::Incomparable
                    | EndpointComparison::PreferLeft(ComparisonReason::FundedProgress)
                    | EndpointComparison::PreferRight(ComparisonReason::FundedProgress)
            ) && let Some(source) = source
                && let Some(preference) = majority::known_coverage(source, a, b, &mut basis)
            {
                endpoint = preference;
            }
            if matches!(
                endpoint,
                EndpointComparison::Equivalent | EndpointComparison::Incomparable
            ) && let Some(preference) =
                source.and_then(|source| discard_assignment::compare(source, a, b, &mut basis))
            {
                endpoint = preference;
            }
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
    if left.outranks_same_move.contains(&right.action) {
        Some(EndpointComparison::PreferLeft(
            ComparisonReason::SameMoveInformation,
        ))
    } else if right.outranks_same_move.contains(&left.action) {
        Some(EndpointComparison::PreferRight(
            ComparisonReason::SameMoveInformation,
        ))
    } else {
        None
    }
}

#[cfg(test)]
fn compare_endpoints(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
) -> EndpointComparison {
    compare_endpoints_with_basis(left, right).0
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
    let preferred = if refunds.0 > refunds.1
        && a.value.clues > b.value.clues
        && a.value.preserves_funded_progress(b.value)
    {
        EndpointComparison::PreferLeft(ComparisonReason::PriorityRefundTiming)
    } else if refunds.1 > refunds.0
        && b.value.clues > a.value.clues
        && b.value.preserves_funded_progress(a.value)
    {
        EndpointComparison::PreferRight(ComparisonReason::PriorityRefundTiming)
    } else {
        return None;
    };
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
        let reason = if wins(
            &left_values,
            &right_values,
            refunds,
            left.draws_card && matches!(right.action, Action::Clue { .. }),
            matches!(left.action, Action::Clue { .. }) && matches!(right.action, Action::Play(_)),
        ) {
            Some(EndpointComparison::PreferLeft(
                ComparisonReason::FundedProgress,
            ))
        } else if wins(
            &right_values,
            &left_values,
            (refunds.1, refunds.0),
            right.draws_card && matches!(left.action, Action::Clue { .. }),
            matches!(right.action, Action::Clue { .. }) && matches!(left.action, Action::Play(_)),
        ) {
            Some(EndpointComparison::PreferRight(
                ComparisonReason::FundedProgress,
            ))
        } else {
            None
        };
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
            let preference = if a_cost.1 < b_cost.0 && efficient(&left_values, &right_values) {
                Some(EndpointComparison::PreferLeft(
                    ComparisonReason::ClueEfficiency,
                ))
            } else if b_cost.1 < a_cost.0 && efficient(&right_values, &left_values) {
                Some(EndpointComparison::PreferRight(
                    ComparisonReason::ClueEfficiency,
                ))
            } else {
                None
            };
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
            let timing = |a: &PlannerActionEvaluation, b: &PlannerActionEvaluation| {
                // Earlier points are a scheduling preference, not permission
                // to replace an endpoint's ready successors with blocked work.
                // Only additional secured cards may account for additional
                // blocked cards (p4v0s1 #24 Chop Move Ignition branch).
                if !a.projection.checkpoints_at(horizon).iter().all(|a| {
                    b.projection.checkpoints_at(horizon).iter().all(|b| {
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
            let preference = if a_cost.1 <= b_cost.0
                && efficient(&left_values, &right_values)
                && timing(left, right)
            {
                Some(EndpointComparison::PreferLeft(
                    ComparisonReason::ProgressTiming,
                ))
            } else if b_cost.1 <= a_cost.0
                && efficient(&right_values, &left_values)
                && timing(right, left)
            {
                Some(EndpointComparison::PreferRight(
                    ComparisonReason::ProgressTiming,
                ))
            } else {
                None
            };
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
        return match left_actions.cmp(&right_actions) {
            Ordering::Less => EndpointComparison::PreferLeft(ComparisonReason::PerfectFinish),
            Ordering::Greater => EndpointComparison::PreferRight(ComparisonReason::PerfectFinish),
            Ordering::Equal => EndpointComparison::Equivalent,
        };
    }
    match has_unconditional_perfect_finish(left).cmp(&has_unconditional_perfect_finish(right)) {
        Ordering::Greater => {
            return EndpointComparison::PreferLeft(ComparisonReason::PerfectFinish);
        }
        Ordering::Less => return EndpointComparison::PreferRight(ComparisonReason::PerfectFinish),
        Ordering::Equal => {}
    }
    match compare_save_principle_risks(left, right) {
        Ordering::Less => return EndpointComparison::PreferLeft(ComparisonReason::SavePrinciple),
        Ordering::Greater => {
            return EndpointComparison::PreferRight(ComparisonReason::SavePrinciple);
        }
        Ordering::Equal => {}
    }
    if left.preference.policy_tier() != right.preference.policy_tier()
        || left.preference.advances_terminal_plan() != right.preference.advances_terminal_plan()
        || left.symbolic_line.strikes != right.symbolic_line.strikes
        || left.projection.maximum_strikes() != right.projection.maximum_strikes()
    {
        return EndpointComparison::Incomparable;
    }
    match compare_bottom_deck_risks(left, right) {
        Ordering::Less => return EndpointComparison::PreferLeft(ComparisonReason::BottomDeckRisk),
        Ordering::Greater => {
            return EndpointComparison::PreferRight(ComparisonReason::BottomDeckRisk);
        }
        Ordering::Equal => {}
    }
    if let Some(preference) = compare_priority_refund_timing(left, right, basis) {
        return preference;
    }
    // Globally known transferred cards follow ordinary Priority, not urgent
    // blind-play priority. Preserve the convention's scheduled order rather
    // than letting endpoint resources silently reverse it.
    // https://hanabi.github.io/level-25/#3-playing-globally-known-cards
    match left.preference.compare_play_order(right.preference) {
        Ordering::Greater => {
            return EndpointComparison::PreferLeft(ComparisonReason::ConventionPlayOrder);
        }
        Ordering::Less => {
            return EndpointComparison::PreferRight(ComparisonReason::ConventionPlayOrder);
        }
        Ordering::Equal => {}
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
        if prefer_left && !prefer_right {
            retain_comparison_basis(
                basis,
                ComparisonStage::FirstRotation,
                usize::from(a.actions),
                || vec![a],
                || vec![b],
            );
            return EndpointComparison::PreferLeft(ComparisonReason::RotationDevelopment);
        }
        if prefer_right && !prefer_left {
            retain_comparison_basis(
                basis,
                ComparisonStage::FirstRotation,
                usize::from(a.actions),
                || vec![a],
                || vec![b],
            );
            return EndpointComparison::PreferRight(ComparisonReason::RotationDevelopment);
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
            if (schedules_play_and_clue || (compares_clues && every_pair(|a, b| a.score > b.score)))
                && every_pair(ProjectedPositionValue::developed_points_preference)
            {
                return EndpointComparison::PreferLeft(ComparisonReason::RotationDevelopment);
            }
            if (schedules_play_and_clue || (compares_clues && every_pair(|a, b| b.score > a.score)))
                && every_pair(|a, b| b.developed_points_preference(a))
            {
                return EndpointComparison::PreferRight(ComparisonReason::RotationDevelopment);
            }
            if every_pair(ProjectedPositionValue::dominates) {
                return EndpointComparison::PreferLeft(ComparisonReason::EndpointResources);
            }
            if every_pair(|a, b| b.dominates(a)) {
                return EndpointComparison::PreferRight(ComparisonReason::EndpointResources);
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
    if compares_clues && !left.projection.has_branches() && !right.projection.has_branches() {
        let horizon = left.symbolic_line.actions;
        if let Some((left_cost, right_cost)) = left
            .projection
            .clue_cost_at(horizon)
            .zip(right.projection.clue_cost_at(horizon))
        {
            if left_cost.1 <= right_cost.0 && a.clue_efficiency_preference(b) {
                if let Some(basis) = basis {
                    basis.clue_cost_bounds = Some((left_cost, right_cost));
                }
                return EndpointComparison::PreferLeft(ComparisonReason::ClueEfficiency);
            }
            if right_cost.1 <= left_cost.0 && b.clue_efficiency_preference(a) {
                if let Some(basis) = basis {
                    basis.clue_cost_bounds = Some((left_cost, right_cost));
                }
                return EndpointComparison::PreferRight(ComparisonReason::ClueEfficiency);
            }
        }
    }
    if a.protection_development_preference(b) {
        return EndpointComparison::PreferLeft(ComparisonReason::ProtectedDevelopment);
    }
    if b.protection_development_preference(a) {
        return EndpointComparison::PreferRight(ComparisonReason::ProtectedDevelopment);
    }
    if compares_clues && a.score > b.score && a.developed_points_preference(b) {
        return EndpointComparison::PreferLeft(ComparisonReason::RotationDevelopment);
    }
    if compares_clues && b.score > a.score && b.developed_points_preference(a) {
        return EndpointComparison::PreferRight(ComparisonReason::RotationDevelopment);
    }
    if let Some(prefers_left) = a.conditional_continuation_preference(b) {
        return if prefers_left {
            EndpointComparison::PreferLeft(ComparisonReason::ConditionalOpportunity)
        } else {
            EndpointComparison::PreferRight(ComparisonReason::ConditionalOpportunity)
        };
    }
    if a.dominates(b) {
        return EndpointComparison::PreferLeft(ComparisonReason::EndpointResources);
    }
    if b.dominates(a) {
        return EndpointComparison::PreferRight(ComparisonReason::EndpointResources);
    }
    if left.preference == right.preference
        && a.without_speculative_finesse() == b.without_speculative_finesse()
        && a.finesse_opportunities != b.finesse_opportunities
    {
        return if a.finesse_opportunities > b.finesse_opportunities {
            EndpointComparison::PreferLeft(ComparisonReason::SpeculativeFinesse)
        } else {
            EndpointComparison::PreferRight(ComparisonReason::SpeculativeFinesse)
        };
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

fn compare_save_principle_risks(
    left: &PlannerActionEvaluation,
    right: &PlannerActionEvaluation,
) -> Ordering {
    compare_save_histories(&left.projection, &right.projection)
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
            compare_save_principle_risks(right, left),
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
mod tests {
    use super::*;
    use hanabi_core::{Rank, Suit};

    /// The values at the 7-action checkpoint of the p4v0s1 #24 Chop Move
    /// Ignition branch. The 5 line is a point ahead with a token for its
    /// pending yellow 5 Save; the red line owes a clue with no token. The
    /// other line's shortfall must not block the comparison.
    #[test]
    fn a_funded_line_preserves_progress_over_an_unfunded_one() {
        let red = ProjectedPositionValue {
            score: 13,
            clues: 0,
            clue_demand: 1,
            committed_future_plays: 4,
            secured_future_plays: 8,
            protected_bottom_deck_risks: 9,
            ..ProjectedPositionValue::default()
        };
        let five = ProjectedPositionValue {
            score: 14,
            clues: 1,
            clue_demand: 1,
            exposed_critical_chops: 1,
            committed_future_plays: 4,
            secured_future_plays: 7,
            protected_bottom_deck_risks: 9,
            ..ProjectedPositionValue::default()
        };
        assert!(five.preserves_funded_progress(red));
        assert!(five.productive_preference(red));
        // Negative control: the preferred line must fund its own pending
        // clues.
        let unfunded_five = ProjectedPositionValue { clues: 0, ..five };
        assert!(!unfunded_five.preserves_funded_progress(red));
        assert!(!red.preserves_funded_progress(five));
    }

    /// p4v0s9 #20 at the shared horizon of nine actions: the blue 2 line has
    /// already given Cathy's blue 5 Save; the fixture's yellow line gives it
    /// one action later with five clue tokens in hand. A funded pending
    /// Save is not a card the other line developed.
    #[test]
    fn a_funded_pending_save_is_not_missing_development() {
        let play = ProjectedPositionValue {
            score: 13,
            clues: 1,
            secured_future_plays: 3,
            ..ProjectedPositionValue::default()
        };
        let clue = ProjectedPositionValue {
            score: 13,
            clues: 5,
            clue_demand: 1,
            exposed_critical_chops: 1,
            secured_future_plays: 2,
            ..ProjectedPositionValue::default()
        };
        assert!(!play.developed_points_preference(clue));
        // Negative control: with no pending Save to account for it, the
        // extra secured card is real development.
        let no_pending = ProjectedPositionValue {
            clue_demand: 0,
            exposed_critical_chops: 0,
            ..clue
        };
        assert!(play.developed_points_preference(no_pending));
    }

    #[test]
    fn reviewed_secured_finish_prefers_fill_in_burn() {
        // User-reviewed p4v0s415 T44: Donald fills in Bob's g5 while
        // Alice's p5 and Bob's g5 finish; a discard gains no useful resource.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(43).unwrap();
        let analysis = crate::analyze_position(
            &state.view_for(state.current_player()).unwrap(),
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        let fill = Action::Clue {
            target: hanabi_core::PlayerId::new(1),
            clue: Clue::Rank(Rank::Five),
        };
        let repeat = Action::Clue {
            target: hanabi_core::PlayerId::new(1),
            clue: Clue::Suit(hanabi_core::Suit::Green),
        };
        let candidate = |action| {
            analysis
                .planner
                .root_actions
                .iter()
                .find(|candidate| candidate.action == action)
                .unwrap()
        };
        assert_eq!(analysis.planner.best_action, fill);
        for action in [fill, repeat] {
            let line = candidate(action);
            assert!(has_unconditional_perfect_finish(line));
            assert_eq!(
                compare_endpoints(candidate(fill), line),
                EndpointComparison::Equivalent
            );
        }
        let discard = candidate(Action::Discard(hanabi_core::CardId::new(26)));
        assert_eq!(discard.projection.discard_branches.len(), 8);
        for branch in &discard.projection.discard_branches {
            assert_eq!(branch.continuation.frontier, crate::PlanFrontier::Terminal);
            assert_eq!(
                branch.continuation.checkpoints.last().unwrap().value.score,
                25
            );
            assert_eq!(branch.continuation.maximum_strikes(), 0);
        }
        // Even when endpoints are treated equally, the funded Burn has the
        // terminal-plan preference; surplus discard tokens are unnecessary.
        assert_eq!(
            symbolic_fallback_comparison(candidate(fill), discard, None).0,
            Ordering::Greater
        );
        let line = candidate(fill);
        assert_eq!(line.projection.steps.len(), 3);
        assert_eq!(
            line.projection.steps[1].projected.action,
            Action::Play(hanabi_core::CardId::new(24))
        );
        assert_eq!(
            line.projection.steps[2].projected.action,
            Action::Play(hanabi_core::CardId::new(44))
        );
    }

    #[test]
    fn reviewed_equivalent_winning_play_clues_prefer_color() {
        // p4v0s415 T43: either clue obtains Bob's g5; with Alice's p5
        // already accounted for, negative information has no remaining value.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(42).unwrap();
        let analysis = crate::analyze_position(
            &state.view_for(state.current_player()).unwrap(),
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        let clue = |clue| Action::Clue {
            target: hanabi_core::PlayerId::new(1),
            clue,
        };
        let green = clue(Clue::Suit(hanabi_core::Suit::Green));
        let five = clue(Clue::Rank(Rank::Five));
        let candidate = |action| {
            analysis
                .planner
                .root_actions
                .iter()
                .find(|c| c.action == action)
                .unwrap()
        };
        let (a, b) = (candidate(green), candidate(five));
        for line in [a, b] {
            assert!(has_unconditional_perfect_finish(line));
            let actions: Vec<_> = line
                .projection
                .steps
                .iter()
                .map(|step| (step.projected.actor.index(), step.projected.action))
                .collect();
            assert_eq!(
                actions,
                vec![
                    (2, line.action),
                    (
                        3,
                        if line.action == green {
                            five
                        } else {
                            Action::Clue {
                                target: hanabi_core::PlayerId::new(0),
                                clue: Clue::Suit(hanabi_core::Suit::Purple),
                            }
                        }
                    ),
                    (0, Action::Play(hanabi_core::CardId::new(24))),
                    (1, Action::Play(hanabi_core::CardId::new(44))),
                ]
            );
        }
        assert_eq!(compare_endpoints(a, b), EndpointComparison::Equivalent);
        assert_eq!(analysis.planner.best_action, green);
        let mut unfinished = b.clone();
        unfinished.projection.frontier = crate::PlanFrontier::Limit;
        assert!(!has_unconditional_perfect_finish(&unfinished));
        assert_eq!(
            compare_endpoints(a, &unfinished),
            EndpointComparison::PreferLeft(ComparisonReason::PerfectFinish)
        );
    }

    #[test]
    fn reviewed_same_priority_play_prefers_scheduled_five_refund() {
        // User-reviewed p4v0s415 T37: both plays lead into teammates.
        // y4 obtains y5 before Alice returns; p3 does not obtain p5 because
        // Alice must first play y4 on her following turn.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(36).unwrap();
        let (analysis, _) = crate::diagnostics::capture_decisions(|| {
            crate::analyze_position(
                &state.view_for(state.current_player()).unwrap(),
                SupportedConvention::HGroup(crate::HGroupProfile::Max),
                PlannerConfig {
                    objective: PlanningObjective::PerfectScore,
                    ..PlannerConfig::default()
                },
            )
            .unwrap()
        });
        let yellow = Action::Play(hanabi_core::CardId::new(31));
        let purple = Action::Play(hanabi_core::CardId::new(33));
        let candidate = |action| {
            analysis
                .planner
                .root_actions
                .iter()
                .find(|c| c.action == action)
                .unwrap()
        };
        let (a, b) = (candidate(yellow), candidate(purple));
        assert_eq!(analysis.planner.best_action, yellow);
        assert!(a.preference.teammate_play_priority && b.preference.teammate_play_priority);
        assert_eq!(
            a.projection.steps[2].projected.action,
            Action::Play(hanabi_core::CardId::new(10))
        );
        assert_eq!(b.projection.steps[4].projected.action, yellow);
        let (comparison, _) = crate::diagnostics::capture_decisions(|| {
            let mut basis = None;
            let result = compare_endpoint_evidence(a, b, &mut basis);
            (result, basis.unwrap())
        });
        assert_eq!(
            comparison.0,
            EndpointComparison::PreferLeft(ComparisonReason::PriorityRefundTiming)
        );
        assert_eq!(comparison.1.horizon, 4);
        assert_eq!(comparison.1.scheduled_refunds, Some((1, 0)));
        // Earlier observers stop before Donald's unresolved discard. The
        // already-executed y5 refund remains valid at the shared prefix.
        let (mut short_a, mut short_b) = (a.clone(), b.clone());
        for short in [&mut short_a, &mut short_b] {
            short.projection.steps.truncate(3);
            short.projection.checkpoints.truncate(3);
            short.symbolic_line.first_rotation = None;
        }
        assert_eq!(
            compare_priority_refund_timing(&short_a, &short_b, &mut None),
            Some(EndpointComparison::PreferLeft(
                ComparisonReason::PriorityRefundTiming
            ))
        );
        for control in 0..4 {
            let mut altered = a.clone();
            match control {
                0 => altered.preference.teammate_play_priority = false,
                1 => altered.projection.steps[2].consequences.clues_gained = 0,
                2 => {
                    altered.projection.checkpoints[0]
                        .value
                        .exposed_critical_chops = 1;
                }
                _ => {
                    altered.projection.checkpoints[3]
                        .value
                        .committed_future_plays -= 1;
                }
            }
            assert_eq!(
                compare_priority_refund_timing(&altered, b, &mut None),
                None,
                "control {control}"
            );
        }
    }

    #[test]
    fn reviewed_duplicate_touch_wins_with_recorded_safe_continuation() {
        // User-reviewed p4v0s415 T32: obtain p3 elsewhere before Bob's
        // indistinguishable collateral plays; normal order consumes real p4.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(31).unwrap();
        let (analysis, _) = crate::diagnostics::capture_decisions(|| {
            crate::analyze_position(
                &state.view_for(state.current_player()).unwrap(),
                SupportedConvention::HGroup(crate::HGroupProfile::Max),
                PlannerConfig {
                    objective: PlanningObjective::PerfectScore,
                    ..PlannerConfig::default()
                },
            )
            .unwrap()
        });
        let purple = Action::Clue {
            target: hanabi_core::PlayerId::new(1),
            clue: Clue::Suit(hanabi_core::Suit::Purple),
        };
        assert_eq!(analysis.planner.best_action, purple);
        let witness = analysis
            .convention_analysis
            .clue_explanations
            .iter()
            .find(|explanation| explanation.action == purple)
            .unwrap()
            .safety_continuation
            .as_ref()
            .expect("retain the actual admission proof for explanations");
        assert_eq!(witness.actions.len(), 4);
        assert_eq!(witness.successor, hanabi_core::CardId::new(34));
        assert_eq!(
            witness.actions.last().unwrap().action,
            Action::Clue {
                target: hanabi_core::PlayerId::new(0),
                clue: Clue::Suit(hanabi_core::Suit::Purple),
            }
        );
    }

    #[test]
    fn reviewed_delayed_five_play_prefers_useful_purple_clarification() {
        // User-reviewed p4v0s415 T28: b5 can wait for g4; 5s also identifies p5.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(27).unwrap();
        let analysis = crate::analyze_position(
            &state.view_for(state.current_player()).unwrap(),
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        let five = Action::Clue {
            target: hanabi_core::PlayerId::new(0),
            clue: Clue::Rank(Rank::Five),
        };
        let blue = Action::Clue {
            target: hanabi_core::PlayerId::new(0),
            clue: Clue::Suit(hanabi_core::Suit::Blue),
        };
        let endpoint = |action| {
            analysis
                .planner
                .root_actions
                .iter()
                .find(|c| c.action == action)
                .unwrap()
                .projection
                .checkpoints_at(4)[0]
                .value
        };
        let a = endpoint(five);
        let b = endpoint(blue);
        assert_eq!(a.save_pressure, 0);
        assert_eq!(a.score, b.score);
        assert_eq!(a.committed_future_plays, b.committed_future_plays);
        assert!(a.identified_future_plays > b.identified_future_plays);
        assert!(a.productive_preference(b), "{a:?} vs {b:?}");
        assert!(
            !ProjectedPositionValue {
                identified_future_plays: b.identified_future_plays,
                ..a
            }
            .productive_preference(b)
        );
        assert!(!ProjectedPositionValue { clues: 0, ..a }.productive_preference(b));
        assert!(
            !ProjectedPositionValue {
                exposed_critical_chops: b.exposed_critical_chops + 1,
                ..a
            }
            .productive_preference(b)
        );
        assert!(
            !ProjectedPositionValue {
                committed_future_plays: b.committed_future_plays - 1,
                ..a
            }
            .productive_preference(b)
        );
        assert_eq!(analysis.planner.best_action, five);
    }

    #[test]
    fn reviewed_turn50_move_budget_returns_an_admitted_incomplete_result() {
        // User's runtime requirement at p4v0s1 T50: cap the entire calculation,
        // including symbolic inference, rather than only exact-world enumeration.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "h_group/tests/fixtures/game-p4v0s1-before-turn8-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(49).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let information = InformationSet::new(&view).unwrap();
        let convention = SupportedConvention::HGroup(crate::HGroupProfile::Max);
        let analysis = convention.analyze(information.deductions());
        let started = std::time::Instant::now();
        let result = plan_move_with_control(
            &information,
            convention,
            &analysis,
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                move_time_limit: std::time::Duration::from_millis(100),
                ..PlannerConfig::default()
            },
            &crate::AnalysisControl::default(),
        )
        .unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert!(result.budget_exhausted);
        assert_eq!(result.phase, PlannerPhase::Symbolic);
        assert!(
            planning_candidates(&analysis)
                .iter()
                .any(|c| c.action == result.best_action)
        );
        assert!(result.root_actions.iter().all(|c| c.exact.is_none()));
        assert!(result.root_actions.iter().any(|c| !c.projection_evaluated));
        for comparison in result.comparisons {
            for action in [comparison.left, comparison.right] {
                assert!(
                    result
                        .root_actions
                        .iter()
                        .any(|c| c.action == action && c.projection_evaluated)
                );
            }
        }
        // Fallback comparisons exclude unfinished roots, even when an
        // unevaluated root has the convention's preferred-action advantage.
        let mut evaluations = result.root_actions;
        assert!(evaluations.len() > 1);
        for evaluation in &mut evaluations {
            evaluation.projection_evaluated = false;
        }
        evaluations[0].projection_evaluated = true;
        let completed = evaluations[0].action;
        let unsearched = evaluations[1].action;
        let fallback = PlanningProgress {
            evaluations: evaluations.clone(),
            count: Some(result.world_count),
            exact_nodes: 7,
            exact_status: ExactSearchStatus::TimeLimit,
        }
        .fallback(Some(unsearched), None)
        .unwrap();
        assert_eq!(fallback.best_action, completed);
        assert_eq!(fallback.exact_nodes, 7);
        assert_eq!(fallback.comparisons, []);
        assert_eq!(
            PlanningProgress {
                evaluations,
                count: None,
                exact_nodes: 0,
                exact_status: ExactSearchStatus::TimeLimit,
            }
            .fallback(Some(unsearched), None),
            Err(PlannerError::Stopped(crate::AnalysisStopped::Deadline))
        );
        // Expired private scopes must not contaminate the next request.
        crate::budget::checkpoint();
    }

    #[test]
    fn reviewed_endgame_followup_stops_at_a_certified_perfect_finish() {
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "h_group/tests/fixtures/game-p4v0s1-before-turn19-revision.json"
        ))
        .unwrap();
        for turn in [51, 52] {
            let state = replay.state_at_turn(turn).unwrap();
            let view = state.view_for(state.current_player()).unwrap();
            let deductions = LogicalDeductions::new(view).unwrap();
            let profile = crate::HGroupProfile::Max;
            let control = crate::AnalysisControl::default();
            let action = choose_projected_follow_up(&deductions, profile, &control)
                .unwrap()
                .unwrap();
            let (line, projection) = crate::h_group::symbolic_line::project_leaf_projection(
                deductions.view(),
                profile,
                action,
                &control,
            )
            .unwrap();
            assert_eq!(line.position_value.unwrap().score, 25);
            assert_eq!(line.strikes, 0);
            assert_eq!(projection.frontier, crate::PlanFrontier::Terminal);
            assert_eq!(projection.assumptions, []);
            assert!(projection.resources.unfunded_turn.is_none());
        }
    }

    // Reuse the expensive reviewed analysis for the endpoint and ablation checks.
    #[test]
    #[allow(clippy::too_many_lines)]
    fn reviewed_turn_forty_four_prefers_a_demonstrated_perfect_finish() {
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "h_group/tests/fixtures/game-p4v0s1-before-turn19-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(43).unwrap();
        let analysis = crate::analyze_position(
            &state.view_for(state.current_player()).unwrap(),
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        let green = Action::Clue {
            target: hanabi_core::PlayerId::new(1),
            clue: Clue::Suit(hanabi_core::Suit::Green),
        };
        let candidate = analysis
            .planner
            .root_actions
            .iter()
            .find(|c| c.action == green)
            .unwrap();
        let discard = analysis
            .planner
            .root_actions
            .iter()
            .find(|c| c.action == Action::Discard(hanabi_core::CardId::new(31)))
            .unwrap();
        assert!(has_unconditional_perfect_finish(candidate));
        assert!(!has_unconditional_perfect_finish(discard));
        assert_eq!(
            compare_endpoints(candidate, discard),
            EndpointComparison::PreferLeft(ComparisonReason::PerfectFinish)
        );
        assert_eq!(
            compare_endpoints(discard, candidate),
            EndpointComparison::PreferRight(ComparisonReason::PerfectFinish)
        );
        assert!(has_unconditional_perfect_finish(
            analysis
                .planner
                .root_actions
                .iter()
                .find(|c| c.action == analysis.planner.best_action)
                .unwrap()
        ));
        let mut surplus = candidate.clone();
        surplus.projection.resources.tokens = 8;
        surplus
            .projection
            .checkpoints
            .last_mut()
            .unwrap()
            .value
            .clues = 8;
        surplus.symbolic_line.clues_spent = 0;
        assert_eq!(
            compare_endpoints(candidate, &surplus),
            EndpointComparison::Equivalent
        );
        assert_eq!(
            compare_endpoints(&surplus, candidate),
            EndpointComparison::Equivalent
        );
        for control in 0..4 {
            let mut incomplete = candidate.clone();
            match control {
                0 => incomplete.projection.frontier = crate::PlanFrontier::Limit,
                1 => {
                    incomplete
                        .projection
                        .checkpoints
                        .last_mut()
                        .unwrap()
                        .value
                        .score = 24;
                }
                2 => incomplete.projection.resources.unfunded_turn = Some(44),
                _ => incomplete
                    .projection
                    .dependencies
                    .push(crate::DependencyAssessment {
                        requirement: crate::ProjectionRequirement {
                            actor: hanabi_core::PlayerId::new(1),
                            action: green,
                            evidence_turn: 43,
                            kind: crate::ProjectionRequirementKind::NoUnobservedConnector {
                                identity: hanabi_core::Card::new(
                                    hanabi_core::Suit::Green,
                                    Rank::Three,
                                ),
                                signal_turn: 43,
                            },
                        },
                        status: crate::DependencyStatus::Conditional { witness: None },
                    }),
            }
            assert!(
                !has_unconditional_perfect_finish(&incomplete),
                "control {control}"
            );
        }
    }

    #[test]
    fn reviewed_turn_twenty_nine_clarification_preserves_save_timing() {
        // User-reviewed p4v0s1 turn29: negative5 on Cathy's red4 is not
        // worth accelerating Bob's discards and the yellow5 Save deadline.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "h_group/tests/fixtures/game-p4v0s1-before-turn19-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(28).unwrap();
        let analysis = crate::analyze_position(
            &state.view_for(state.current_player()).unwrap(),
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        let play = Action::Play(hanabi_core::CardId::new(24));
        let save = Action::Clue {
            target: hanabi_core::PlayerId::new(2),
            clue: Clue::Rank(Rank::Five),
        };
        let candidate = |action| {
            analysis
                .planner
                .root_actions
                .iter()
                .find(|c| c.action == action)
                .unwrap()
        };
        let plays = candidate(play).projection.checkpoints_at(6);
        let saves = candidate(save).projection.checkpoints_at(6);
        assert!(!plays.is_empty() && !saves.is_empty());
        for a in plays {
            for b in &saves {
                assert_eq!(a.value.score, b.value.score);
                assert!(a.value.exposed_critical_chops < b.value.exposed_critical_chops);
                // The later Priority-Prompt fix now identifies Cathy's r4 in
                // both actual lines. Retain the original timing regression as
                // an arithmetic counterfactual with one extra commitment.
                assert_eq!(
                    a.value.committed_future_plays,
                    b.value.committed_future_plays
                );
                assert!(!b.value.productive_preference(a.value));
                let clarification = ProjectedPositionValue {
                    committed_future_plays: a.value.committed_future_plays + 1,
                    ..b.value
                };
                assert!(!clarification.productive_preference(a.value));
                // Negative control: identifying another play without advancing
                // a Save deadline remains useful funded progress.
                assert!(
                    ProjectedPositionValue {
                        exposed_critical_chops: a.value.exposed_critical_chops,
                        ..clarification
                    }
                    .productive_preference(a.value)
                );
                // Realized points retain the historical funded-progress rule.
                assert!(
                    ProjectedPositionValue {
                        score: b.value.score + 1,
                        ..b.value
                    }
                    .productive_preference(a.value)
                );
            }
        }
        assert_eq!(analysis.planner.best_action, play);
    }

    #[test]
    fn reviewed_gentlemans_discard_keeps_bob_off_his_blue_four_chop() {
        // User ruling at p4v0s2 #13: if Alice plays her purple 4, Bob only has
        // green 2 and then yellow 1 before he discards his blue 4 chop (Bottom
        // Deck Risk). The Gentleman's Discard defers one point to Bob's known
        // purple 4, keeps him busy longer and gains a clue.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(12).unwrap();
        let analysis = crate::analyze_position(
            &state.view_for(state.current_player()).unwrap(),
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        let value = |action| {
            analysis
                .planner
                .root_actions
                .iter()
                .find(|c| c.action == action)
                .unwrap()
                .symbolic_line
                .position_value
                .unwrap()
        };
        let discard = value(Action::Discard(hanabi_core::CardId::new(19)));
        let play = value(Action::Play(hanabi_core::CardId::new(19)));
        assert!(
            discard.bottom_deck_chop_runway > play.bottom_deck_chop_runway,
            "{discard:?} {play:?}"
        );
        assert_eq!(discard.score + 1, play.score);
        assert!(discard.occupies_bottom_deck_chop(play));
        assert!(!play.productive_preference(discard));
        assert_eq!(
            analysis.planner.best_action,
            Action::Discard(hanabi_core::CardId::new(19))
        );
        // Negative controls: no runway gain, two deferred points, fewer clues.
        for weaker in [
            ProjectedPositionValue {
                bottom_deck_chop_runway: play.bottom_deck_chop_runway,
                ..discard
            },
            ProjectedPositionValue {
                score: play.score - 2,
                committed_future_plays: discard.committed_future_plays + 1,
                ..discard
            },
            ProjectedPositionValue {
                clues: play.clues - 1,
                ..discard
            },
        ] {
            assert!(!weaker.occupies_bottom_deck_chop(play), "{weaker:?}");
        }
    }

    #[test]
    fn reviewed_turn_nineteen_prefers_the_purple_reverse_finesse() {
        // p4v0s1 #19, Cathy: the user's revised fixture plays purple to Bob
        // (a Reverse Finesse on Alice's purple 2), superseding the earlier
        // 4-to-Alice ruling. The fixture supplies the move, not a reason.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "h_group/tests/fixtures/game-p4v0s1-before-turn8-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(18).unwrap();
        let analysis = crate::analyze_position(
            &state.view_for(state.current_player()).unwrap(),
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        let purple = Action::Clue {
            target: hanabi_core::PlayerId::new(1),
            clue: hanabi_core::Clue::Suit(hanabi_core::Suit::Purple),
        };
        assert_eq!(analysis.planner.best_action, purple);
    }

    #[test]
    fn reviewed_turn_twenty_prefers_red_over_the_same_move_two_to_cathy() {
        // p4v0s1 #20, Donald: red to Cathy and 2 to Cathy both touch only her
        // red 2 as a Queued Finesse on Alice's red 1. The user ruled red
        // strictly better because it also gives negative red to Cathy's green
        // 4. The fixture plays red to Cathy.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "h_group/tests/fixtures/game-p4v0s1-before-turn8-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(19).unwrap();
        let analysis = crate::analyze_position(
            &state.view_for(state.current_player()).unwrap(),
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        let cathy = hanabi_core::PlayerId::new(2);
        let red = Action::Clue {
            target: cathy,
            clue: hanabi_core::Clue::Suit(hanabi_core::Suit::Red),
        };
        let two = Action::Clue {
            target: cathy,
            clue: hanabi_core::Clue::Rank(hanabi_core::Rank::Two),
        };
        assert_eq!(analysis.planner.best_action, red);
        let comparison = analysis
            .planner
            .comparisons
            .iter()
            .find(|c| [c.left, c.right] == [red, two] || [c.left, c.right] == [two, red])
            .expect("red and 2 to Cathy are compared");
        assert_eq!(
            (comparison.preferred, comparison.reason),
            (red, ComparisonReason::SameMoveInformation)
        );
    }

    #[test]
    fn reviewed_turn_twenty_four_prefers_the_chop_move_ignition() {
        // User-supplied p4v0s1 branch, #24 (Donald): 5 to Cathy is a Chop Move
        // Ignition that gets Alice's purple 2 and Cathy's red 2 with one
        // clue; red to Cathy gets only red 2 and red 4.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "h_group/tests/fixtures/game-p4v0s1-chop-move-ignition-branch.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(23).unwrap();
        let analysis = crate::analyze_position(
            &state.view_for(state.current_player()).unwrap(),
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        assert_eq!(
            analysis.planner.best_action,
            Action::Clue {
                target: hanabi_core::PlayerId::new(2),
                clue: hanabi_core::Clue::Rank(hanabi_core::Rank::Five),
            }
        );
    }

    #[test]
    fn reviewed_turn_thirty_four_lets_the_player_without_useful_cards_discard() {
        // p4v0s1 #34 (Bob), user review 2026-12-13. Bob's chop cannot be a
        // card the team still needs: every remaining possibility is trash or
        // has a copy he can see. Saving Alice's yellow 4 himself or leaving
        // that Save to Donald reaches the same score and clue tokens, so the
        // player with the fewest useful cards discards. Bob holds none.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(33).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let held = |player| crate::h_group::known_useful_cards(&view, PlayerId::new(player));
        // Alice: red 5 and yellow 4. Cathy: red 4 and green 4. Donald: yellow 5.
        assert_eq!([held(0), held(1), held(2), held(3)], [2, 0, 2, 1]);
        let analysis = crate::analyze_position(
            &view,
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        let chop = view.hands[1].iter().map(|card| card.id).min().unwrap();
        let discard = Action::Discard(chop);
        assert_eq!(analysis.planner.best_action, discard);
        let save = Action::Clue {
            target: PlayerId::new(0),
            clue: hanabi_core::Clue::Rank(hanabi_core::Rank::Four),
        };
        let evaluation = |action| {
            analysis
                .planner
                .root_actions
                .iter()
                .find(|evaluation| evaluation.action == action)
                .unwrap()
        };
        assert_eq!(
            discard_assignment::compare(&view, evaluation(save), evaluation(discard), &mut None),
            Some(EndpointComparison::PreferRight(
                ComparisonReason::DiscardAssignment
            ))
        );
        // Controls: the rule needs different discarders and equal forecasts.
        assert_eq!(
            discard_assignment::compare(&view, evaluation(discard), evaluation(discard), &mut None),
            None
        );
        let mut ahead = evaluation(save).clone();
        for checkpoint in &mut ahead.projection.checkpoints {
            checkpoint.value.score += 1;
        }
        for branch in &mut ahead.projection.discard_branches {
            for checkpoint in &mut branch.continuation.checkpoints {
                checkpoint.value.score += 1;
            }
        }
        assert_eq!(
            discard_assignment::compare(&view, &ahead, evaluation(discard), &mut None),
            None
        );
    }

    #[test]
    fn reviewed_turn_forty_two_discards_to_draw_the_missing_green_three() {
        // p4v0s1 #42 (Bob), user review 2026-12-13: "it is optimal for bob to
        // discard because he wants to try to draw g3. it would be bad if cathy
        // drew g3, because then cathy would have to play g3 and g4 and it
        // would be quite slow." Bob discarding and Cathy cluing yellow to
        // Alice, or the reverse, reach the same position, and both hold one
        // useful card. Cathy holds the clued green 4, so green 3 is slow there.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(41).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let count = |f: fn(&PlayerView, PlayerId) -> usize| {
            [0, 1, 2, 3].map(|player| f(&view, PlayerId::new(player)))
        };
        // Donald's unclued green 4 duplicates Cathy's clued one, so it is
        // neither a useful card of his nor a reason green 3 is slow for him.
        assert_eq!(count(crate::h_group::known_useful_cards), [2, 1, 1, 1]);
        assert_eq!(count(crate::h_group::slow_draws), [0, 0, 1, 0]);
        let analysis = crate::analyze_position(
            &view,
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        // Bob's chop is slot 3: his green 5 in slot 4 is clued.
        let mut unclued = view.hands[1]
            .iter()
            .filter(|card| card.clues.is_untouched())
            .map(|card| card.id);
        let discard = Action::Discard(unclued.next().unwrap());
        assert_eq!(analysis.planner.best_action, discard);
        assert!(analysis.planner.comparisons.iter().any(|comparison| {
            comparison.preferred == discard
                && comparison.reason == ComparisonReason::DiscardAssignment
                && matches!(
                    comparison.left,
                    Action::Clue {
                        clue: hanabi_core::Clue::Suit(hanabi_core::Suit::Yellow),
                        ..
                    }
                )
        }));
    }

    #[test]
    fn unprojected_discard_does_not_beat_a_known_play_on_save_pressure() {
        // p4v0s3 #7 (Cathy): in the forecast of 3 to Bob, Bob later holds a
        // known playable yellow 3. His unknown discard stops before
        // projecting anything, so its empty forecast showed no save pressure
        // and won a play/Save/discard cycle. Bob must not discard there.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s3.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(6).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let analysis = crate::analyze_position(
            &view,
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        let clue = analysis
            .planner
            .root_actions
            .iter()
            .find(|evaluation| {
                evaluation.action
                    == Action::Clue {
                        target: PlayerId::new(1),
                        clue: hanabi_core::Clue::Rank(hanabi_core::Rank::Three),
                    }
            })
            .unwrap();
        assert!(clue.projection.steps.len() >= 4);
        assert!(clue.projection.steps.iter().all(|step| {
            step.projected.actor != PlayerId::new(1)
                || !matches!(step.projected.action, Action::Discard(_))
        }));
    }

    #[test]
    fn chop_move_of_a_bottom_deck_risk_wins_among_incomparable_lines() {
        // p4v0s3 #7 (Cathy), user ruling 2026-12-13: "saving green 4
        // permanently with the TCCM is better. but it is only better because
        // cathy knows that she has p4, so cathy knows that bob's p4 is trash.
        // the point is that cathy should be trying to find lines that
        // minimizes BDR, where lines are incomparable in other ways."
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s3.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(6).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let analysis = crate::analyze_position(
            &view,
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        let root = |target: u8, clue: hanabi_core::Clue| {
            analysis
                .planner
                .root_actions
                .iter()
                .find(|evaluation| {
                    evaluation.action
                        == Action::Clue {
                            target: PlayerId::new(target),
                            clue,
                        }
                })
                .unwrap()
        };
        let three_to_bob = root(1, hanabi_core::Clue::Rank(hanabi_core::Rank::Three));
        let yellow_to_alice = root(0, hanabi_core::Clue::Suit(hanabi_core::Suit::Yellow));
        assert_eq!(analysis.planner.best_action, three_to_bob.action);
        // The Tempo Clue Chop Move saves Bob's green 4, the only copy Cathy
        // knows of; the yellow clue Chop Moves nothing.
        assert!(three_to_bob.chop_moves_bottom_deck_risk);
        assert!(!yellow_to_alice.chop_moves_bottom_deck_risk);
        assert_eq!(
            compare_exposed_bottom_deck_chops(three_to_bob, yellow_to_alice),
            Ordering::Greater
        );
        assert_eq!(
            compare_exposed_bottom_deck_chops(yellow_to_alice, three_to_bob),
            Ordering::Less
        );
        // Control: fewer exposed chops alone decide nothing. Without the
        // Chop Move the same forecast is not preferred.
        let mut no_chop_move = three_to_bob.clone();
        no_chop_move.chop_moves_bottom_deck_risk = false;
        assert_eq!(
            compare_exposed_bottom_deck_chops(&no_chop_move, yellow_to_alice),
            Ordering::Equal
        );
    }

    #[test]
    fn unprojected_discard_does_not_beat_a_save_on_waiting_opportunity() {
        // p4v0s3 #7 (Cathy): in the forecast of yellow to Donald, Donald and
        // Alice discard a purple 2 and a purple 3 and Bob plays yellow 3.
        // Cathy then sees Donald's last purple 3 on his chop. The user's
        // review (2026-12-13): "the forecast shouldn't stop there, it would
        // be 3s to donald as a save clue on p3 + b3." Her unknown discard
        // projects nothing, so its empty forecast must not outrank the Save.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s3.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(6).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let analysis = crate::analyze_position(
            &view,
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        let clue = analysis
            .planner
            .root_actions
            .iter()
            .find(|evaluation| {
                evaluation.action
                    == Action::Clue {
                        target: PlayerId::new(3),
                        clue: hanabi_core::Clue::Suit(hanabi_core::Suit::Yellow),
                    }
            })
            .unwrap();
        let cathy = clue
            .projection
            .steps
            .iter()
            .find(|step| step.projected.actor == PlayerId::new(2) && step.turn > 6)
            .expect("the forecast reaches Cathy's next turn");
        // Purple and 3 both save the purple 3; which is better is not
        // asserted here.
        assert!(
            matches!(
                cathy.projected.action,
                Action::Clue { target, clue }
                    if target == PlayerId::new(3)
                        && matches!(
                            clue,
                            hanabi_core::Clue::Rank(hanabi_core::Rank::Three)
                                | hanabi_core::Clue::Suit(hanabi_core::Suit::Purple)
                        )
            ),
            "{:?}",
            cathy.projected.action
        );
    }

    #[test]
    fn turn_fifty_three_proven_own_card_is_not_an_assumption() {
        // p4v0s1 #53 (Alice): Bob's green 5 is the last card. Cluing it and
        // discarding both win in two actions. Alice has proven her slot 3 is
        // yellow 1 by card counting, so modelling Bob's view of it is not an
        // assumption, and the clue's win is as certain as the discard's.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(52).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let analysis = crate::analyze_position(
            &view,
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        let clue = analysis
            .planner
            .root_actions
            .iter()
            .find(|evaluation| {
                evaluation.action
                    == Action::Clue {
                        target: PlayerId::new(1),
                        clue: hanabi_core::Clue::Suit(hanabi_core::Suit::Green),
                    }
            })
            .unwrap();
        assert_eq!(clue.projection.assumptions.len(), 0);
        assert_eq!(perfect_finish_actions(&clue.projection), Some(2));
    }

    #[test]
    fn turn_eighteen_forecast_lets_bob_play_blue_five_after_the_purple_clue() {
        // p4v0s1 #18 (user review): in the forecast of the fixture's purple to
        // Alice, Bob discarded at #23 instead of playing his known blue 5. In
        // that forecast Alice misplayed her purple 5 as purple 4 without
        // waiting for Donald's purple 4 on his Finesse Position. A receiver who
        // cannot rule out the shorter reading waits for that blind play.
        // https://hanabi.github.io/level-2/#the-double-finesse--triple-finesse--quadruple-finesse
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(17).unwrap();
        let analysis = crate::analyze_position(
            &state.view_for(state.current_player()).unwrap(),
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        let purple = Action::Clue {
            target: hanabi_core::PlayerId::new(0),
            clue: hanabi_core::Clue::Suit(hanabi_core::Suit::Purple),
        };
        let projection = &analysis
            .planner
            .root_actions
            .iter()
            .find(|candidate| candidate.action == purple)
            .expect("purple to Alice is evaluated")
            .projection;
        // Bob may clue first, but he plays his known blue 5 before he ever
        // discards (the user's ruling), and no one strikes.
        let bob_moves = projection
            .steps
            .iter()
            .skip(1)
            .filter(|step| step.projected.actor == hanabi_core::PlayerId::new(1))
            .map(|step| step.projected.action)
            .collect::<Vec<_>>();
        let blue_five = Action::Play(hanabi_core::CardId::new(17));
        let first_discard = bob_moves
            .iter()
            .position(|action| matches!(action, Action::Discard(_)));
        let blue_five_at = bob_moves
            .iter()
            .position(|action| *action == blue_five)
            .expect("Bob plays blue 5 in the forecast");
        assert!(first_discard.is_none_or(|discard| blue_five_at < discard));
        assert_eq!(projection.maximum_strikes(), 0);
    }

    fn without_handoff_evidence(
        candidate: &PlannerActionEvaluation,
        missing: &str,
    ) -> PlannerActionEvaluation {
        let mut incomplete = candidate.clone();
        match missing {
            "certainty" => {
                incomplete.certainly_playable = false;
                incomplete.projection.steps[0].interpreted_identities = None;
            }
            "clue" => {
                incomplete.projection.steps[1].projected.action =
                    Action::Discard(hanabi_core::CardId::new(9));
            }
            "response" => incomplete.projection.steps.truncate(2),
            "funding" => incomplete.projection.resources.transitions.clear(),
            "scoring" => incomplete.projection.steps[2].consequences.score_gain = 0,
            "safety" => incomplete.projection.steps[2].consequences.strikes = 1,
            _ => unreachable!(),
        }
        incomplete
    }

    #[test]
    fn reviewed_turn_eighteen_leaves_the_clue_to_a_teammate() {
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "h_group/tests/fixtures/game-p4v0s1-before-turn8-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(17).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let analysis = crate::analyze_position(
            &view,
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        let play = Action::Play(hanabi_core::CardId::new(17));
        let candidate = analysis
            .planner
            .root_actions
            .iter()
            .find(|candidate| candidate.action == play)
            .unwrap();
        // User-reviewed p4v0s1 turn 18: Bob plays b5; Cathy's funded
        // 4s-to-Alice bluff gets Donald's r1 played without using hidden draws.
        assert!(candidate.certainly_playable);
        assert_eq!(
            candidate.projection.steps[1].projected.actor,
            hanabi_core::PlayerId::new(2)
        );
        assert_eq!(
            candidate.projection.steps[1].projected.action,
            Action::Clue {
                target: hanabi_core::PlayerId::new(0),
                clue: Clue::Rank(Rank::Four),
            }
        );
        assert_eq!(
            candidate.projection.steps[2].projected.action,
            Action::Play(hanabi_core::CardId::new(23))
        );
        assert_eq!(candidate.projection.steps[2].consequences.score_gain, 1);
        let purple = analysis
            .planner
            .root_actions
            .iter()
            .find(|candidate| {
                candidate.action
                    == Action::Clue {
                        target: hanabi_core::PlayerId::new(3),
                        clue: Clue::Suit(Suit::Purple),
                    }
            })
            .unwrap();
        assert_eq!(
            symbolic_fallback_comparison(candidate, purple, None),
            (Ordering::Greater, ComparisonReason::TeammateClueHandoff)
        );
        assert_eq!(
            symbolic_fallback_comparison(purple, candidate, None),
            (Ordering::Less, ComparisonReason::TeammateClueHandoff)
        );
        assert_eq!(
            best_symbolic_index(&[purple.clone(), candidate.clone()], None),
            Some(1)
        );

        // Evidence ablations of this reviewed position, not invented histories.
        // Unknown cards and unfunded/unfinished continuations cannot justify
        // handing off a clue. Nor does an ordinary discard earn this preference.
        for missing in [
            "certainty",
            "clue",
            "response",
            "funding",
            "scoring",
            "safety",
        ] {
            let incomplete = without_handoff_evidence(candidate, missing);
            assert!(!has_productive_teammate_handoff(&incomplete), "{missing}");
            assert_eq!(
                compare_teammate_handoff(&incomplete, purple),
                Ordering::Equal,
                "{missing}"
            );
        }
        let mut urgent = purple.clone();
        urgent.preference = urgent
            .preference
            .with_policy_tier(ConventionPolicyTier::Required);
        assert_eq!(
            symbolic_fallback_comparison(candidate, &urgent, None),
            (Ordering::Less, ComparisonReason::PolicyTier)
        );
        assert_eq!(analysis.planner.best_action, play);
    }

    #[test]
    fn reviewed_finesse_continuation_outweighs_weaker_clue_handoff() {
        // p4v0s415 T16: user explains that the finesse plays both g2 and g3,
        // whereas green to Bob plays g2 and leaves g3 waiting in hand.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(15).unwrap();
        let analysis = crate::analyze_position(
            &state.view_for(state.current_player()).unwrap(),
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        let action = Action::Clue {
            target: hanabi_core::PlayerId::new(0),
            clue: Clue::Rank(Rank::Four),
        };
        let clue = analysis
            .planner
            .root_actions
            .iter()
            .find(|c| c.action == action)
            .unwrap();
        let play = analysis
            .planner
            .root_actions
            .iter()
            .find(|c| c.action == Action::Play(hanabi_core::CardId::new(17)))
            .unwrap();
        assert!(has_productive_teammate_handoff(play));
        assert!(handoff_loses_committed_progress(play, clue));
        assert_eq!(compare_teammate_handoff(play, clue), Ordering::Equal);
        assert!(
            clue.projection
                .steps
                .iter()
                .any(|s| s.projected.action == Action::Play(hanabi_core::CardId::new(7)))
        );
        assert_eq!(analysis.planner.best_action, action);
        // A second clue buys additional work; it does not prove that the
        // immediate handoff wastes the first clue's continuation.
        let mut extra_clue = clue.clone();
        extra_clue.projection.steps[1].projected.action = action;
        extra_clue.projection.steps[1].consequences.clues_spent = 1;
        assert!(!handoff_loses_committed_progress(play, &extra_clue));
        // A play already realized is not a lost future commitment.
        let mut earlier = play.clone();
        for checkpoint in &mut earlier.projection.checkpoints {
            checkpoint.value.score = 25;
        }
        assert!(!handoff_loses_committed_progress(&earlier, clue));
        // More touched/protected cards alone are not executable progress.
        let mut weaker = clue.clone();
        for checkpoint in &mut weaker.projection.checkpoints {
            checkpoint.value.committed_future_plays = 0;
        }
        assert!(!handoff_loses_committed_progress(play, &weaker));
        assert_eq!(compare_teammate_handoff(play, &weaker), Ordering::Greater);
        // An absent forecast cannot establish that delegating loses work.
        weaker.projection.checkpoints.clear();
        assert!(!handoff_loses_committed_progress(play, &weaker));
    }

    #[test]
    fn reviewed_convention_known_play_earns_teammate_handoff() {
        // The user's teamwork ruling covers literal and convention certainty.
        let cases = [
            (
                include_str!("../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"),
                11,
                18,
                1,
                Clue::Suit(Suit::Blue),
                4,
                false,
            ),
            (
                include_str!("h_group/tests/fixtures/game-p4v0s1-before-turn8-revision.json"),
                17,
                17,
                0,
                Clue::Rank(Rank::Four),
                23,
                true,
            ),
        ];
        for (json, turn, card, target, clue, response, literal) in cases {
            let replay = hanabi_protocol::HanabiLiveReplay::from_json(json).unwrap();
            let state = replay.state_at_turn(turn).unwrap();
            let view = state.view_for(state.current_player()).unwrap();
            let analysis = crate::analyze_position(
                &view,
                SupportedConvention::HGroup(crate::HGroupProfile::Max),
                PlannerConfig {
                    objective: PlanningObjective::PerfectScore,
                    ..PlannerConfig::default()
                },
            )
            .unwrap();
            let action = Action::Play(hanabi_core::CardId::new(card));
            let play = analysis
                .planner
                .root_actions
                .iter()
                .find(|c| c.action == action)
                .unwrap();
            assert_eq!(play.certainly_playable, literal);
            assert_eq!(
                play.projection
                    .steps
                    .iter()
                    .take(3)
                    .map(|s| s.projected.action)
                    .collect::<Vec<_>>(),
                vec![
                    action,
                    Action::Clue {
                        target: hanabi_core::PlayerId::new(target),
                        clue
                    },
                    Action::Play(hanabi_core::CardId::new(response))
                ]
            );
            assert!(has_productive_teammate_handoff(play));
            for missing in [
                "certainty",
                "clue",
                "response",
                "funding",
                "scoring",
                "safety",
            ] {
                assert!(
                    !has_productive_teammate_handoff(&without_handoff_evidence(play, missing)),
                    "{missing}"
                );
            }
            let mut ambiguous = without_handoff_evidence(play, "certainty");
            ambiguous.projection.steps[0].interpreted_identities = Some(crate::IdentitySet::all());
            assert!(!has_productive_teammate_handoff(&ambiguous));
            assert_eq!(analysis.planner.best_action, action);
        }
    }

    #[test]
    fn pending_save_credit_requires_funding_and_never_creates_playable_points() {
        // Arithmetic invariant, not a synthetic convention position.
        let saved = ProjectedPositionValue {
            score: 17,
            secured_future_plays: 4,
            protected_bottom_deck_risks: 6,
            clues: 3,
            ..ProjectedPositionValue::default()
        };
        let deferred = ProjectedPositionValue {
            secured_future_plays: 3,
            protected_bottom_deck_risks: 5,
            exposed_critical_chops: 1,
            clue_demand: 1,
            ..saved
        };
        assert!(deferred.preserves_funded_progress(saved));
        assert!(!deferred.productive_preference(saved));
        for invalid in [
            ProjectedPositionValue {
                clues: 0,
                ..deferred
            },
            ProjectedPositionValue {
                clue_demand: 0,
                ..deferred
            },
            ProjectedPositionValue {
                exposed_critical_chops: 0,
                ..deferred
            },
            ProjectedPositionValue {
                secured_future_plays: 2,
                ..deferred
            },
            ProjectedPositionValue {
                save_pressure: 1,
                ..deferred
            },
        ] {
            assert!(!invalid.preserves_funded_progress(saved), "{invalid:?}");
        }
        assert!(!deferred.preserves_funded_progress(ProjectedPositionValue {
            committed_future_plays: 1,
            ..saved
        }));
    }

    #[test]
    fn reviewed_clandestine_finesse_precedes_ejection_clarification() {
        // User-reviewed p4v0s9 T32: retain the efficient finesse instead of
        // paying to identify b5 and drawing before a fragile Ejection.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s9.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(31).unwrap();
        let analysis = crate::analyze_position(
            &state.view_for(state.current_player()).unwrap(),
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig {
                objective: PlanningObjective::PerfectScore,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        let finesse = Action::Clue {
            target: hanabi_core::PlayerId::new(0),
            clue: Clue::Rank(Rank::Four),
        };
        assert_eq!(analysis.planner.best_action, finesse);
        let a = analysis
            .planner
            .root_actions
            .iter()
            .find(|c| c.action == finesse)
            .unwrap();
        let b = analysis
            .planner
            .root_actions
            .iter()
            .find(|c| c.action == Action::Discard(hanabi_core::CardId::new(14)))
            .unwrap();
        assert!(a.projection_evaluated && b.projection_evaluated);
        assert!(!a.draws_card && b.draws_card);
        assert!(!matches!(
            compare_endpoint_evidence(a, b, &mut None),
            EndpointComparison::PreferRight(_)
        ));
    }

    #[test]
    fn reviewed_ejection_clarification_does_not_spend_extra_tokens() {
        // p4v0s9 T32, reviewed 2026-10-03: the two lines through T39
        // have equal score and commitments. Exactly identifying the saved b5
        // does not justify losing two clues or risking the intervening draw.
        let finesse = ProjectedPositionValue {
            score: 19,
            clues: 3,
            secured_future_plays: 2,
            committed_future_plays: 1,
            identified_future_plays: 1,
            ..ProjectedPositionValue::default()
        };
        let ejection = ProjectedPositionValue {
            clues: 1,
            identified_future_plays: 2,
            ..finesse
        };
        assert!(ejection.productive_preference(finesse));
        assert!(!ejection.preserves_clarification_funding(finesse));
        // Clarification remains useful at equal resources; actual extra work
        // retains precedence when it is funded.
        for control in [
            ProjectedPositionValue {
                clues: 3,
                ..ejection
            },
            ProjectedPositionValue {
                score: 20,
                ..ejection
            },
            ProjectedPositionValue {
                committed_future_plays: 2,
                ..ejection
            },
        ] {
            assert!(control.productive_preference(finesse));
            assert!(control.preserves_clarification_funding(finesse));
        }
    }

    /// User ruling, p4v0s2 #8: Alice's forecast had cluing blue to Cathy a
    /// point ahead of playing her known blue 1 after eleven moves (11 with 2
    /// tokens against 10 with 3 tokens and one committed play). That lead is
    /// only timing. Her red Discharge at #14 lines up one more play than the
    /// blue 1 does, so it is a real gain and stays comparable.
    #[test]
    fn a_clue_that_leads_a_play_only_in_timing_gains_nothing() {
        let clue_first = ProjectedPositionValue {
            score: 11,
            clues: 2,
            ..ProjectedPositionValue::default()
        };
        let play_first = ProjectedPositionValue {
            score: 10,
            clues: 3,
            committed_future_plays: 1,
            ..ProjectedPositionValue::default()
        };
        assert!(clue_first.productive_preference(play_first));
        assert!(clue_first.leads_only_in_timing(play_first));

        let discharge = ProjectedPositionValue {
            score: 7,
            clues: 1,
            committed_future_plays: 3,
            ..ProjectedPositionValue::default()
        };
        let play = ProjectedPositionValue {
            score: 7,
            clues: 3,
            committed_future_plays: 2,
            ..ProjectedPositionValue::default()
        };
        assert!(!discharge.leads_only_in_timing(play));
        // A clue that leaves fewer needed single-copy cards on chops is not
        // merely early.
        assert!(!clue_first.leads_only_in_timing(ProjectedPositionValue {
            exposed_bottom_deck_chops: 1,
            ..play_first
        }));
    }

    #[test]
    fn funded_progress_precedes_surplus_tokens_but_not_required_funding() {
        let productive = ProjectedPositionValue {
            score: 19,
            clues: 2,
            clue_demand: 1,
            ..ProjectedPositionValue::default()
        };
        let discard = ProjectedPositionValue {
            score: 17,
            clues: 4,
            clue_demand: 1,
            ..ProjectedPositionValue::default()
        };
        assert!(productive.productive_preference(discard));
        assert!(
            ProjectedPositionValue {
                clues: 0,
                clue_demand: 0,
                ..productive
            }
            .productive_preference(discard)
        );
        assert!(!discard.productive_preference(productive));
        assert!(!productive.productive_preference(ProjectedPositionValue {
            protected_bottom_deck_risks: 1,
            ..discard
        }));
        assert!(
            !ProjectedPositionValue {
                clues: 0,
                ..productive
            }
            .productive_preference(discard)
        );
        assert!(
            ProjectedPositionValue {
                exposed_critical_chops: 1,
                ..productive
            }
            .productive_preference(discard)
        );
        assert!(
            !ProjectedPositionValue {
                exposed_critical_chops: 1,
                clues: 0,
                ..productive
            }
            .productive_preference(discard)
        );
        assert!(
            !ProjectedPositionValue {
                exposed_critical_chops: 2,
                ..productive
            }
            .productive_preference(discard)
        );
        assert!(
            !ProjectedPositionValue {
                secured_future_plays: 2,
                ..discard
            }
            .productive_preference(discard)
        );
        assert!(
            !ProjectedPositionValue {
                finesse_opportunities: 2,
                ..discard
            }
            .productive_preference(discard)
        );
    }

    #[test]
    fn save_pressure_cannot_reward_leaving_a_critical_chop_exposed() {
        let saved = ProjectedPositionValue {
            save_pressure: 1,
            ..ProjectedPositionValue::default()
        };
        let exposed = ProjectedPositionValue {
            exposed_critical_chops: 1,
            ..ProjectedPositionValue::default()
        };
        assert_eq!(compare_save_pressure(saved, exposed), Ordering::Equal);
        assert_eq!(compare_save_pressure(exposed, saved), Ordering::Equal);
        let equally_protected = ProjectedPositionValue::default();
        assert_eq!(
            compare_save_pressure(equally_protected, saved),
            Ordering::Greater
        );
        assert_eq!(
            compare_save_pressure(saved, equally_protected),
            Ordering::Less
        );
    }

    #[test]
    fn reviewed_turn_fourteen_preserves_known_card_over_speculative_discard() {
        // User-reviewed p4v0s1 turn 14: green protects p4. At future
        // efficiency 0.71 there is no need to sacrifice it for red's extra
        // efficiency. Analyze only Bob's view, not future deck identities.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "h_group/tests/fixtures/game-p4v0s1-before-turn18-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(13).unwrap();
        let analysis = crate::analyze_position(
            &state.view_for(state.current_player()).unwrap(),
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig::default(),
        )
        .unwrap();
        let clue = |suit| Action::Clue {
            target: hanabi_core::PlayerId::new(3),
            clue: hanabi_core::Clue::Suit(suit),
        };
        let candidate = |suit| {
            analysis
                .planner
                .root_actions
                .iter()
                .find(|c| c.action == clue(suit))
                .unwrap()
        };
        let red = candidate(hanabi_core::Suit::Red);
        let green = candidate(hanabi_core::Suit::Green);
        assert!(red.projection.steps.iter().any(|step| {
            step.projected.action == Action::Discard(hanabi_core::CardId::new(12))
                && step.consequences.bottom_deck_risk.is_some()
        }));
        assert_eq!(green.projection.maximum_bottom_deck_risks(), 0);
        assert_eq!(compare_bottom_deck_risks(red, green), Ordering::Greater);
        assert_eq!(compare_bottom_deck_risks(green, red), Ordering::Less);
        assert_eq!(analysis.planner.best_action, clue(hanabi_core::Suit::Green));
    }

    #[test]
    fn a_chosen_discard_is_no_loss_against_a_line_that_only_postpones_it() {
        // p4v0s2 #6: in the fixture Bob clues blue to Donald (a 5 Color
        // Ejection). Twelve actions on, Alice discards her yellow 4 with a
        // clue token in hand. The 5 Save line stops at the same point with
        // that yellow 4 still on her chop and no clue tokens, so it has not
        // avoided the risk. The control is p4v0s1 #14 above, where the
        // discard is forced by an empty clue bank.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(5).unwrap();
        let analysis = crate::analyze_position(
            &state.view_for(state.current_player()).unwrap(),
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig::default(),
        )
        .unwrap();
        let donald = hanabi_core::PlayerId::new(3);
        let candidate = |clue| {
            analysis
                .planner
                .root_actions
                .iter()
                .find(|c| {
                    c.action
                        == Action::Clue {
                            target: donald,
                            clue,
                        }
                })
                .unwrap()
        };
        let blue = candidate(hanabi_core::Clue::Suit(hanabi_core::Suit::Blue));
        let five = candidate(hanabi_core::Clue::Rank(hanabi_core::Rank::Five));
        assert_eq!(compare_bottom_deck_risks(blue, five), Ordering::Equal);
        assert_eq!(compare_bottom_deck_risks(five, blue), Ordering::Equal);
        assert_eq!(analysis.planner.best_action, blue.action);
    }

    #[test]
    fn which_chop_cards_are_exposed_is_not_a_difference_in_value() {
        // The frontier value names the exposed chop cards so a postponed
        // discard can be recognized. Two positions that expose different
        // cards but agree on every count are equally good: neither may
        // "dominate" the other (p4v0s2 #8 flipped from the fixture's purple
        // to blue to Alice when the names counted as a difference).
        let mut one = ProjectedPositionValue {
            exposed_bottom_deck_chops: 1,
            ..ProjectedPositionValue::default()
        };
        let mut other = one;
        one.exposed_bottom_deck_chop_cards
            .insert(hanabi_core::CardId::new(2));
        other
            .exposed_bottom_deck_chop_cards
            .insert(hanabi_core::CardId::new(7));
        assert_eq!(one, other);
        assert!(!one.dominates(other) && !other.dominates(one));
        assert!(
            one.exposed_bottom_deck_chop_cards
                .contains(hanabi_core::CardId::new(2))
        );
        assert!(
            !one.exposed_bottom_deck_chop_cards
                .contains(hanabi_core::CardId::new(7))
        );
    }

    #[test]
    fn reviewed_turn_eleven_optional_future_discard_does_not_cancel_immediate_risk() {
        // User-reviewed p4v0s1 turn 11: Cathy risks an unknown card now;
        // Donald's later unknown discard remains optional with a clue left.
        // No hidden hand identity or deck order is supplied to planning.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "h_group/tests/fixtures/game-p4v0s1-before-turn18-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(10).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let analysis = crate::analyze_position(
            &view,
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig::default(),
        )
        .unwrap();
        assert!(
            analysis
                .information
                .deductions()
                .possible_identities(hanabi_core::CardId::new(9))
                .unwrap()
                .contains(hanabi_core::Card::new(
                    hanabi_core::Suit::Green,
                    hanabi_core::Rank::Three
                ))
        );
        let discard = analysis
            .planner
            .root_actions
            .iter()
            .find(|c| c.action == Action::Discard(hanabi_core::CardId::new(9)))
            .unwrap();
        let stall_action = Action::Clue {
            target: hanabi_core::PlayerId::new(1),
            clue: hanabi_core::Clue::Rank(hanabi_core::Rank::Five),
        };
        let stall = analysis
            .planner
            .root_actions
            .iter()
            .find(|c| c.action == stall_action)
            .unwrap();
        assert_eq!(discard.projection.steps, []);
        assert!(
            discard
                .projection
                .unresolved_discard
                .unwrap()
                .bottom_deck_risk
        );
        assert_eq!(stall.projection.resources.tokens, 1);
        let future = stall.projection.unresolved_discard.unwrap();
        assert!(future.bottom_deck_risk);
        assert!(!future.required_protection);
        assert_eq!(compare_bottom_deck_risks(discard, stall), Ordering::Greater);
        assert_eq!(compare_bottom_deck_risks(stall, discard), Ordering::Less);
        assert_eq!(analysis.planner.best_action, stall_action);
        // This distinction must not erase a required future sacrifice or a
        // discard selected at a frontier where no clue token remains.
        let mut required = stall.clone();
        required
            .projection
            .unresolved_discard
            .as_mut()
            .unwrap()
            .required_protection = true;
        assert_eq!(
            compare_bottom_deck_risks(discard, &required),
            Ordering::Equal
        );
        let mut no_token = stall.clone();
        no_token.projection.resources.tokens = 0;
        assert_eq!(
            compare_bottom_deck_risks(discard, &no_token),
            Ordering::Equal
        );
    }

    #[test]
    fn held_card_development_cannot_buy_away_realized_progress() {
        // Comparator invariant, not an invented convention history.
        let played = ProjectedPositionValue {
            score: 3,
            secured_future_plays: 2,
            clues: 5,
            clue_demand: 1,
            ..Default::default()
        };
        let queued = ProjectedPositionValue {
            score: 2,
            secured_future_plays: 4,
            clues: 4,
            ..played
        };
        assert!(!queued.developed_points_preference(played));
        assert!(!played.developed_points_preference(queued));
        // Once actual plays catch up, additional secured cards still matter.
        assert!(ProjectedPositionValue { score: 3, ..queued }.developed_points_preference(played));
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn delayed_known_bdr_is_not_avoidance_at_the_shared_cutoff() {
        // Comparison invariant, not an invented convention/strategy history.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(1).unwrap();
        let d = LogicalDeductions::new(state.view_for(state.current_player()).unwrap()).unwrap();
        let mut early = symbolic_evaluation(
            &d,
            ConventionAction {
                action: Action::Discard(hanabi_core::CardId::new(4)),
                preference: crate::ActionPreference::new(0, false),
                reason: crate::ConventionActionReason::Fallback,
            },
        );
        let mut delayed = early.clone();
        let risk = crate::PlanStep {
            interpreted_identities: None,
            turn: 1,
            projected: crate::ProjectedAction {
                actor: state.current_player(),
                action: early.action,
            },
            depends_on: None,
            consequences: crate::ProjectedConsequences {
                bottom_deck_risk: Some(hanabi_core::Card::new(
                    hanabi_core::Suit::Red,
                    hanabi_core::Rank::Four,
                )),
                ..Default::default()
            },
        };
        early.projection.steps = vec![risk];
        early.projection.checkpoints = vec![RotationCheckpoint {
            actions: 1,
            discards: 1,
            value: ProjectedPositionValue::default(),
        }];
        delayed.projection.steps = vec![
            crate::PlanStep {
                consequences: crate::ProjectedConsequences::default(),
                ..risk
            },
            risk,
        ];
        delayed.projection.checkpoints = vec![RotationCheckpoint {
            actions: 2,
            discards: 1,
            value: ProjectedPositionValue::default(),
        }];
        assert_eq!(compare_bottom_deck_risks(&early, &delayed), Ordering::Equal);
        assert_eq!(compare_bottom_deck_risks(&delayed, &early), Ordering::Equal);
        // Both forecasts contain a loss, but the shorter one reaches it
        // first. Better resources before that loss cannot certify dominance.
        let mut resource_rich = early.clone();
        let mut safer_prefix = delayed.clone();
        resource_rich.symbolic_line.actions = 1;
        safer_prefix.symbolic_line.actions = 2;
        resource_rich.projection.checkpoints[0].value.score = 1;
        safer_prefix.projection.checkpoints.insert(
            0,
            RotationCheckpoint {
                actions: 1,
                discards: 0,
                value: ProjectedPositionValue::default(),
            },
        );
        assert_eq!(
            compare_endpoint_evidence(&resource_rich, &safer_prefix, &mut None),
            EndpointComparison::PreferLeft(ComparisonReason::FundedProgress)
        );
        assert_eq!(
            compare_endpoints(&resource_rich, &safer_prefix),
            EndpointComparison::Incomparable
        );
        assert_eq!(
            compare_endpoints(&safer_prefix, &resource_rich),
            EndpointComparison::Incomparable
        );
        // Reaching an unresolved discard sooner is not a recorded loss.
        // Both continuations assess the same possible BDR; its later arrival
        // must not erase already demonstrated progress (p4v0s1 turn 23).
        let mut uncertain_early = resource_rich.clone();
        let mut uncertain_later = safer_prefix.clone();
        let (_, unknown) = crate::h_group::symbolic_line::project_leaf_projection(
            d.view(),
            crate::HGroupProfile::Max,
            early.action,
            &crate::AnalysisControl::default(),
        )
        .unwrap();
        for candidate in [&mut uncertain_early, &mut uncertain_later] {
            for step in &mut candidate.projection.steps {
                step.consequences.bottom_deck_risk = None;
            }
            candidate.projection.unresolved_discard = unknown.unresolved_discard;
            let discard = candidate.projection.unresolved_discard.as_mut().unwrap();
            discard.bottom_deck_risk = true;
            discard.required_protection = false;
            discard.strategically_selected = true;
        }
        assert_eq!(
            compare_endpoints(&uncertain_early, &uncertain_later),
            EndpointComparison::PreferLeft(ComparisonReason::FundedProgress)
        );
        delayed.projection.steps[1].consequences.bottom_deck_risk = None;
        delayed.projection.checkpoints[0].value.exposed_chop_quality =
            crate::SecuredCardQuality::from_cards([
                crate::future_card_quality::FutureCardQuality {
                    rank: hanabi_core::Rank::Three,
                    missing_predecessors: 2,
                    visible_successor: false,
                },
            ]);
        delayed.symbolic_line.position_value = Some(delayed.projection.checkpoints[0].value);
        assert_eq!(
            compare_bottom_deck_risks(&early, &delayed),
            Ordering::Equal,
            "stopping before a newly exposed chop is discarded does not remove its risk"
        );
        delayed.projection.checkpoints[0].value.exposed_chop_quality =
            crate::SecuredCardQuality::default();
        delayed.symbolic_line.position_value = Some(delayed.projection.checkpoints[0].value);
        delayed.projection.frontier = crate::PlanFrontier::Terminal;
        assert_eq!(
            compare_bottom_deck_risks(&early, &delayed),
            Ordering::Greater
        );
        early.projection.checkpoints[0].actions = 0;
        early.projection.steps[0].consequences.bottom_deck_risk = None;
        delayed.projection.steps[1].consequences.bottom_deck_risk =
            risk.consequences.bottom_deck_risk;
        assert_eq!(
            compare_bottom_deck_risks(&early, &delayed),
            Ordering::Equal,
            "a longer speculative tail alone must not penalize a candidate"
        );
        assert!(
            unknown
                .unresolved_discard
                .is_some_and(|discard| discard.bottom_deck_risk)
        );
        delayed.projection = unknown;
        early.projection.frontier = crate::PlanFrontier::Terminal;
        assert_eq!(
            compare_bottom_deck_risks(&early, &delayed),
            Ordering::Less,
            "preserve risk at an unresolved discard inside the shared prefix"
        );
    }

    /// User review of p4v0s2 #40 (pre-#39-revision fixture): Donald's
    /// discard of an unseen card still wins in every revealed-identity branch
    /// and finishes at #46, a turn before cluing green first (#47).
    #[test]
    fn a_sooner_certain_perfect_finish_beats_a_later_one() {
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "h_group/tests/fixtures/game-p4v0s2-before-turn39-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(39).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let project = |root| {
            crate::h_group::project_h_group_projection(
                &view,
                crate::HGroupProfile::Max,
                root,
                8,
                &crate::AnalysisControl::default(),
            )
            .unwrap()
            .1
        };
        let discard = project(Action::Discard(hanabi_core::CardId::new(21)));
        let green = project(Action::Clue {
            target: hanabi_core::PlayerId::new(1),
            clue: Clue::Suit(hanabi_core::Suit::Green),
        });
        let [_, ..] = discard.discard_branches.as_slice() else {
            panic!("the unseen discard branches on its identity");
        };
        assert_eq!(perfect_finish_actions(&discard), Some(7));
        assert_eq!(perfect_finish_actions(&green), Some(8));
    }

    #[test]
    fn unfinished_sibling_does_not_erase_a_witnessed_conditional_loss() {
        // Algorithm invariant, not a synthetic convention ruling.
        let step = crate::PlanStep {
            interpreted_identities: None,
            turn: 0,
            projected: crate::ProjectedAction {
                actor: hanabi_core::PlayerId::new(0),
                action: Action::Discard(hanabi_core::CardId::new(0)),
            },
            depends_on: None,
            consequences: crate::ProjectedConsequences::default(),
        };
        let mut safe = ProjectionEvidence {
            steps: vec![step, step],
            checkpoints: vec![RotationCheckpoint {
                actions: 2,
                discards: 0,
                value: ProjectedPositionValue::default(),
            }],
            ..ProjectionEvidence::default()
        };
        let mut short = safe.clone();
        short.steps.truncate(1);
        short.checkpoints[0].actions = 1;
        let mut loss = safe.clone();
        loss.steps[1].consequences.save_principle_violation =
            Some(crate::SavePrincipleViolation::UniqueTwo);
        let mut branched = short.clone();
        for continuation in [short.clone(), loss] {
            branched.private_branches.push(crate::PrivateHandBranch {
                turn: 0,
                actor: hanabi_core::PlayerId::new(0),
                assignments: Vec::new(),
                continuation,
            });
        }
        assert_eq!(branched.common_horizon(), 1);
        assert_eq!(compare_save_histories(&branched, &safe), Ordering::Greater);
        assert_eq!(compare_save_histories(&safe, &branched), Ordering::Less);
        assert_eq!(compare_save_histories(&branched, &short), Ordering::Equal);
        safe.steps[1].consequences.save_principle_violation =
            Some(crate::SavePrincipleViolation::UniqueTwo);
        assert_eq!(compare_save_histories(&branched, &safe), Ordering::Equal);
    }

    #[test]
    fn save_violation_cannot_be_outvoted_by_priority_or_a_trimmed_summary() {
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "h_group/tests/fixtures/game-p4v0s3-before-turn1-purple-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(13).unwrap();
        let d = LogicalDeductions::new(state.view_for(state.current_player()).unwrap()).unwrap();
        let safe = symbolic_evaluation(
            &d,
            ConventionAction {
                action: Action::Clue {
                    target: hanabi_core::PlayerId::new(2),
                    clue: Clue::Suit(hanabi_core::Suit::Green),
                },
                preference: crate::ActionPreference::new(1, false),
                reason: crate::ConventionActionReason::Fallback,
            },
        );
        let mut unsafe_line = safe.clone();
        unsafe_line.action = Action::Clue {
            target: hanabi_core::PlayerId::new(2),
            clue: Clue::Rank(hanabi_core::Rank::Two),
        };
        unsafe_line.preference = crate::ActionPreference::new(9999, false);
        // Algorithm invariant: this tail lies beyond the aggregate summary.
        unsafe_line.projection.steps.push(crate::PlanStep {
            interpreted_identities: None,
            turn: 14,
            projected: crate::ProjectedAction {
                actor: hanabi_core::PlayerId::new(2),
                action: Action::Discard(hanabi_core::CardId::new(10)),
            },
            depends_on: None,
            consequences: crate::ProjectedConsequences {
                save_principle_violation: Some(
                    crate::SavePrincipleViolation::UniqueDelayedPlayable,
                ),
                ..Default::default()
            },
        });
        assert_eq!(best_symbolic_index(&[safe, unsafe_line], None), Some(0));
    }

    #[test]
    fn completed_plan_token_reserve_requires_all_points_and_unblocked_plays() {
        let mut value = ProjectedPositionValue {
            score: 23,
            secured_future_plays: 2,
            clue_demand: 1,
            ..ProjectedPositionValue::default()
        };
        assert_eq!(value.funded_completion_reserve(4), Some(6));
        value.score -= 1;
        assert_eq!(value.funded_completion_reserve(4), None);
        value.score += 1;
        value.blocked_clued_cards = 1;
        assert_eq!(value.funded_completion_reserve(4), None);
    }

    #[test]
    fn additional_protection_cannot_hide_preexisting_congestion_or_token_cost() {
        let exposed = ProjectedPositionValue {
            score: 19,
            clues: 4,
            exposed_critical_chops: 1,
            blocked_clued_cards: 3,
            secured_future_plays: 3,
            protected_bottom_deck_risks: 3,
            ..ProjectedPositionValue::default()
        };
        let mut protected = ProjectedPositionValue {
            exposed_critical_chops: 0,
            blocked_clued_cards: 4,
            secured_future_plays: 4,
            protected_bottom_deck_risks: 4,
            ..exposed
        };
        assert!(protected.protection_development_preference(exposed));
        protected.blocked_clued_cards += 1;
        assert!(!protected.protection_development_preference(exposed));
        protected.blocked_clued_cards -= 1;
        protected.clues -= 1;
        assert!(!protected.protection_development_preference(exposed));
    }

    #[test]
    fn rotation_development_preserves_resources_and_separates_opportunity_from_proof() {
        let efficient = ProjectedPositionValue {
            score: 10,
            secured_future_plays: 4,
            clues: 1,
            clue_demand: 1,
            ..ProjectedPositionValue::default()
        };
        let mut extra_discard = efficient;
        extra_discard.clues = 2;
        assert!(efficient.development_preference(extra_discard, 1, 2));
        extra_discard.clue_demand = 2;
        assert!(!efficient.development_preference(extra_discard, 1, 2));
        let mut opportunity = efficient;
        opportunity.playable_finesse_opportunities = 1;
        assert!(
            !opportunity.dominates(efficient),
            "an option is not a secured point"
        );
        assert!(!efficient.dominates(opportunity));
        opportunity.score -= 1;
        assert!(!opportunity.development_preference(efficient, 1, 2));
    }

    #[test]
    fn conditional_opportunities_cannot_spend_needed_tokens_or_known_progress() {
        let opportunity = ProjectedPositionValue {
            clues: 2,
            clue_demand: 1,
            conditional_successors: 1,
            ..ProjectedPositionValue::default()
        };
        let mut refund = ProjectedPositionValue {
            clues: 3,
            clue_demand: 1,
            ..ProjectedPositionValue::default()
        };
        assert_eq!(
            opportunity.conditional_continuation_preference(refund),
            Some(true)
        );
        assert_eq!(
            refund.conditional_continuation_preference(opportunity),
            Some(false)
        );
        refund.clue_demand = 3;
        assert_eq!(
            opportunity.conditional_continuation_preference(refund),
            None
        );
        assert!(refund.dominates(opportunity));
        refund.clue_demand = 1;
        refund.score = 1;
        assert_eq!(
            opportunity.conditional_continuation_preference(refund),
            None
        );
        assert!(refund.dominates(opportunity));
    }
    use crate::SupportedConvention;
    use hanabi_core::{PlayerId, standard_deck};

    #[test]
    fn partial_endpoint_pruning_preserves_the_reviewed_yellow_clue() {
        // Reviewed p4v0s415 turn 26: y4 gives Cathy a y5 continuation.
        // A partial b5 endpoint's extra token must not eliminate y4 and
        // thereby hand the decision to an unprojected discard.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(25).unwrap();
        let information =
            InformationSet::new(&state.view_for(state.current_player()).unwrap()).unwrap();
        let result = plan_move(
            &information,
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig::default(),
        )
        .unwrap();
        let yellow = Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Suit(Suit::Yellow),
        };
        let blue = Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Suit(Suit::Blue),
        };
        assert_eq!(result.best_action, yellow);
        // Since committed future plays are counted separately (reviewed
        // p4v0s9 turn 10), y4's established y5 continuation also wins the
        // pair directly, so the partial b5 endpoint's extra token cannot
        // eliminate it. (This pair originally preferred blue and reached
        // yellow only through cycle handling.)
        let pair = result
            .root_actions
            .iter()
            .filter(|candidate| candidate.action == yellow || candidate.action == blue)
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(
            pair[best_symbolic_index(&pair, None).unwrap()].action,
            yellow
        );
        // Algorithmic invariants: this cycle resolves to the reviewed winner,
        // independently of enumeration order or removal of its blue member.
        let mut candidates = result.root_actions.clone();
        candidates.retain(|candidate| candidate.action != blue);
        assert_eq!(
            candidates[best_symbolic_index(&candidates, None).unwrap()].action,
            yellow
        );
        candidates = result.root_actions;
        candidates.reverse();
        assert_eq!(
            candidates[best_symbolic_index(&candidates, None).unwrap()].action,
            yellow
        );
    }

    #[test]
    fn reviewed_two_for_one_beats_a_speculative_finesse_tiebreaker() {
        // User-reviewed p4v0s1 turn 3: blue to Bob is a 2-for-1;
        // 1s to Alice is a 1-for-1 with a speculative future y2 finesse.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "h_group/tests/fixtures/game-p4v0s1-before-turn18-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(2).unwrap();
        let information =
            InformationSet::new(&state.view_for(state.current_player()).unwrap()).unwrap();
        let result = plan_move(
            &information,
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig::default(),
        )
        .unwrap();
        let blue = Action::Clue {
            target: PlayerId::new(1),
            clue: Clue::Suit(Suit::Blue),
        };
        let ones = Action::Clue {
            target: PlayerId::new(0),
            clue: Clue::Rank(Rank::One),
        };
        assert_eq!(result.best_action, blue);
        let blue = result
            .root_actions
            .iter()
            .find(|c| c.action == blue)
            .unwrap();
        let ones = result
            .root_actions
            .iter()
            .find(|c| c.action == ones)
            .unwrap();
        assert_eq!(blue.newly_touched, 2);
        assert_eq!(ones.newly_touched, 1);
        let b = blue.symbolic_line.position_value.unwrap();
        let o = ones.symbolic_line.position_value.unwrap();
        assert_eq!(
            b.without_speculative_finesse(),
            o.without_speculative_finesse()
        );
        assert!(o.finesse_opportunities > b.finesse_opportunities);
        assert!(!o.dominates(b));
        assert!(!b.dominates(o));

        // Algorithmic ordering check, not a changed replay expectation:
        // on a true priority tie the opportunity may decide the result.
        let mut tied = [blue.clone(), ones.clone()];
        tied[1].preference = tied[0].preference;
        assert_eq!(best_symbolic_index(&tied, None), Some(1));
        tied[1].symbolic_line.position_value.as_mut().unwrap().clues -= 1;
        assert_eq!(best_symbolic_index(&tied, None), Some(0));
    }

    #[test]
    fn every_reviewed_root_is_projected_despite_unequal_priorities() {
        fn check_branches(evidence: &crate::ProjectionEvidence) {
            for branch in evidence.branches() {
                assert!(branch.steps.starts_with(&evidence.steps));
                assert!(branch.resources.unfunded_turn.is_none());
                check_branches(branch);
            }
        }

        // p4v0s2 turn 8 reproduces the old unique-best projection bypass.
        // This asserts planner mechanics, not that the Save is optimal.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(7).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let information = InformationSet::new(&view).unwrap();
        let result = plan_move(
            &information,
            SupportedConvention::HGroup(crate::HGroupProfile::Max),
            PlannerConfig::default(),
        )
        .unwrap();
        assert!(result.root_actions.len() >= 3);
        // Algorithmic contracts on real candidates: ordering and legacy
        // diagnostic numbers cannot change the semantic decision.
        let (selected, comparisons) = compare_symbolic_candidates(&result.root_actions, None);
        let selected_action = result.root_actions[selected.unwrap()].action;
        assert_eq!(
            comparisons.len(),
            result.root_actions.len() * (result.root_actions.len() - 1) / 2
        );
        for offset in 0..result.root_actions.len() {
            let mut reordered = result.root_actions.clone();
            reordered.rotate_left(offset);
            reordered.reverse();
            let (index, _) = compare_symbolic_candidates(&reordered, None);
            assert_eq!(reordered[index.unwrap()].action, selected_action);
        }
        for root in &result.root_actions {
            // Branching evidence stores the pre-branch prefix at its root.
            // The summary may additionally include actions common to every
            // child; it must not count a branch-specific continuation.
            let common_steps = if let Some(first) = root.projection.clue_branches.first() {
                first
                    .continuation
                    .steps
                    .iter()
                    .enumerate()
                    .take_while(|(index, step)| {
                        root.projection
                            .clue_branches
                            .iter()
                            .all(|branch| branch.continuation.steps.get(*index) == Some(*step))
                    })
                    .count()
            } else {
                root.projection.steps.len()
            };
            assert_eq!(common_steps, usize::from(root.symbolic_line.actions));
            assert!(root.projection.resources.unfunded_turn.is_none());
            check_branches(&root.projection);
        }
        let mut incomparable = result.root_actions[0].clone();
        incomparable.symbolic_line.actions = incomparable.symbolic_line.actions.saturating_add(1);
        assert_eq!(
            compare_endpoints(&result.root_actions[0], &incomparable),
            EndpointComparison::Incomparable
        );
        assert!(
            result
                .root_actions
                .iter()
                .all(|root| root.symbolic_line.actions > 0)
        );
        assert!(
            result
                .root_actions
                .iter()
                .any(|root| root.symbolic_line.actions > 1)
        );
        let mut alternatives = vec![result.root_actions[0].clone(); 2];
        alternatives[0].preference = crate::ActionPreference::new(1000, false);
        alternatives[0].symbolic_line.strikes = 1;
        alternatives[1].preference = crate::ActionPreference::new(1, false);
        alternatives[1].symbolic_line.strikes = 0;
        assert_eq!(
            best_symbolic_index(&alternatives, None),
            Some(1),
            "a larger heuristic must not hide a projected misplay"
        );
    }

    #[test]
    fn opening_planning_is_deterministic_and_symbolic() {
        let state = FullState::new_standard(2, standard_deck()).unwrap();
        let information = InformationSet::new(&state.view_for(PlayerId::new(0)).unwrap()).unwrap();
        let first = plan_move(
            &information,
            SupportedConvention::None,
            PlannerConfig::default(),
        )
        .unwrap();
        let second = plan_move(
            &information,
            SupportedConvention::None,
            PlannerConfig::default(),
        )
        .unwrap();
        assert_eq!(first, second);
        assert_eq!(first.phase, PlannerPhase::Symbolic);
        assert!(!first.world_count.is_exact());
        assert_eq!(first.best_action, Action::Play(hanabi_core::CardId::new(4)));
    }

    #[test]
    fn forced_continuation_is_the_only_planning_candidate() {
        let first = Action::Play(hanabi_core::CardId::new(0));
        let forced = Action::Play(hanabi_core::CardId::new(1));
        let analysis = ConventionAnalysis {
            actions: vec![
                ConventionAction {
                    action: first,
                    preference: crate::ActionPreference::new(900, false),
                    reason: crate::ConventionActionReason::PromisedPlay,
                },
                ConventionAction {
                    action: forced,
                    preference: crate::ActionPreference::new(400, false)
                        .with_policy_tier(ConventionPolicyTier::Required),
                    reason: crate::ConventionActionReason::PromisedPlay,
                },
            ],
            forced_action: Some(forced),
            ..ConventionAnalysis::default()
        };

        assert_eq!(
            planning_candidates(&analysis).as_ref(),
            &[ConventionAction {
                action: forced,
                preference: crate::ActionPreference::new(400, false)
                    .with_policy_tier(ConventionPolicyTier::Required),
                reason: crate::ConventionActionReason::PromisedPlay,
            }]
        );
    }

    #[test]
    fn required_policy_tier_outweighs_a_larger_heuristic_number() {
        let state = FullState::new_standard(2, standard_deck()).unwrap();
        let deductions = LogicalDeductions::new(state.view_for(PlayerId::new(0)).unwrap()).unwrap();
        let legal = deductions.view().legal_actions();
        let low_required = ConventionAction {
            action: legal[0],
            preference: crate::ActionPreference::new(1, false)
                .with_policy_tier(ConventionPolicyTier::Required),
            reason: crate::ConventionActionReason::PromisedPlay,
        };
        let high_admitted = ConventionAction {
            action: legal[1],
            preference: crate::ActionPreference::new(10_000, false),
            reason: crate::ConventionActionReason::OtherClue,
        };
        let evaluations = [
            symbolic_evaluation(&deductions, low_required),
            symbolic_evaluation(&deductions, high_admitted),
        ];

        assert_eq!(best_symbolic_index(&evaluations, None), Some(0));
    }

    #[test]
    fn exact_solver_compiles_each_public_observation_once() {
        let state = FullState::new_standard(2, standard_deck()).unwrap();
        let view = state.view_for(PlayerId::new(0)).unwrap();
        let mut cache = ConventionAnalysisCache::default();

        cache
            .compile(view.clone(), SupportedConvention::None)
            .unwrap();
        cache.compile(view, SupportedConvention::None).unwrap();

        assert_eq!(cache.compilations, 1);
        assert_eq!(cache.entries.len(), 1);
    }

    #[test]
    fn exact_solver_respects_observation_groups() {
        let mut state = FullState::new_standard(2, standard_deck()).unwrap();
        while state.deck_size() > 0 && !state.is_terminal() {
            let playable = state
                .hand(state.current_player())
                .unwrap()
                .iter()
                .find(|card| {
                    let identity = state.card(**card).unwrap();
                    identity.rank.number()
                        == u8::try_from(state.play_stacks()[identity.suit.index()].len()).unwrap()
                            + 1
                });
            let action = playable.map_or_else(
                || {
                    state
                        .legal_actions()
                        .into_iter()
                        .find(|action| matches!(action, Action::Discard(_)))
                        .unwrap_or_else(|| {
                            state
                                .legal_actions()
                                .into_iter()
                                .find(|action| matches!(action, Action::Clue { .. }))
                                .unwrap()
                        })
                },
                |card| Action::Play(*card),
            );
            state.apply(action).unwrap();
        }
        assert!(!state.is_terminal());
        let information =
            InformationSet::new(&state.view_for(state.current_player()).unwrap()).unwrap();
        let result = plan_move(
            &information,
            SupportedConvention::None,
            PlannerConfig {
                objective: PlanningObjective::ExpectedScore,
                exact_world_limit: 100_000,
                exact_node_limit: 1_000_000,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        assert_eq!(result.phase, PlannerPhase::Exact);
        assert!(result.world_count.is_exact());
        let best = result
            .root_actions
            .iter()
            .find(|evaluation| evaluation.action == result.best_action)
            .unwrap()
            .exact
            .unwrap();
        if result
            .root_actions
            .iter()
            .any(|evaluation| evaluation.exact.is_none())
        {
            let worlds = information
                .collect_worlds_after_count(
                    &crate::BeliefConstraints::default(),
                    usize::try_from(result.world_count.worlds()).unwrap(),
                    &crate::AnalysisControl::default(),
                )
                .unwrap();
            assert_eq!(
                best,
                exact_value_upper_bound(&worlds),
                "unsearched roots require a proven global bound"
            );
        }
        let mut forced = SupportedConvention::None.analyze(information.deductions());
        forced.actions.truncate(1);
        let only_action = forced.actions[0].action;
        forced.preferred_action = Some(only_action);
        let single = plan_move_with_analysis(
            &information,
            SupportedConvention::None,
            &forced,
            PlannerConfig {
                exact_world_limit: 100_000,
                exact_node_limit: 1_000_000,
                ..PlannerConfig::default()
            },
        )
        .unwrap();
        assert_eq!(single.best_action, only_action);
        assert!(single.world_count.is_exact());
        assert_eq!(
            single.exact_nodes, 0,
            "a forced action needs no continuation search"
        );
        assert_eq!(single.phase, PlannerPhase::Symbolic);
    }
}
