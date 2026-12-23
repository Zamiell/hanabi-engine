use hanabi_core::{Action, Card, CardId, Clue, PlayerId, PlayerView};

use super::{
    decision::{infer_h_group_from_replay, select_h_group_action},
    identity::is_playable_now,
    model::PerspectiveDepth,
    perspective::{PerspectiveProjector, ProspectiveTransition},
    plan::{ConditionalPlan, PlanFrontier, ProjectedAction, ProjectedConsequences},
};
use crate::{HGroupProfile, LogicalDeductions, SymbolicLineOutcome};

// Bound exhaustive reveal work, not convention alternatives: when this budget
// cannot cover a domain, retain an explicit frontier rather than sampling it.
const MAX_REVEAL_LEAVES: usize = 16;
/// The most actions a leaf-policy forecast projects.
const LEAF_ACTION_LIMIT: u8 = 32;
/// Bounds the private-hand worlds a line splits into before a teammate acts.
const PRIVATE_WORLD_BUDGET: usize = 32;

/// Projects the convention policy's actions while leaving unknown draws blank.
/// Strategic choices continue under that policy; unresolved identities stop
/// the line rather than being filled using the actual hidden hand or deck.
#[cfg(test)]
pub(crate) fn project_h_group_line(
    source: &PlayerView,
    profile: HGroupProfile,
    root: Action,
    limit: u8,
) -> SymbolicLineOutcome {
    project_h_group_plan(source, profile, root, limit).summarize()
}

pub(crate) fn project_h_group_projection(
    source: &PlayerView,
    profile: HGroupProfile,
    root: Action,
    limit: u8,
    control: &crate::AnalysisControl,
) -> Result<(SymbolicLineOutcome, super::plan::ProjectionEvidence), crate::AnalysisStopped> {
    let _trace_root = crate::diagnostics::root(root);
    let plan = project_h_group_plan_with_control::<true>(source, profile, root, limit, control)?;
    Ok((plan.summarize(), plan.into_evidence()))
}

#[cfg(test)]
fn project_h_group_plan(
    source: &PlayerView,
    profile: HGroupProfile,
    root: Action,
    limit: u8,
) -> ConditionalPlan {
    project_h_group_plan_with_control::<true>(
        source,
        profile,
        root,
        limit,
        &crate::AnalysisControl::default(),
    )
    .expect("unlimited analysis completes")
}

fn project_h_group_plan_with_control<const REUSE_SELECTED: bool>(
    source: &PlayerView,
    profile: HGroupProfile,
    root: Action,
    limit: u8,
    control: &crate::AnalysisControl,
) -> Result<ConditionalPlan, crate::AnalysisStopped> {
    // A projection replays the same histories from many perspectives. Share
    // them for this projection when no enclosing analysis already does.
    let _memo = super::replay_memo::begin_analysis_replay_memo();
    continue_plan::<REUSE_SELECTED>(
        &PlanContext::new(source, profile, root, limit, control),
        source.clone(),
        Some(root),
        ConditionalPlan::new(source.clue_tokens),
        // Inverse-planning certificates deliberately use a lower-order
        // convention policy. Asking that proof to run strategic forecasts
        // again would multiply historical proof work and change its model.
        !super::inverse_planning::is_active(),
        BranchBudgets::INITIAL,
    )
}

pub(crate) fn project_leaf_projection(
    source: &PlayerView,
    profile: HGroupProfile,
    root: Action,
    control: &crate::AnalysisControl,
) -> Result<(SymbolicLineOutcome, super::plan::ProjectionEvidence), crate::AnalysisStopped> {
    let plan = continue_plan::<true>(
        &PlanContext::new(source, profile, root, LEAF_ACTION_LIMIT, control),
        source.clone(),
        Some(root),
        ConditionalPlan::new(source.clue_tokens),
        false,
        BranchBudgets::INITIAL,
    )?;
    Ok((plan.summarize(), plan.into_evidence()))
}

/// One bounded strategic choice for a modeled player inside a forecast,
/// from `source`, the original observer: the planner's root comparator over
/// the actor's admitted candidates, each forecast by the leaf policy (which
/// never recursively calls this chooser). See
/// [`crate::planner::choose_forecast_action`] for `excluded`.
pub(crate) fn choose_follow_up(
    source: &PlayerView,
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    control: &crate::AnalysisControl,
    excluded: &[Action],
) -> Result<Option<Action>, crate::AnalysisStopped> {
    crate::planner::choose_forecast_action(
        source,
        deductions,
        profile,
        control,
        excluded,
        |action| project_leaf_projection(deductions.view(), profile, action, control),
    )
}

