//! Hidden-information modeling and deterministic planning for Hanabi.

mod analysis;
mod diagnostics;
pub use diagnostics::{
    CapturedEvidence, ClueMeaningRecord, ProjectedDecision, SecuredCard, SecuredCardsRecord,
    capture_decisions, capture_evidence,
};
mod budget;
mod control;
pub use control::{AnalysisControl, AnalysisStopped, CancellationToken};
mod baseline;
mod convention;
mod future_card_quality;
pub use future_card_quality::SecuredCardQuality;
mod h_group;
mod information_set;
mod planner;
#[cfg(test)]
mod test_profile;

pub use analysis::{
    AnalyzePositionError, PositionAnalysis, analyze_position, analyze_position_with_control,
};
pub use baseline::{CardAssessment, ConventionAgnosticPolicy, PolicyError, assess_card};
pub use convention::{
    ClueExplanation, CluePrinciple, CluePrincipleCheck, CluePrincipleChecks, ClueRecognition,
    ClueSafetyContinuation, ConventionAction, ConventionActionReason, ConventionAnalysis,
    ConventionInferences, ConventionPolicyTier, ConventionRejectionReason,
    H_GROUP_RULESET_REVISION, HGroupLevel, HGroupProfile, ParseConventionError,
    ParseHGroupProfileError, PrincipleVerdict, RejectedConventionAction, SupportedConvention,
};
pub use h_group::{
    ActionPreference, ActionWindow, ClueTouchBranch, ConditionalAlternative, DependencyAssessment,
    DependencyStatus, DiscardRevealBranch, H_GROUP_LEVELS, HGroupCardInference,
    HGroupClueInterpretation, HGroupClueKind, HGroupConnection, HGroupConnectionKind,
    HGroupConnectionPromise, HGroupIdentityStatus, HGroupInferences, HGroupLevelDescriptor,
    HGroupMoveKind, HGroupPhase, HGroupPlayObligation, HGroupSaveKind, HGroupSignal,
    HiddenCardCondition, PerspectiveAssumption, PlanFrontier, PlanStep, PrivateHandBranch,
    ProjectedAction, ProjectedConsequences, ProjectionEvidence, ProjectionRequirement,
    ProjectionRequirementKind, ResourceSchedule, SavePrincipleViolation, TokenTransition,
    TurnCommitment, describe_reading, infer_h_group,
};
pub use information_set::{
    BeliefConstraints, EnumerateWorldsError, IdentitySet, InformationSet, InformationSetError,
    LogicalDeductions, WorldCount,
};
pub use planner::{
    CandidateComparison, ComparisonAuthority, ComparisonBasis, ComparisonReason, ComparisonStage,
    EndpointComparison, ExactActionValue, ExactSearchStatus, ExposedChopCards,
    ParsePlanningObjectiveError, PlannerActionEvaluation, PlannerConfig, PlannerError,
    PlannerPhase, PlannerResult, PlanningObjective, ProjectedPositionValue, RotationCheckpoint,
    SymbolicLineOutcome, SymbolicStopReason, plan_move,
};
