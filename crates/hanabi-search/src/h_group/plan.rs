use hanabi_core::{Action, Card, CardId, MAX_CLUE_TOKENS, PlayerId};

use crate::{SymbolicLineOutcome, SymbolicStopReason};

/// An action predicted from one player's convention state. This is not an
/// authoritative replay event and cannot be applied without an explicit
/// prospective transition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectedAction {
    pub actor: PlayerId,
    pub action: Action,
}

/// Public consequences of one projected action.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ProjectedConsequences {
    pub score_gain: u8,
    pub discards: u8,
    pub clues_spent: u8,
    pub clues_gained: u8,
    pub strikes: u8,
    pub save_principle_violation: Option<SavePrincipleViolation>,
    /// A still-needed identity discarded without a known replacement. This
    /// records bottom-deck risk, not a guaranteed loss or an illegal action.
    pub bottom_deck_risk: Option<Card>,
    /// The actor discards only because the forecast cannot read the clue they
    /// would prefer: its response is a card the forecaster cannot see. The
    /// actor sees that card and may give that clue instead, so the discard is
    /// their likely move but not an established one.
    pub assumed: bool,
    /// The bottom-deck risk of an assumed discard: possible, not recorded.
    pub possible_bottom_deck_risk: Option<Card>,
}

impl ProjectedConsequences {
    /// A discard, which refunds a clue unless the tokens are already full.
    pub(crate) fn discard(clue_tokens: u8) -> Self {
        Self {
            discards: 1,
            clues_gained: u8::from(clue_tokens < MAX_CLUE_TOKENS),
            ..Self::default()
        }
    }
}

/// Important-card loss established in the projection's source perspective.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SavePrincipleViolation {
    CriticalCard,
    UniqueTwo,
    UniquePlayable,
    UniqueDelayedPlayable,
}

/// One node in a projected plan. `depends_on` makes sequencing explicit;
/// conditional continuations are not authoritative replay actions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlanStep {
    /// Acting player's inferred card domain, captured before the action.
    pub interpreted_identities: Option<crate::IdentitySet>,
    /// Zero-based engine turn; UI diagnostics render turn + 1.
    pub turn: u32,
    pub projected: ProjectedAction,
    pub depends_on: Option<usize>,
    pub consequences: ProjectedConsequences,
}

/// Unresolved frontier at which deterministic projection stopped.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PlanFrontier {
    Terminal,
    #[default]
    Choice,
    IdentityBranch,
    /// The discard and its refund are certain; its revealed face is still
    /// unknown. No concrete post-discard public state has been fabricated.
    SafeDiscardReveal,
    InterpretationBranch,
    Limit,
    ProjectionUnavailable,
}

/// A possibility supported by the observer's domain, never a convention fact.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HiddenCardCondition {
    pub observer: PlayerId,
    pub owner: PlayerId,
    pub card: CardId,
    pub identity: Card,
}

/// A checked alternative at one scheduling window. Other alternatives are not
/// assumed true together; the ordinary projected continuation remains separate.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConditionalAlternative {
    pub after_step: usize,
    pub condition: HiddenCardCondition,
    pub follow_up: PlanStep,
    pub latest_turn: u32,
    pub resources: ResourceSchedule,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TokenTransition {
    pub turn: u32,
    pub before: u8,
    pub spent: u8,
    pub gained: u8,
    pub after: u8,
}

/// The Saves a newly exposed critical chop may need in a row before its hand
/// can safely discard.
pub(super) const CONSECUTIVE_SAVE_CLUES: u8 = 2;

/// Prefix funding with the real token cap. Future refunds cannot pay for an
/// earlier clue. Conditional alternatives keep independent ledgers.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ResourceSchedule {
    pub initial_tokens: u8,
    pub tokens: u8,
    pub transitions: Vec<TokenTransition>,
    pub unfunded_turn: Option<u32>,
}

impl ResourceSchedule {
    pub(crate) fn discard_then_clue(tokens: u8, turn: u32) -> Option<Self> {
        if tokens >= MAX_CLUE_TOKENS {
            return None;
        }
        let mut schedule = Self::new(tokens);
        (schedule.apply(turn, 0, 1) && schedule.apply(turn + 1, 1, 0)).then_some(schedule)
    }

    pub(crate) fn new(tokens: u8) -> Self {
        Self {
            initial_tokens: tokens,
            tokens,
            ..Self::default()
        }
    }

    pub(crate) fn apply(&mut self, turn: u32, spent: u8, gained: u8) -> bool {
        if self.unfunded_turn.is_some() || spent > self.tokens {
            self.unfunded_turn.get_or_insert(turn);
            return false;
        }
        let before = self.tokens;
        self.tokens = (self.tokens - spent)
            .saturating_add(gained)
            .min(MAX_CLUE_TOKENS);
        self.transitions.push(TokenTransition {
            turn,
            before,
            spent,
            gained,
            after: self.tokens,
        });
        true
    }

    pub(crate) fn reserve(
        critical_saves: u8,
        mandatory_clues: u8,
        consecutive_saves: bool,
        productive_clue: bool,
    ) -> u8 {
        u8::from(productive_clue)
            .saturating_add(critical_saves)
            .saturating_add(mandatory_clues)
            .saturating_add(if consecutive_saves {
                CONSECUTIVE_SAVE_CLUES
            } else {
                0
            })
    }