/// What stays fixed for one projected line and all its branches.
struct PlanContext<'a> {
    /// The root observer, from whose view every checkpoint is assessed.
    source: &'a PlayerView,
    profile: HGroupProfile,
    /// The most actions the line projects.
    limit: u8,
    control: &'a crate::AnalysisControl,
    baseline: super::frontier_value::LineBaseline<'a>,
}

impl<'a> PlanContext<'a> {
    fn new(
        source: &'a PlayerView,
        profile: HGroupProfile,
        root: Action,
        limit: u8,
        control: &'a crate::AnalysisControl,
    ) -> Self {
        Self {
            source,
            profile,
            limit,
            control,
            baseline: super::frontier_value::LineBaseline::new(source, profile, root),
        }
    }

    fn evaluate(&self, frontier: &PlayerView) -> Option<crate::ProjectedPositionValue> {
        super::frontier_value::evaluate_with(frontier, &self.baseline)
    }

    /// Records the checkpoint at `frontier`, just reached by `plan`'s last
    /// step, and the first rotation when that step completes one.
    fn record_checkpoint(&self, plan: &mut ConditionalPlan, frontier: &PlayerView) {
        let value = self.evaluate(frontier);
        plan.record_checkpoint(value);
        if plan.len() == self.source.hands.len() {
            plan.record_rotation(value);
        }
    }
}

/// Work bounds that a branching step divides among its branches: leaves of
/// exhaustive discard reveals and private-hand worlds.
#[derive(Clone, Copy)]
struct BranchBudgets {
    reveal: usize,
    private: usize,
}

impl BranchBudgets {
    const INITIAL: Self = Self {
        reveal: MAX_REVEAL_LEAVES,
        private: PRIVATE_WORLD_BUDGET,
    };
}

/// How a projected clue's admission checks settle.
enum ClueAdmission {
    /// The clue is projected; its reading is kept for diagnostics.
    Proceed {
        kind: Option<crate::HGroupMoveKind>,
        response: Option<(PlayerId, CardId)>,
    },
    /// The actor discards instead (see `clue_admission`).
    AssumeDiscard(Action),
    /// An open check stops the forecast.
    Unresolved,
}

