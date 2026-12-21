//! The planner's public configuration, result, and comparison types.

use core::{cmp::Ordering, fmt, str::FromStr};

use hanabi_core::{Action, RuleError};

use crate::{EnumerateWorldsError, InformationSetError, WorldCount};

use super::position_value::ProjectedPositionValue;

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

/// Deterministic belief-state planner configuration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlannerConfig {
    pub objective: PlanningObjective,
    /// Maximum complete identity worlds admitted to the exact endgame.
    pub exact_world_limit: u64,
    /// Maximum observation-group/action nodes admitted to an exact solve.
    pub exact_node_limit: u64,
    /// Total move-calculation budget, including inference; capped at
    /// `budget::MAX_MOVE_TIME`: two minutes natively, 30 minutes in the
    /// browser build and in unit tests.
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
#[derive(Clone, Copy, Debug, Default, PartialEq)]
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

    pub(super) fn add(&mut self, other: Self) {
        self.worlds += other.worlds;
        self.perfect_worlds += other.perfect_worlds;
        self.score_sum += other.score_sum;
        self.strikeout_worlds += other.strikeout_worlds;
        self.score_ceiling_sum += other.score_ceiling_sum;
    }

    pub(super) fn compare(self, other: Self, objective: PlanningObjective) -> Ordering {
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
#[expect(clippy::struct_excessive_bools)] // Independent card facts and evaluation availability.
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
    pub(super) fn compare(self, other: Self) -> Ordering {
        other
            .strikes
            .cmp(&self.strikes)
            .then_with(|| self.score_gain.cmp(&other.score_gain))
            .then_with(|| self.net_clues().cmp(&other.net_clues()))
            .then_with(|| other.discards.cmp(&self.discards))
            .then_with(|| self.actions.cmp(&other.actions))
    }

    pub(super) fn net_clues(self) -> i16 {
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
    pub(super) const fn from_ordering(
        ordering: Ordering,
        reason: ComparisonReason,
    ) -> Option<Self> {
        match ordering {
            Ordering::Greater => Some(Self::PreferLeft(reason)),
            Ordering::Less => Some(Self::PreferRight(reason)),
            Ordering::Equal => None,
        }
    }

    /// The left line when `left` holds, otherwise the right line when
    /// `right` holds. `right` is evaluated only when `left` fails.
    pub(super) fn prefer(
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

#[expect(clippy::cast_precision_loss)]
pub(super) fn ratio(numerator: u64, denominator: u64) -> f64 {
    if denominator == 0 {
        0.0
    } else {
        numerator as f64 / denominator as f64
    }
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