    pub(crate) fn funds_final_fives(tokens: u8, secured: usize, remaining: usize) -> bool {
        let mut schedule = Self::new(tokens);
        // The first clue secures all these plays; later clocks here are
        // dependency offsets, not predictions of absolute game turns.
        schedule.apply(0, 1, 0)
            && schedule.apply(1, 0, u8::try_from(secured).unwrap_or(u8::MAX))
            && schedule.tokens as usize >= remaining
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProjectionEvidence {
    /// Promised identities assumed while modeling another player's view.
    /// These are not observed identities or exhaustive-world proofs.
    pub assumptions: Vec<PerspectiveAssumption>,
    pub dependencies: Vec<super::DependencyAssessment>,
    pub steps: Vec<PlanStep>,
    pub alternatives: Vec<ConditionalAlternative>,
    pub frontier: PlanFrontier,
    /// The next selected discard has an unknown identity and has not executed.
    /// A false BDR assessment excludes bottom-deck risk, not last-copy risk.
    pub unresolved_discard: Option<UnresolvedDiscard>,
    pub resources: ResourceSchedule,
    pub windows: Vec<super::ActionWindow>,
    /// Equal elapsed-turn evaluations; the full continuation is retained.
    pub checkpoints: Vec<crate::RotationCheckpoint>,
    /// Exhaustive clue-touch alternatives. These are mutually exclusive,
    /// not extra actions appended to the unconditional prefix.
    pub clue_branches: Vec<ClueTouchBranch>,
    /// Exhaustive alternatives for a safe discard's unknown revealed face.
    /// Each branch keeps its own history/counts and blank subsequent draws.
    pub discard_branches: Vec<DiscardRevealBranch>,
    /// Exhaustive relevant private-card alternatives before a teammate acts.
    /// Conditions are local worlds, never facts available to the root observer.
    pub private_branches: Vec<PrivateHandBranch>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnresolvedDiscard {
    pub card: CardId,
    pub bottom_deck_risk: bool,
    /// A convention requires this discard to protect the next player, rather
    /// than it merely being the current policy's speculative continuation.
    pub required_protection: bool,
    /// The root candidate or a continuation chosen by comparing projected
    /// alternatives, rather than an unsearched leaf-policy fallback.
    pub strategically_selected: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClueTouchBranch {
    pub turn: u32,
    pub touched: Vec<CardId>,
    pub outcome: SymbolicLineOutcome,
    pub continuation: ProjectionEvidence,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PrivateHandBranch {
    pub turn: u32,
    pub actor: PlayerId,
    pub assignments: Vec<(CardId, Card)>,
    pub continuation: ProjectionEvidence,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiscardRevealBranch {
    pub turn: u32,
    pub card: CardId,
    pub identity: Card,
    pub continuation: ProjectionEvidence,
}

impl ProjectionEvidence {
    pub(crate) fn branches(&self) -> impl DoubleEndedIterator<Item = &Self> {
        self.clue_branches
            .iter()
            .map(|branch| &branch.continuation)
            .chain(
                self.discard_branches
                    .iter()
                    .map(|branch| &branch.continuation),
            )
            .chain(
                self.private_branches
                    .iter()
                    .map(|branch| &branch.continuation),
            )
    }

    pub(crate) fn has_branches(&self) -> bool {
        !self.clue_branches.is_empty()
            || !self.discard_branches.is_empty()
            || !self.private_branches.is_empty()
    }

    /// The worst of `prefix` and every branch's `branch_value`: mutually
    /// exclusive branches take a maximum, never a sum.
    fn max_over_branches<T: Ord + Default>(
        &self,
        prefix: T,
        branch_value: impl Fn(&Self) -> T,
    ) -> T {
        self.branches()
            .map(branch_value)
            .max()
            .unwrap_or_default()
            .max(prefix)
    }

    /// The steps within `horizon` whose consequences match `counts`.
    fn count_steps_within(
        &self,
        horizon: usize,
        counts: impl Fn(&ProjectedConsequences) -> bool,
    ) -> usize {
        self.steps
            .iter()
            .take(horizon)
            .filter(|step| counts(&step.consequences))
            .count()
    }
    /// Whether a move on this line is only assumed (see
    /// `ProjectedConsequences::assumed`).
    pub(crate) fn assumes_a_move(&self) -> bool {
        self.steps.iter().any(|step| step.consequences.assumed)
            || self.branches().any(Self::assumes_a_move)
    }

    /// Whether an assumed discard may lose a card: the line neither has that
    /// loss nor avoids it.
    pub(crate) fn may_lose_a_card(&self) -> bool {
        self.steps
            .iter()
            .any(|step| step.consequences.possible_bottom_deck_risk.is_some())
            || self.branches().any(Self::may_lose_a_card)
    }

    /// Unbranched risk up to an assessed discard frontier. If a forecast stops
    /// on an unresolved clue/play, absence of a recorded loss is not evidence
    /// of safety. A zero-risk unknown discard is a usable local alternative,
    /// but does not certify anything after that discard or its unknown draw.
    pub(crate) fn forecast_discard_risk(&self) -> Option<usize> {
        // A possible loss is no assessed risk total in either direction.
        if self.may_lose_a_card() {
            return None;
        }
        if self.has_branches() {
            return self
                .branches()
                .map(Self::forecast_discard_risk)
                .collect::<Option<Vec<_>>>()?
                .into_iter()
                .max();
        }
        let known = self
            .steps
            .iter()
            .filter(|step| step.consequences.bottom_deck_risk.is_some())
            .count();
        match self.unresolved_discard {
            Some(discard) if !discard.strategically_selected && !discard.required_protection => {
                None
            }
            Some(discard) => Some(known + usize::from(discard.bottom_deck_risk)),
            None if known > 0
                || matches!(
                    self.frontier,
                    PlanFrontier::Terminal | PlanFrontier::SafeDiscardReveal
                ) =>
            {
                Some(known)
            }
            None => None,
        }
    }

    pub(crate) fn maximum_bottom_deck_risks(&self) -> usize {
        self.recorded_bottom_deck_risks_at(usize::MAX)
    }

    /// Executed modeled losses only. An unresolved discard's possible loss
    /// belongs to the assessed-risk comparison, not a known-loss cutoff guard.
    pub(crate) fn recorded_bottom_deck_risks_at(&self, horizon: usize) -> usize {
        let prefix = self.count_steps_within(horizon, |step| step.bottom_deck_risk.is_some());
        self.max_over_branches(prefix, |branch| {
            branch.recorded_bottom_deck_risks_at(horizon)
        })
    }

    /// Compare strategic risks within a shared lookahead horizon. A longer
    /// forecast reaching a loss is not evidence that a shorter, unfinished
    /// forecast avoids it. Full tail evidence remains available to diagnostics;
    /// immediate Save Principle violations are assessed independently.
    pub(crate) fn bottom_deck_risks_at(&self, horizon: usize) -> usize {
        self.comparable_bottom_deck_risks_at(horizon, true)
    }

    pub(crate) fn comparable_bottom_deck_risks_at(
        &self,
        horizon: usize,
        include_optional_tail: bool,
    ) -> usize {
        let prefix = self.count_steps_within(horizon, |step| step.bottom_deck_risk.is_some())
            // The unexecuted discard would be the next action, not the last
            // completed action in this prefix.
            + usize::from(self.unresolved_discard.is_some_and(|discard| {
                discard.bottom_deck_risk
                    && (include_optional_tail || discard.required_protection || self.steps.is_empty())
            })
                && self.steps.len() < horizon);
        self.max_over_branches(prefix, |branch| {
            branch.comparable_bottom_deck_risks_at(horizon, include_optional_tail)
        })
    }

    /// Includes every modeled tail, even when summaries trim to a shared
    /// horizon. Conditional losses are hazards, not guaranteed outcomes.
    pub(crate) fn maximum_save_violations(&self) -> usize {
        self.save_violations_at(usize::MAX)
    }

    /// Losing the last useful copy removes an attainable point; other Save
    /// Principle violations can still leave a recoverable copy in the deck.
    pub(crate) fn critical_losses_at(&self, horizon: usize) -> usize {
        let prefix = self.count_steps_within(horizon, |step| {
            step.save_principle_violation == Some(SavePrincipleViolation::CriticalCard)
        });
        self.max_over_branches(prefix, |branch| branch.critical_losses_at(horizon))
    }

    /// Losses observed within a comparable prefix, not in a longer forecast's
    /// speculative tail. The full diagnostic count remains available above.
    pub(crate) fn save_violations_at(&self, horizon: usize) -> usize {
        let prefix =
            self.count_steps_within(horizon, |step| step.save_principle_violation.is_some());
        self.max_over_branches(prefix, |branch| branch.save_violations_at(horizon))
    }

    pub(crate) fn common_horizon(&self) -> u8 {
        if self.has_branches() {
            self.branches().map(Self::common_horizon).min().unwrap_or(0)
        } else {
            self.checkpoints
                .last()
                .map_or(0, |checkpoint| checkpoint.actions)
        }
    }

    /// Count an assessed, strategically selected discard even if its unknown
    /// identity prevents execution, without crediting its token or draw.
    /// An unsearched leaf-policy fallback is not a demonstrated decision:
    /// a deeper choice may find a productive clue instead. Such fallbacks
    /// remain diagnostic risks but do not extend the comparable horizon,
    /// unless convention obligations make that discard necessary.
    pub(crate) fn risk_horizon(&self) -> usize {
        if self.has_branches() {
            self.branches().map(Self::risk_horizon).min().unwrap_or(0)
        } else {
            self.steps.len()
                + usize::from(self.unresolved_discard.is_some_and(|discard| {
                    discard.required_protection || discard.strategically_selected
                }))
        }
    }

    /// The checkpoints after `actions` moves, each with the world it holds
    /// in: the hidden identities its branch path assumed. Two lines' worlds
    /// can then be compared like for like (see `worlds_agree`).
    pub(crate) fn world_checkpoints_at(
        &self,
        actions: u8,
    ) -> Vec<(Vec<(CardId, Card)>, crate::RotationCheckpoint)> {
        let mut found = Vec::new();
        self.collect_world_checkpoints(actions, &mut Vec::new(), &mut found);
        found
    }

    fn collect_world_checkpoints(
        &self,
        actions: u8,
        world: &mut Vec<(CardId, Card)>,
        found: &mut Vec<(Vec<(CardId, Card)>, crate::RotationCheckpoint)>,
    ) {
        if !self.has_branches() {
            found.extend(
                self.checkpoints
                    .iter()
                    .filter(|checkpoint| checkpoint.actions == actions)
                    .map(|checkpoint| (world.clone(), *checkpoint)),
            );
            return;
        }
        for branch in &self.clue_branches {
            branch
                .continuation
                .collect_world_checkpoints(actions, world, found);
        }
        for branch in &self.discard_branches {
            world.push((branch.card, branch.identity));
            branch
                .continuation
                .collect_world_checkpoints(actions, world, found);
            world.pop();
        }
        for branch in &self.private_branches {
            let depth = world.len();
            world.extend(branch.assignments.iter().copied());
            branch
                .continuation
                .collect_world_checkpoints(actions, world, found);
            world.truncate(depth);
        }
    }

    pub(crate) fn checkpoints_at(&self, actions: u8) -> Vec<crate::RotationCheckpoint> {
        self.iter_checkpoints_at(actions).collect()
    }

    /// [`Self::checkpoints_at`] without collecting: every branch's
    /// checkpoints after `actions` moves, depth first in branch order.
    pub(crate) fn iter_checkpoints_at(&self, actions: u8) -> CheckpointsAt<'_> {
        // An unbranched line, the common case, needs no pending stack.
        let (pending, current) = if self.has_branches() {
            (vec![self], [].iter())
        } else {
            (Vec::new(), self.checkpoints.iter())
        };
        CheckpointsAt {
            actions,
            pending,
            current,
        }
    }

    /// Bounds over mutually exclusive branches, not a sum across worlds.
    pub(crate) fn clue_cost_at(&self, actions: u8) -> Option<(u8, u8)> {
        if self.has_branches() {
            let costs = self
                .branches()
                .map(|branch| branch.clue_cost_at(actions))
                .collect::<Option<Vec<_>>>()?;
            Some((
                costs.iter().map(|cost| cost.0).min()?,
                costs.iter().map(|cost| cost.1).max()?,
            ))
        } else if self.steps.len() >= usize::from(actions) {
            let cost = self
                .steps
                .iter()
                .take(usize::from(actions))
                .fold(0_u8, |sum, step| {
                    sum.saturating_add(step.consequences.clues_spent)
                });
            Some((cost, cost))
        } else {
            None
        }
    }

    /// Refunds in the already-recorded uninterrupted play continuation.
    /// No new clue/discard is borrowed to fund an earlier comparison, and
    /// every retained branch must deliver the refund. Unknown tails earn none.
    pub(crate) fn play_refunds_after(&self, actions: u8) -> u8 {
        if self.has_branches() {
            self.branches()
                .map(|branch| branch.play_refunds_after(actions))
                .min()
                .unwrap_or(0)
        } else {
            self.steps
                .iter()
                .skip(usize::from(actions))
                .take_while(|step| {
                    matches!(step.projected.action, Action::Play(_))
                        && step.consequences.strikes == 0
                })
                .fold(0_u8, |sum, step| {
                    sum.saturating_add(step.consequences.clues_gained)
                })
        }
    }

    /// Worst modeled branch, not a claim that a conditional strike occurs in
    /// every world. A common-horizon comparison must never hide this tail.
    pub(crate) fn maximum_strikes(&self) -> u8 {
        let prefix = self.steps.iter().fold(0_u8, |sum, step| {
            sum.saturating_add(step.consequences.strikes)
        });
        self.max_over_branches(prefix, Self::maximum_strikes)
    }
}

/// See [`ProjectionEvidence::iter_checkpoints_at`].
pub(crate) struct CheckpointsAt<'a> {
    actions: u8,
    /// Evidence still to visit, the next one last.
    pending: Vec<&'a ProjectionEvidence>,
    current: core::slice::Iter<'a, crate::RotationCheckpoint>,
}

impl Iterator for CheckpointsAt<'_> {
    type Item = crate::RotationCheckpoint;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(checkpoint) = self
                .current
                .find(|checkpoint| checkpoint.actions == self.actions)
            {
                return Some(*checkpoint);
            }
            let evidence = self.pending.pop()?;
            if evidence.has_branches() {
                self.pending.extend(evidence.branches().rev());
            } else {
                self.current = evidence.checkpoints.iter();
            }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PerspectiveAssumption {
    pub dependencies: Vec<super::hypothesis::AssumptionDependency>,
    pub turn: u32,
    pub source_observer: PlayerId,
    pub modeled_observer: PlayerId,
    pub card: CardId,
    pub identity: Card,
}

/// A convention plan with dependency chains and conditional clue branches.
/// Actual replay actions and observer-relative forecasts do not share a type.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct ConditionalPlan {
    evidence: ProjectionEvidence,
    position_value: Option<crate::ProjectedPositionValue>,
    first_rotation: Option<crate::RotationCheckpoint>,
}

impl ConditionalPlan {
    pub(super) fn record_assumptions(&mut self, assumptions: &[PerspectiveAssumption]) {
        for assumption in assumptions {
            if !self.evidence.assumptions.contains(assumption) {
                self.evidence.assumptions.push(assumption.clone());
            }
        }
    }
    pub(super) fn assess_dependencies(
        &mut self,
        dependencies: Vec<super::DependencyAssessment>,
    ) -> bool {
        let supported = dependencies
            .iter()
            .all(|assessment| assessment.status == super::DependencyStatus::Supported);
        self.evidence.dependencies.extend(dependencies);
        supported
    }
    pub(super) fn record_window(&mut self, window: super::ActionWindow) {
        self.evidence.windows.push(window);
    }
    pub(super) fn new(tokens: u8) -> Self {
        Self {
            evidence: ProjectionEvidence {
                resources: ResourceSchedule::new(tokens),
                ..ProjectionEvidence::default()
            },
            ..Self::default()
        }
    }

    pub(super) fn into_evidence(mut self) -> ProjectionEvidence {
        if self.evidence.has_branches() {
            let shared = self.shared_steps();
            let terminal = self.branches_frontier(shared.len()) == PlanFrontier::Terminal;
            self.evidence.steps = shared.to_vec();
            self.evidence.resources = ResourceSchedule::new(self.evidence.resources.initial_tokens);
            for step in &self.evidence.steps {
                assert!(self.evidence.resources.apply(
                    step.turn,
                    step.consequences.clues_spent,
                    step.consequences.clues_gained
                ));
            }
            self.evidence.frontier = if terminal {
                PlanFrontier::Terminal
            } else {
                PlanFrontier::IdentityBranch
            };
        }
        self.evidence
    }

    /// The steps every branch shares; without branches, every step.
    fn shared_steps(&self) -> &[PlanStep] {
        let mut branches = self.evidence.branches();
        let Some(first) = branches.next() else {
            return &self.evidence.steps;
        };
        let mut common = first.steps.len();
        for branch in branches {
            common = first.steps[..common]
                .iter()
                .zip(&branch.steps)
                .take_while(|(a, b)| a == b)
                .count();
        }
        &first.steps[..common]
    }

    /// The frontier of a branched plan after its `shared` common steps:
    /// terminal only when every branch ends the game right there.
    fn branches_frontier(&self, shared: usize) -> PlanFrontier {
        if self
            .evidence
            .branches()
            .all(|branch| branch.frontier == PlanFrontier::Terminal && branch.steps.len() == shared)
        {
            PlanFrontier::Terminal
        } else {
            PlanFrontier::IdentityBranch
        }
    }

    /// The `(actions, discards)` of the steps every branch shares, as
    /// [`Self::summarize`] counts them.
    fn elapsed(&self) -> (u8, u8) {
        let steps = self.shared_steps();
        (
            u8::try_from(steps.len()).unwrap_or(u8::MAX),
            steps.iter().fold(0_u8, |sum, step| {
                sum.saturating_add(step.consequences.discards)
            }),
        )
    }

    pub(super) fn add_discard_branch(
        &mut self,
        turn: u32,
        card: CardId,
        identity: Card,
        plan: Self,
    ) {
        self.evidence.discard_branches.push(DiscardRevealBranch {
            turn,
            card,
            identity,
            continuation: plan.into_evidence(),
        });
    }

    pub(super) fn add_private_branch(
        &mut self,
        turn: u32,
        actor: PlayerId,
        assignments: Vec<(CardId, Card)>,
        plan: Self,
    ) {
        self.evidence.private_branches.push(PrivateHandBranch {
            turn,
            actor,
            assignments,
            continuation: plan.into_evidence(),
        });
    }

    pub(super) fn add_alternative(&mut self, mut alternative: ConditionalAlternative) {
        alternative.after_step = self.evidence.steps.len();
        alternative.follow_up.depends_on = Some(alternative.after_step);
        self.evidence.alternatives.push(alternative);
    }

    pub(super) const fn first_rotation(&self) -> Option<crate::RotationCheckpoint> {
        self.first_rotation
    }

    pub(super) fn assess(&mut self, value: Option<crate::ProjectedPositionValue>) {
        self.position_value = value;
    }
    pub(super) fn record_rotation(&mut self, value: Option<crate::ProjectedPositionValue>) {
        let (actions, discards) = self.elapsed();
        self.first_rotation = value.map(|value| crate::RotationCheckpoint {
            actions,
            discards,
            value,
        });
    }
    pub(super) fn record_branch_rotation(&mut self, actions: u8) {
        if self.first_rotation.is_none() && self.evidence.common_horizon() >= actions {
            let mut checkpoints = self.evidence.iter_checkpoints_at(actions);
            self.first_rotation = checkpoints
                .next()
                .filter(|first| checkpoints.all(|other| other == *first));
        }
    }
    pub(super) fn record_checkpoint(&mut self, value: Option<crate::ProjectedPositionValue>) {
        if let Some(value) = value {
            let (actions, discards) = self.elapsed();
            self.evidence.checkpoints.push(crate::RotationCheckpoint {
                actions,
                discards,
                value,
            });
        }
    }
    #[cfg(test)]
    pub(super) fn add_clue_branch(&mut self, turn: u32, touched: Vec<CardId>, plan: Self) {
        self.evidence.clue_branches.push(ClueTouchBranch {
            turn,
            touched,
            outcome: plan.summarize(),
            continuation: plan.into_evidence(),
        });
    }
    pub(super) fn push(
        &mut self,
        turn: u32,
        projected: ProjectedAction,
        consequences: ProjectedConsequences,
    ) {
        let depends_on = self.evidence.steps.len().checked_sub(1);
        assert!(
            self.evidence.resources.apply(
                turn,
                consequences.clues_spent,
                consequences.clues_gained
            ),
            "a projected action must be funded before it is applied"
        );
        self.evidence.steps.push(PlanStep {
            interpreted_identities: None,
            turn,
            projected,
            depends_on,
            consequences,
        });
    }

    pub(super) fn len(&self) -> usize {
        self.evidence.steps.len()
    }

    pub(super) fn record_interpretation(&mut self, identities: Option<crate::IdentitySet>) {
        if let Some(step) = self.evidence.steps.last_mut() {
            step.interpreted_identities = identities;
        }
    }

    pub(super) const fn stop_at(&mut self, frontier: PlanFrontier) {
        self.evidence.frontier = frontier;
    }

    pub(super) fn record_unresolved_discard(
        &mut self,
        card: CardId,
        bottom_deck_risk: bool,
        required_protection: bool,
        strategically_selected: bool,
    ) {
        self.evidence.unresolved_discard = Some(UnresolvedDiscard {
            card,
            bottom_deck_risk,
            required_protection,
            strategically_selected,
        });
    }

    pub(super) fn summarize(&self) -> SymbolicLineOutcome {
        if self.evidence.has_branches() {
            return self.summarize_branches();
        }
        self.outcome(
            &self.evidence.steps,
            self.evidence.frontier,
            self.position_value,
        )
    }

    fn summarize_branches(&self) -> SymbolicLineOutcome {
        let steps = self.shared_steps();
        let actions = u8::try_from(steps.len()).unwrap_or(u8::MAX);
        // Different branch states must not be advertised as one exact state.
        // Keep an endpoint only when all branches agree on its full value.
        let mut values = self.evidence.branches().map(|branch| {
            branch
                .checkpoints
                .iter()
                .find(|checkpoint| checkpoint.actions == actions)
                .map(|checkpoint| checkpoint.value)
        });
        let first = values.next().flatten();
        let position_value = first.filter(|value| values.all(|other| other == Some(*value)));
        self.outcome(
            steps,
            self.branches_frontier(usize::from(actions)),
            position_value,
        )
    }

    /// Totals `steps` ending at `frontier`, with this plan's first rotation
    /// and alternatives.
    fn outcome(
        &self,
        steps: &[PlanStep],
        frontier: PlanFrontier,
        position_value: Option<crate::ProjectedPositionValue>,
    ) -> SymbolicLineOutcome {
        let mut outcome = SymbolicLineOutcome {
            position_value,
            first_rotation: self.first_rotation,
            actions: u8::try_from(steps.len()).unwrap_or(u8::MAX),
            stop_reason: match frontier {
                PlanFrontier::Terminal => SymbolicStopReason::Terminal,
                PlanFrontier::Choice => SymbolicStopReason::Choice,
                PlanFrontier::IdentityBranch | PlanFrontier::SafeDiscardReveal => {
                    SymbolicStopReason::UnknownIdentity
                }
                PlanFrontier::InterpretationBranch => SymbolicStopReason::UnknownInterpretation,
                PlanFrontier::Limit => SymbolicStopReason::Limit,
                PlanFrontier::ProjectionUnavailable => SymbolicStopReason::ProjectionUnavailable,
            },
            ..SymbolicLineOutcome::default()
        };
        for step in steps {
            outcome.score_gain = outcome
                .score_gain
                .saturating_add(step.consequences.score_gain);
            outcome.discards = outcome.discards.saturating_add(step.consequences.discards);
            outcome.clues_spent = outcome
                .clues_spent
                .saturating_add(step.consequences.clues_spent);
            outcome.clues_gained = outcome
                .clues_gained
                .saturating_add(step.consequences.clues_gained);
            outcome.strikes = outcome.strikes.saturating_add(step.consequences.strikes);
        }
        if let Some(value) = &mut outcome.position_value {
            // Presence is a tiebreak; mutually exclusive alternatives never
            // accumulate into supposedly guaranteed additional plays.
            value.conditional_successors = u8::from(!self.evidence.alternatives.is_empty());
        }
        outcome
    }
}

/// Two branch worlds can both be true: no card is given two identities.
/// A pair that disagrees describes two different deals and proves nothing
/// about either line.
pub(crate) fn worlds_agree(left: &[(CardId, Card)], right: &[(CardId, Card)]) -> bool {
    left.iter().all(|(card, identity)| {
        right
            .iter()
            .all(|(other, assumed)| other != card || assumed == identity)
    })
}

#[cfg(test)]
mod tests {
    use hanabi_core::CardId;

    use super::*;

    #[test]
    fn unknown_discard_risk_is_not_a_loss_beyond_the_shared_horizon() {
        let mut unknown = ConditionalPlan::new(2);
        assert_eq!(unknown.evidence.forecast_discard_risk(), None);
        unknown.record_unresolved_discard(CardId::new(5), false, false, false);
        assert_eq!(unknown.evidence.forecast_discard_risk(), None);
        unknown.record_unresolved_discard(CardId::new(5), false, false, true);
        assert_eq!(unknown.evidence.forecast_discard_risk(), Some(0));
        let mut plan = ConditionalPlan::new(2);
        plan.push(
            0,
            ProjectedAction {
                actor: PlayerId::new(0),
                action: Action::Discard(CardId::new(4)),
            },
            ProjectedConsequences {
                bottom_deck_risk: Some(Card::new(
                    hanabi_core::Suit::Blue,
                    hanabi_core::Rank::Three,
                )),
                ..Default::default()
            },
        );
        plan.record_unresolved_discard(CardId::new(5), true, true, false);
        let evidence = plan.into_evidence();
        assert_eq!(evidence.risk_horizon(), 2);
        let mut speculative = evidence.clone();
        speculative
            .unresolved_discard
            .as_mut()
            .unwrap()
            .required_protection = false;
        assert_eq!(speculative.risk_horizon(), 1);
        assert_eq!(speculative.forecast_discard_risk(), None);
        speculative
            .unresolved_discard
            .as_mut()
            .unwrap()
            .strategically_selected = true;
        assert_eq!(speculative.risk_horizon(), 2);
        assert_eq!(speculative.comparable_bottom_deck_risks_at(2, false), 1);
        assert_eq!(speculative.comparable_bottom_deck_risks_at(2, true), 2);
        assert_eq!(evidence.comparable_bottom_deck_risks_at(2, false), 2);
        let mut immediate = speculative.clone();
        immediate.steps.clear();
        assert_eq!(immediate.comparable_bottom_deck_risks_at(1, false), 1);
        assert_eq!(evidence.maximum_bottom_deck_risks(), 1);
        assert_eq!(evidence.recorded_bottom_deck_risks_at(0), 0);
        assert_eq!(evidence.recorded_bottom_deck_risks_at(2), 1);
        assert_eq!(evidence.forecast_discard_risk(), Some(2));
        assert_eq!(
            evidence.bottom_deck_risks_at(0),
            0,
            "tail risk is retained but not charged before the comparison horizon"
        );
        assert_eq!(
            evidence.bottom_deck_risks_at(1),
            1,
            "the next unknown discard is outside a one-action prefix"
        );
        assert_eq!(
            evidence.bottom_deck_risks_at(2),
            2,
            "unknown next discard is a possible hazard only when reached"
        );
        let mut prefix = ConditionalPlan::new(2);
        prefix.add_clue_branch(
            0,
            vec![CardId::new(4)],
            ConditionalPlan {
                evidence,
                ..Default::default()
            },
        );
        prefix.add_clue_branch(0, vec![CardId::new(5)], ConditionalPlan::new(2));
        let evidence = prefix.into_evidence();
        assert_eq!(
            evidence.bottom_deck_risks_at(2),
            2,
            "mutually exclusive branches use a maximum, not a sum"
        );
        assert_eq!(
            evidence.forecast_discard_risk(),
            None,
            "a hypothetical clue outcome is not an unbranched forecast loss"
        );
    }

    #[test]
    fn shared_checkpoints_retain_conditional_tail_risk() {
        let mut prefix = ConditionalPlan::new(2);
        prefix.push(
            0,
            ProjectedAction {
                actor: PlayerId::new(0),
                action: Action::Clue {
                    target: PlayerId::new(1),
                    clue: hanabi_core::Clue::Rank(hanabi_core::Rank::Two),
                },
            },
            ProjectedConsequences {
                clues_spent: 1,
                ..Default::default()
            },
        );
        prefix.record_checkpoint(Some(crate::ProjectedPositionValue::default()));
        let safe = prefix.clone();
        let mut risky = prefix.clone();
        risky.push(
            1,
            ProjectedAction {
                actor: PlayerId::new(1),
                action: Action::Play(CardId::new(4)),
            },
            ProjectedConsequences {
                strikes: 1,
                save_principle_violation: Some(SavePrincipleViolation::UniqueDelayedPlayable),
                ..Default::default()
            },
        );
        risky.record_checkpoint(Some(crate::ProjectedPositionValue::default()));
        prefix.add_clue_branch(0, vec![CardId::new(4)], safe);
        prefix.add_clue_branch(0, vec![CardId::new(4), CardId::new(5)], risky);
        let evidence = prefix.into_evidence();
        assert_eq!(evidence.common_horizon(), 1);
        assert_eq!(evidence.checkpoints_at(1).len(), 2);
        assert_eq!(evidence.clue_cost_at(1), Some((1, 1)));
        assert_eq!(evidence.clue_cost_at(2), None);
        assert_eq!(evidence.maximum_strikes(), 1);
        let mut prefix_strike = evidence.clone();
        prefix_strike.steps[0].consequences.strikes = 2;
        assert_eq!(prefix_strike.maximum_strikes(), 2);
        assert_eq!(evidence.maximum_save_violations(), 1);
        assert_eq!(evidence.save_violations_at(1), 0);
        assert_eq!(evidence.save_violations_at(2), 1);
        assert_eq!(evidence.critical_losses_at(2), 0);
        let mut critical = evidence.clone();
        critical.clue_branches[1].continuation.steps[1]
            .consequences
            .save_principle_violation = Some(SavePrincipleViolation::CriticalCard);
        assert_eq!(critical.critical_losses_at(1), 0);
        assert_eq!(critical.critical_losses_at(2), 1);
    }

    #[test]
    fn resource_schedules_require_prefix_funding_and_cap_refunds() {
        let mut unfunded = ResourceSchedule::new(0);
        assert!(!unfunded.apply(4, 1, 1));
        assert!(!unfunded.apply(5, 0, 1));
        assert_eq!(unfunded.unfunded_turn, Some(4));
        assert_eq!(unfunded.transitions, []);
        let mut funded = ResourceSchedule::new(MAX_CLUE_TOKENS);
        assert!(funded.apply(4, 0, 1));
        assert_eq!(funded.tokens, MAX_CLUE_TOKENS);
        assert!(funded.apply(5, 1, 0));
        assert_eq!(funded.tokens, MAX_CLUE_TOKENS - 1);
        assert!(ResourceSchedule::discard_then_clue(MAX_CLUE_TOKENS, 4).is_none());
        assert_eq!(ResourceSchedule::discard_then_clue(0, 4).unwrap().tokens, 0);
        assert!(!ResourceSchedule::funds_final_fives(0, 2, 1));
        assert!(ResourceSchedule::funds_final_fives(1, 2, 2));
    }

    #[test]
    fn future_refund_requires_an_uninterrupted_play_in_every_branch() {
        let mut plan = ConditionalPlan::new(0);
        plan.push(
            0,
            ProjectedAction {
                actor: PlayerId::new(0),
                action: Action::Play(CardId::new(0)),
            },
            ProjectedConsequences {
                clues_gained: 1,
                score_gain: 1,
                ..Default::default()
            },
        );
        let evidence = plan.clone().into_evidence();
        assert_eq!(evidence.play_refunds_after(0), 1);
        assert_eq!(evidence.play_refunds_after(1), 0);
        let mut discard = evidence.clone();
        discard.steps[0].projected.action = Action::Discard(CardId::new(0));
        assert_eq!(discard.play_refunds_after(0), 0);
        let mut strike = evidence;
        strike.steps[0].consequences.strikes = 1;
        assert_eq!(strike.play_refunds_after(0), 0);
        let mut branches = ConditionalPlan::new(0);
        branches.add_clue_branch(0, vec![CardId::new(0)], plan);
        branches.add_clue_branch(0, vec![CardId::new(1)], ConditionalPlan::new(0));
        assert_eq!(branches.into_evidence().play_refunds_after(0), 0);
    }

    #[test]
    fn incompatible_alternatives_do_not_accumulate_guaranteed_progress() {
        let mut plan = ConditionalPlan::new(1);
        plan.assess(Some(crate::ProjectedPositionValue::default()));
        for suit in [hanabi_core::Suit::Red, hanabi_core::Suit::Blue] {
            plan.add_alternative(ConditionalAlternative {
                after_step: 0,
                condition: HiddenCardCondition {
                    observer: PlayerId::new(0),
                    owner: PlayerId::new(0),
                    card: CardId::new(1),
                    identity: Card::new(suit, hanabi_core::Rank::Two),
                },
                follow_up: PlanStep {
                    interpreted_identities: None,
                    turn: 1,
                    projected: ProjectedAction {
                        actor: PlayerId::new(1),
                        action: Action::Clue {
                            target: PlayerId::new(0),
                            clue: hanabi_core::Clue::Suit(suit),
                        },
                    },
                    depends_on: None,
                    consequences: ProjectedConsequences {
                        clues_spent: 1,
                        ..Default::default()
                    },
                },
                latest_turn: 1,
                resources: ResourceSchedule::new(1),
            });
        }
        plan.push(
            0,
            ProjectedAction {
                actor: PlayerId::new(0),
                action: Action::Play(CardId::new(2)),
            },
            ProjectedConsequences {
                score_gain: 1,
                ..Default::default()
            },
        );
        let summary = plan.summarize();
        assert_eq!(summary.actions, 1);
        assert_eq!(summary.score_gain, 1);
        assert_eq!(summary.clues_spent, 0);
        assert_eq!(summary.position_value.unwrap().conditional_successors, 1);
        assert_eq!(plan.evidence.resources.tokens, 1);
        assert!(
            plan.evidence
                .alternatives
                .iter()
                .all(|branch| branch.follow_up.depends_on == Some(0))
        );
    }

    #[test]
    fn projected_steps_record_dependencies_and_summarize_consequences() {
        let mut plan = ConditionalPlan::default();
        plan.push(
            0,
            ProjectedAction {
                actor: PlayerId::new(0),
                action: Action::Play(CardId::new(1)),
            },
            ProjectedConsequences {
                score_gain: 1,
                ..ProjectedConsequences::default()
            },
        );
        plan.push(
            1,
            ProjectedAction {
                actor: PlayerId::new(1),
                action: Action::Discard(CardId::new(5)),
            },
            ProjectedConsequences {
                discards: 1,
                clues_gained: 1,
                ..ProjectedConsequences::default()
            },
        );
        plan.stop_at(PlanFrontier::IdentityBranch);

        assert_eq!(plan.evidence.steps[0].depends_on, None);
        assert_eq!(plan.evidence.steps[1].depends_on, Some(0));
        assert_eq!(
            plan.summarize(),
            SymbolicLineOutcome {
                actions: 2,
                score_gain: 1,
                discards: 1,
                clues_gained: 1,
                stop_reason: SymbolicStopReason::UnknownIdentity,
                ..SymbolicLineOutcome::default()
            }
        );
    }

    #[test]
    fn worlds_agree_unless_a_card_has_two_identities() {
        use hanabi_core::{Rank, Suit};
        let red = Card::new(Suit::Red, Rank::Four);
        let green = Card::new(Suit::Green, Rank::Four);
        let (a, b) = (CardId::new(3), CardId::new(7));
        assert!(worlds_agree(&[], &[(a, red)]));
        assert!(worlds_agree(&[(a, red)], &[(a, red), (b, green)]));
        assert!(worlds_agree(&[(a, red)], &[(b, green)]));
        assert!(!worlds_agree(&[(a, red)], &[(a, green)]));
    }
}