#[expect(clippy::too_many_lines)]
fn continue_plan<const REUSE_SELECTED: bool>(
    cx: &PlanContext<'_>,
    mut public: PlayerView,
    mut action: Option<Action>,
    mut plan: ConditionalPlan,
    strategic: bool,
    budgets: BranchBudgets,
) -> Result<ConditionalPlan, crate::AnalysisStopped> {
    #[cfg(test)]
    let _profile = crate::test_profile::span("symbolic_projection");
    let (source, profile, control) = (cx.source, cx.profile, cx.control);
    // The final part of each iteration already compiles the next actor's
    // perspective to select their action. Keep that exact immutable result for
    // execution; the public state does not change between selection and use.
    let mut selected_perspective = None;
    // The current actor discards only because the forecast cannot read the
    // clue they would prefer.
    let mut assumed = false;
    while let Some(current) = action {
        control.checkpoint()?;
        if public.status != hanabi_core::GameStatus::InProgress {
            plan.stop_at(PlanFrontier::Terminal);
            break;
        }
        if plan.len() >= usize::from(cx.limit) {
            plan.stop_at(PlanFrontier::Limit);
            break;
        }
        let actor = public.current_player;
        let Some(projected) = selected_perspective.take().or_else(|| {
            PerspectiveProjector::new(&public, profile)
                .project_with_evidence(actor, PerspectiveDepth::NestedRecipients)
        }) else {
            plan.stop_at(PlanFrontier::ProjectionUnavailable);
            break;
        };
        plan.record_assumptions(&projected.assumptions);
        let actor_deductions = projected.deductions;
        let actor_replay = projected.replay;
        // A teammate sees the forecaster's clued cards; the forecaster does
        // not. Whether they would newly touch a card that one of those may
        // duplicate depends on a face the forecast cannot know, so the clue
        // is not credited (p4v0s2 #33: Cathy's 4 to Bob's yellow 4 while
        // Alice's clued 4 is yellow 4 or green 4). A private branch that
        // assigns the forecaster's card has settled the question.
        if let Action::Clue { target, clue } = current
            && actor != public.observer
            && target != public.observer
            && public.hands[target.index()].iter().any(|card| {
                !public.history.iter().any(|entry| {
                    matches!(&entry.event, hanabi_core::ObservedEvent::Clued { touched, .. } if touched.contains(&card.id))
                })
                    && card.identity.is_some_and(|identity| {
                        clue.matches(identity)
                            && super::identity::is_eventually_useful(&public, identity)
                            && projected.source_ambiguous.iter().any(|(own, identities)| {
                                identities.contains(identity)
                                    && public.hands[public.observer.index()]
                                        .iter()
                                        .any(|held| held.id == *own && held.identity.is_none())
                            })
                    })
            })
        {
            plan.stop_at(PlanFrontier::InterpretationBranch);
            break;
        }
        let mut clue_kind = None;
        let mut clue_response = None;
        if matches!(current, Action::Clue { .. }) {
            match clue_admission(
                cx,
                &public,
                &mut plan,
                (actor, current),
                &actor_deductions,
                &actor_replay,
                strategic,
            )? {
                ClueAdmission::Proceed { kind, response } => {
                    clue_kind = kind;
                    clue_response = response;
                }
                ClueAdmission::AssumeDiscard(choice) => {
                    assumed = true;
                    action = Some(choice);
                    continue;
                }
                ClueAdmission::Unresolved => {
                    plan.stop_at(PlanFrontier::InterpretationBranch);
                    break;
                }
            }
        }
        let actor_inferences = infer_h_group_from_replay(&actor_deductions, actor_replay, profile);
        plan.record_window(super::action_schedule::ActionWindow::from_inferences(
            actor_deductions.view(),
            &actor_inferences,
        ));
        let dependencies = actor_inferences
            .projection_requirements
            .iter()
            .filter(|requirement| requirement.action == current)
            .map(|requirement| super::projection_requirements::assess(&public, requirement))
            .collect();
        if !plan.assess_dependencies(dependencies) {
            plan.stop_at(PlanFrontier::InterpretationBranch);
            break;
        }
        // A convention may tell a future player to try a newly drawn card,
        // but cannot reveal that draw's physical identity to the root observer.
        // Stop before crediting a successful play, discard token, or new draw.
        let unresolved_draw = matches!(current, Action::Play(card) | Action::Discard(card)
            if super::identity::sight_of(&public, card).is_hidden()
                && !source.hands.iter().flatten().any(|known| known.id == card));
        let transition = (!unresolved_draw)
            .then(|| {
                apply_symbolic_action(
                    &public,
                    &actor_deductions,
                    &actor_inferences,
                    actor,
                    current,
                )
            })
            .flatten();
        let Some((after, mut consequences)) = transition else {
            if let Action::Discard(card) = current {
                let reading = observer_reading(&public, profile);
                if let Some(domain) = safe_discard_domain(&public, reading.as_ref(), profile, card)
                {
                    if domain.len() <= budgets.reveal && !super::inverse_planning::is_active() {
                        return reveal_safe_discard::<REUSE_SELECTED>(
                            cx,
                            &public,
                            plan,
                            (actor, card),
                            domain,
                            strategic,
                            budgets,
                        );
                    }
                    // The face is unknown, but the discard's resource effect
                    // and lack of card loss are established. Record that
                    // action, not an unexecuted hazardous frontier. Revealing
                    // the face may change card counting/transfer inferences,
                    // so do not invent a concrete public event or endpoint.
                    plan.push(
                        public.turn,
                        ProjectedAction {
                            actor,
                            action: current,
                        },
                        ProjectedConsequences::discard(public.clue_tokens),
                    );
                    plan.record_interpretation(Some(domain));
                    plan.stop_at(PlanFrontier::SafeDiscardReveal);
                    plan.assess(None);
                    control.checkpoint()?;
                    return Ok(plan);
                }
                record_unresolved_discard(
                    cx,
                    &public,
                    &mut plan,
                    (actor, card),
                    &actor_inferences,
                    reading.as_ref(),
                    strategic,
                );
            }
            plan.stop_at(PlanFrontier::IdentityBranch);
            break;
        };
        consequences.assumed = assumed;
        if let Action::Discard(card) = current {
            (
                consequences.save_principle_violation,
                consequences.bottom_deck_risk,
            ) = important_discard(&public, profile, card);
            // The actor may have the clue this forecast could not read, so the
            // line must not be charged with a loss that only this forecast's
            // missing card implies, nor credited with avoiding it.
            if consequences.assumed {
                consequences.possible_bottom_deck_risk = consequences.bottom_deck_risk.take();
            }
        }
        if consequences.score_gain > 0
            && let Action::Play(card) = current
            && let Some(played) =
                symbolic_identity(&public, &actor_deductions, &actor_inferences, card)
            && let Some(alternative) =
                super::frontier_value::conditional_successor(source, &after, profile, played)
        {
            plan.add_alternative(alternative);
        }
        if matches!(current, Action::Clue { .. }) && crate::diagnostics::enabled() {
            record_clue_meaning(
                source,
                &public,
                &after,
                profile,
                (actor, current),
                clue_kind,
                clue_response,
            );
        }
        plan.push(
            public.turn,
            ProjectedAction {
                actor,
                action: current,
            },
            consequences,
        );
        plan.record_interpretation(match current {
            Action::Play(card) | Action::Discard(card) => actor_inferences
                .cards
                .iter()
                .find(|note| note.card == card)
                .map(|note| note.identities)
                .or_else(|| actor_deductions.possible_identities(card)),
            Action::Clue { .. } => None,
        });
        public = after;
        cx.record_checkpoint(&mut plan, &public);
        if public.status != hanabi_core::GameStatus::InProgress {
            plan.stop_at(PlanFrontier::Terminal);
            break;
        }
        if plan.len() >= usize::from(cx.limit) {
            plan.stop_at(PlanFrontier::Limit);
            break;
        }
        let next = public.current_player;
        match super::private_policy::threatened_chop(
            source,
            &public,
            profile,
            budgets.private,
            control,
        )? {
            super::private_policy::Split::Unneeded => {}
            super::private_policy::Split::Unresolved => {
                plan.stop_at(PlanFrontier::InterpretationBranch);
                break;
            }
            super::private_policy::Split::Worlds(worlds) => {
                return split_private_worlds::<REUSE_SELECTED>(
                    cx, &public, plan, next, worlds, budgets,
                );
            }
        }
        let Some(projected) = PerspectiveProjector::new(&public, profile)
            .project_with_evidence(next, PerspectiveDepth::NestedRecipients)
        else {
            plan.stop_at(PlanFrontier::ProjectionUnavailable);
            break;
        };
        plan.record_assumptions(&projected.assumptions);
        assumed = false;
        action = if strategic {
            choose_follow_up(&public, &projected.deductions, profile, control, &[])?
        } else {
            select_h_group_action(&projected.deductions, profile)
        };
        if REUSE_SELECTED {
            selected_perspective = Some(projected);
        }
    }
    let value = final_assessment(cx, &public, &plan);
    control.checkpoint()?;
    plan.assess(value);
    Ok(plan)
}

/// Checks a projected clue as its giver would before giving it. A clue with
/// an open check is projected only if those checks are supported.
///
/// A teammate's clue that makes the forecaster themself, as the next player,
/// play a card they cannot see can be neither played out nor ruled out, so it
/// is not that teammate's projected move. If they would otherwise discard,
/// they do (p4v0s3 #18: before #26 Alice's yellow to Donald would Eject Bob
/// through his own unseen hand; she discards instead). If they have another
/// clue, which one they give is unknown and the forecast stops: crediting the
/// second choice overturned the reviewed play at p4v0s1 #18.
fn clue_admission(
    cx: &PlanContext<'_>,
    public: &PlayerView,
    plan: &mut ConditionalPlan,
    (actor, current): (PlayerId, Action),
    actor_deductions: &LogicalDeductions,
    actor_replay: &super::model::HGroupState,
    strategic: bool,
) -> Result<ClueAdmission, crate::AnalysisStopped> {
    let profile = cx.profile;
    let compiled = super::prospective::with_prospective_analysis_cache(
        actor_deductions.view(),
        profile,
        || super::candidate_pipeline::compile(actor_deductions, profile, actor_replay),
    );
    let admitted = compiled
        .admitted
        .iter()
        .find(|candidate| candidate.action == current);
    let proceed = if crate::diagnostics::enabled() {
        ClueAdmission::Proceed {
            kind: admitted.and_then(|candidate| candidate.move_kind()),
            response: admitted.and_then(|candidate| candidate.required_response()),
        }
    } else {
        ClueAdmission::Proceed {
            kind: None,
            response: None,
        }
    };
    let checks = match admitted {
        Some(candidate) => candidate.conditional().then(|| candidate.checks()),
        None => compiled
            .rejected
            .iter()
            .find(|rejection| rejection.action == current)
            .and_then(|rejection| rejection.validation),
    };
    let Some(checks) = checks else {
        return Ok(proceed);
    };
    let requirement = super::projection_requirements::ProjectionRequirement {
        actor,
        action: current,
        evidence_turn: public.turn,
        kind: super::projection_requirements::ProjectionRequirementKind::ClueAdmission { checks },
    };
    let assessment = super::projection_requirements::assess(public, &requirement);
    if strategic
        && plan.len() > 0
        && matches!(
            assessment.status,
            super::projection_requirements::DependencyStatus::Conditional { .. }
        )
        // Only the check the forecaster's own hidden card leaves
        // open; other open checks still stop the forecast.
        && actor.next_player(public.hands.len()) == cx.source.observer
        && checks.iter().all(|check| {
            (check.verdict == crate::PrincipleVerdict::Unresolved)
                == (check.principle == crate::CluePrinciple::ResponseSafety)
        })
        && let Some(choice) =
            choose_follow_up(public, actor_deductions, profile, cx.control, &[current])?
        && matches!(choice, Action::Discard(_))
    {
        return Ok(ClueAdmission::AssumeDiscard(choice));
    }
    Ok(if plan.assess_dependencies(vec![assessment]) {
        proceed
    } else {
        ClueAdmission::Unresolved
    })
}

/// Branches on every face a certainly safe discard can reveal. Branch
/// histories are alternatives, not a fabricated common public state: keep
/// every branch for aligned comparison and expose only their common prefix.
fn reveal_safe_discard<const REUSE_SELECTED: bool>(
    cx: &PlanContext<'_>,
    public: &PlayerView,
    mut plan: ConditionalPlan,
    (actor, card): (PlayerId, CardId),
    domain: crate::IdentitySet,
    strategic: bool,
    budgets: BranchBudgets,
) -> Result<ConditionalPlan, crate::AnalysisStopped> {
    let (profile, control) = (cx.profile, cx.control);
    let prefix = plan.clone();
    for identity in domain.iter() {
        control.checkpoint()?;
        let after = ProspectiveTransition::discard(public, actor, card, identity);
        let mut branch = prefix.clone();
        branch.push(
            public.turn,
            ProjectedAction {
                actor,
                action: Action::Discard(card),
            },
            ProjectedConsequences::discard(public.clue_tokens),
        );
        branch.record_interpretation(Some(domain));
        cx.record_checkpoint(&mut branch, &after);
        // Leaf comparisons need the known post-discard resources, not another
        // tree of policy searches. Retain every possible checkpoint at this
        // work boundary. Strategic callers continue the line.
        if !strategic {
            branch.stop_at(PlanFrontier::Limit);
            plan.add_discard_branch(public.turn, card, identity, branch);
            continue;
        }
        let next = if branch.len() < usize::from(cx.limit)
            && after.status == hanabi_core::GameStatus::InProgress
        {
            PerspectiveProjector::new(&after, profile)
                .project(after.current_player, PerspectiveDepth::NestedRecipients)
                .map(|(d, _)| choose_follow_up(&after, &d, profile, control, &[]))
                .transpose()?
                .flatten()
        } else {
            branch.stop_at(if after.status == hanabi_core::GameStatus::InProgress {
                PlanFrontier::Limit
            } else {
                PlanFrontier::Terminal
            });
            None
        };
        branch = continue_plan::<REUSE_SELECTED>(
            cx,
            after,
            next,
            branch,
            strategic,
            BranchBudgets {
                reveal: budgets.reveal / domain.len(),
                ..budgets
            },
        )?;
        plan.add_discard_branch(public.turn, card, identity, branch);
    }
    plan.record_branch_rotation(cx.source.player_count());
    Ok(plan)
}

/// An unexecuted unknown discard is not evidence of zero loss. Keep it as a
/// possible hazard without inventing an identity, spending the turn, or
/// crediting a token/draw.
fn record_unresolved_discard(
    cx: &PlanContext<'_>,
    public: &PlayerView,
    plan: &mut ConditionalPlan,
    (actor, card): (PlayerId, CardId),
    actor_inferences: &super::model::HGroupInferences,
    reading: Option<&ObserverReading>,
    strategic: bool,
) {
    let profile = cx.profile;
    let risk = reading.is_none_or(|(deductions, source_inferred)| {
        super::chop_safety::discard_domain(deductions, source_inferred, profile, card).is_none_or(
            |identities| {
                identities.iter().any(|identity| {
                    super::identity::is_eventually_useful(public, identity)
                        // Losing a last copy is a distinct critical-card
                        // risk, not a risk that its other copy is bottom
                        // deck. Do not count unknown 5s as BDR evidence.
                        && !public.is_last_copy(identity)
                        && !public.hands.iter().flatten().any(|other| {
                            other.id != card
                                && (other.identity == Some(identity)
                                    || source_inferred.cards.iter().any(|note| {
                                        note.card == other.id
                                            && note.identities
                                                == crate::IdentitySet::singleton(identity)
                                    }))
                        })
                })
            },
        )
    });
    let required_protection = super::prospective::projected_h_group_replay(public, profile, actor)
        .is_some_and(|(deductions, replay)| {
            super::decision::emergency_discard_is_required(
                deductions.view(),
                actor_inferences,
                &replay,
                profile,
            )
        });
    plan.record_unresolved_discard(
        card,
        risk,
        required_protection,
        strategic || plan.len() == 0,
    );
}

/// Exhaustive private alternatives use the same bounded convention
/// continuation as leaf comparisons, rather than multiplying a fresh
/// strategic search in every world.
fn split_private_worlds<const REUSE_SELECTED: bool>(
    cx: &PlanContext<'_>,
    public: &PlayerView,
    mut plan: ConditionalPlan,
    next: PlayerId,
    worlds: Vec<Vec<(CardId, Card)>>,
    budgets: BranchBudgets,
) -> Result<ConditionalPlan, crate::AnalysisStopped> {
    let count = worlds.len();
    let prefix = plan.clone();
    for assignments in worlds {
        cx.control.checkpoint()?;
        let mut world = public.clone();
        for (card, identity) in &assignments {
            for held in world.hands.iter_mut().flatten().filter(|c| c.id == *card) {
                held.identity = Some(*identity);
            }
        }
        let Some(projected) = PerspectiveProjector::new(&world, cx.profile)
            .project_with_evidence(next, PerspectiveDepth::NestedRecipients)
        else {
            let mut unavailable = prefix;
            unavailable.stop_at(PlanFrontier::ProjectionUnavailable);
            return Ok(unavailable);
        };
        let action = select_h_group_action(&projected.deductions, cx.profile);
        let branch = continue_plan::<REUSE_SELECTED>(
            cx,
            world,
            action,
            prefix.clone(),
            false,
            BranchBudgets {
                private: budgets.private / count,
                ..budgets
            },
        )?;
        plan.add_private_branch(public.turn, next, assignments, branch);
    }
    plan.record_branch_rotation(cx.source.player_count());
    Ok(plan)
}

/// Diagnostics only: the giver's reading of a forecast clue, from the giver's
/// own perspective after the clue (they see every hand but their own).
fn record_clue_meaning(
    source: &PlayerView,
    before: &PlayerView,
    after: &PlayerView,
    profile: HGroupProfile,
    (giver, action): (PlayerId, Action),
    kind: Option<crate::HGroupMoveKind>,
    response: Option<(PlayerId, hanabi_core::CardId)>,
) {
    let signals_at = |view: &PlayerView, turn| -> Vec<crate::HGroupSignal> {
        PerspectiveProjector::new(view, profile)
            .project_with_evidence(giver, PerspectiveDepth::NestedRecipients)
            .map_or_default(|projected| {
                infer_h_group_from_replay(&projected.deductions, projected.replay, profile)
                    .signals
                    .into_iter()
                    .filter(|signal| signal.turn == turn)
                    .collect()
            })
    };
    let signals = signals_at(after, before.turn);
    // Recognition names a duplicated blind-play only once it happens, so read
    // the clue's required response as played.
    // https://hanabi.github.io/level-17/#the-duplicitous-blind-play
    let duplication = response.and_then(|(player, card)| {
        let identity = after
            .identity(card)
            .filter(|identity| is_playable_now(after, *identity))?;
        let played = ProspectiveTransition::play(after, player, card, identity, true);
        signals_at(&played, after.turn)
            .into_iter()
            .find(|signal| {
                matches!(
                    signal.kind,
                    crate::HGroupMoveKind::DuplicitousBlindPlay
                        | crate::HGroupMoveKind::DuplicitousTempo
                        | crate::HGroupMoveKind::AssistedTrashChopMove
                        | crate::HGroupMoveKind::TimeTravelChopMove
                ) && signal.cards.contains(&card)
            })
            .map(|signal| (signal.kind, identity))
    });
    crate::diagnostics::record_clue_meaning(
        source,
        before,
        (giver, action),
        kind,
        response,
        signals,
        duplication,
    );
}

/// Assess losses from the deciding observer's partial world, not the
/// discarder who cannot see their own card, and never the simulator's deck.
/// Sources:
/// <https://hanabi.github.io/beginner/save-principle/>
/// <https://hanabi.github.io/level-22/#phantom-playable-cards>
pub(super) fn important_discard(
    source: &PlayerView,
    profile: HGroupProfile,
    card: CardId,
) -> (Option<super::plan::SavePrincipleViolation>, Option<Card>) {
    use super::plan::SavePrincipleViolation as Loss;
    let observed = source.identity(card);
    if observed.is_some_and(|identity| !super::identity::is_eventually_useful(source, identity)) {
        return (None, None);
    }
    if observed.is_some_and(|identity| source.is_last_copy(identity)) {
        return (Some(Loss::CriticalCard), None);
    }
    let Ok(deductions) = LogicalDeductions::new(source.clone()) else {
        return (None, None);
    };
    let inferred = super::decision::infer_h_group(&deductions, profile);
    // A known replacement can support an intentional transfer. Merely having
    // an unknown slot which COULD contain another copy cannot justify a loss.
    let known = |id| {
        source
            .identity(id)
            .or_else(|| inferred.card(id).and_then(|note| note.identities.single()))
    };
    let Some(identity) = known(card) else {
        return (None, None);
    };
    if !super::identity::is_eventually_useful(source, identity) {
        return (None, None);
    }
    // Physical last-copy loss includes 5s, unlike the non-5 Critical Save
    // convention. BDR requires another copy that could be buried in the deck.
    if source.is_last_copy(identity) {
        return (Some(Loss::CriticalCard), None);
    }
    if source
        .hands
        .iter()
        .flatten()
        .any(|other| other.id != card && known(other.id) == Some(identity))
    {
        return (None, None);
    }
    if identity.rank == hanabi_core::Rank::Two {
        if inferred.unneeded_two_saves.contains(&identity) {
            // A teammate's discard showed they see the other copy.
            return (None, None);
        }
        return (Some(Loss::UniqueTwo), Some(identity));
    }
    if is_playable_now(source, identity) {
        return (Some(Loss::UniquePlayable), Some(identity));
    }
    let gotten = inferred.gotten();
    let gotten = &gotten;
    let connectors = source
        .hands
        .iter()
        .flat_map(|hand| {
            let position = super::hand::finesse_position(hand, gotten, 0).map(|card| card.id);
            hand.iter()
                .filter(move |candidate| {
                    super::was_clued_before(source, source.turn, candidate.id)
                        || Some(candidate.id) == position
                })
                .filter_map(|candidate| known(candidate.id))
        })
        .collect::<Vec<_>>();
    // All intervening ranks must be clued/promised or on Finesse Position.
    // Mere visibility is only Phantom Playability and is not this invariant.
    let save_violation = identity
        .connectors(source.stack_heights()[identity.suit.index()])
        .all(|connector| connectors.contains(&connector))
        .then_some(Loss::UniqueDelayedPlayable);
    // Even a distant connector can be stranded at the bottom of the deck.
    // Do not confuse absence of immediate Save urgency with a harmless loss.
    // https://hanabi.github.io/level-25/#the-load-clue
    (save_violation, Some(identity))
}

fn final_assessment(
    cx: &PlanContext<'_>,
    public: &PlayerView,
    plan: &ConditionalPlan,
) -> Option<crate::ProjectedPositionValue> {
    if plan.len() == cx.source.hands.len() {
        plan.first_rotation().map(|checkpoint| checkpoint.value)
    } else {
        cx.evaluate(public)
    }
}

#[cfg(test)]
fn has_unresolved_requirement(
    source: &PlayerView,
    inferred: &super::model::HGroupInferences,
    action: Action,
) -> bool {
    inferred
        .projection_requirements
        .iter()
        .filter(|requirement| requirement.action == action)
        .any(|requirement| {
            super::projection_requirements::assess(source, requirement).status
                != super::projection_requirements::DependencyStatus::Supported
        })
}

pub(super) fn apply_symbolic_action(
    source: &PlayerView,
    actor_deductions: &LogicalDeductions,
    actor_inferences: &super::model::HGroupInferences,
    actor: PlayerId,
    action: Action,
) -> Option<(PlayerView, ProjectedConsequences)> {
    let mut consequences = ProjectedConsequences::default();
    match action {
        Action::Clue { target, clue } => {
            let touched = touched_cards(source, target, clue)?;
            consequences.clues_spent = 1;
            Some((
                ProspectiveTransition::symbolic_clue_by(source, actor, target, clue, &touched),
                consequences,
            ))
        }
        Action::Play(card) => {
            let identity = symbolic_identity(source, actor_deductions, actor_inferences, card)?;
            let successful = is_playable_now(source, identity);
            if successful {
                consequences.score_gain = 1;
                if identity.rank.number() == 5 {
                    consequences.clues_gained = 1;
                }
            } else {
                consequences.strikes = 1;
            }
            Some((
                ProspectiveTransition::play(source, actor, card, identity, successful),
                consequences,
            ))
        }
        Action::Discard(card) => {
            let identity = symbolic_identity(source, actor_deductions, actor_inferences, card)?;
            Some((
                ProspectiveTransition::discard(source, actor, card, identity),
                ProjectedConsequences::discard(source.clue_tokens),
            ))
        }
    }
}

fn symbolic_identity(
    source: &PlayerView,
    deductions: &LogicalDeductions,
    inferences: &super::model::HGroupInferences,
    card: CardId,
) -> Option<Card> {
    source.identity(card).or_else(|| {
        inferences
            .card(card)
            .and_then(|inference| inference.identities.single())
            .or_else(|| {
                deductions
                    .possible_identities(card)
                    .and_then(crate::IdentitySet::single)
            })
    })
}

/// The root observer's own deductions and convention reading of a position.
type ObserverReading = (LogicalDeductions, super::model::HGroupInferences);

fn observer_reading(source: &PlayerView, profile: HGroupProfile) -> Option<ObserverReading> {
    let deductions = LogicalDeductions::new(source.clone()).ok()?;
    let inferred = super::decision::infer_h_group(&deductions, profile);
    Some((deductions, inferred))
}

/// Root-observer evidence only. "No BDR" alone is insufficient: a last-copy
/// loss is not BDR either. Every remaining face must be obsolete or have a
/// visible replacement. Save Principle exclusions remain conditional discard
/// knowledge, not invented exact identities or Good Touch notes on unclued cards.
fn safe_discard_domain(
    source: &PlayerView,
    reading: Option<&ObserverReading>,
    profile: HGroupProfile,
    card: CardId,
) -> Option<crate::IdentitySet> {
    let (deductions, inferred) = reading?;
    let domain = super::chop_safety::discard_domain(deductions, inferred, profile, card)?;
    domain
        .all_nonempty(|identity| {
            !super::identity::is_eventually_useful(source, identity)
                || source
                    .hands
                    .iter()
                    .flatten()
                    .any(|held| held.id != card && held.identity == Some(identity))
        })
        .then_some(domain)
}

/// Unlike `hand::touched_cards`, a blank card counts as touched when its clue
/// facts guarantee it, or when `source`'s card counting does (p4v0s1 #54: Bob
/// knows his clued 5 is green 5, so Alice's green to him touches it); a blank
/// card with contradictory facts gives `None`.
fn touched_cards(source: &PlayerView, target: PlayerId, clue: Clue) -> Option<Vec<CardId>> {
    let hand = source.hands.get(target.index())?;
    let mut counted = None;
    let mut touched = Vec::new();
    for card in hand {
        let matches = if let Some(identity) = card.identity {
            clue.matches(identity)
        } else {
            let identities = crate::IdentitySet::from_facts(card.clues);
            if identities.is_empty() {
                return None;
            }
            identities.iter().all(|identity| clue.matches(identity))
                // Building deductions is costly, so only a facts domain that
                // allows the clue asks for card counting.
                || (identities.iter().any(|identity| clue.matches(identity))
                    && counted
                        .get_or_insert_with(|| LogicalDeductions::new(source.clone()).ok())
                        .as_ref()
                        .and_then(|deductions| deductions.possible_identities(card.id))
                        .is_some_and(|domain| {
                            domain.all_nonempty(|identity| clue.matches(identity))
                        }))
        };
        if matches {
            touched.push(card.id);
        }
    }
    (!touched.is_empty()).then_some(touched)
}

#[cfg(test)]
mod tests;
