use hanabi_core::{Action, Card, CardId, Clue, PlayerId, PlayerView};

use crate::{LogicalDeductions, SymbolicLineOutcome};

use super::{
    ConditionalPlan, HGroupProfile, PerspectiveDepth, PerspectiveProjector, PlanFrontier,
    ProjectedAction, ProjectedConsequences, ProspectiveTransition, infer_h_group_from_replay,
    is_playable_now, select_h_group_action,
};

// Bound exhaustive reveal work, not convention alternatives: when this budget
// cannot cover a domain, retain an explicit frontier rather than sampling it.
const MAX_REVEAL_LEAVES: usize = 16;
/// The most actions a leaf-policy forecast projects.
const LEAF_ACTION_LIMIT: u8 = 32;
/// Bounds the private-hand worlds a line splits into before a teammate acts.
const PRIVATE_WORLD_BUDGET: usize = 32;

#[test]
fn reviewed_turn_thirty_compares_equal_elapsed_time() {
    let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
        "tests/fixtures/game-p4v0s1-before-turn11-revision.json"
    ))
    .unwrap();
    let state = replay.state_at_turn(29).unwrap();
    let source = state.view_for(state.current_player()).unwrap();
    let roots = [
        Action::Play(CardId::new(17)),
        Action::Clue {
            target: PlayerId::new(2),
            clue: Clue::Rank(hanabi_core::Rank::Four),
        },
    ];
    let mut values = Vec::new();
    for root in roots {
        let mut public = source.clone();
        for step in 0..4 {
            let (d, r) = PerspectiveProjector::new(&public, HGroupProfile::Max)
                .project(public.current_player, PerspectiveDepth::NestedRecipients)
                .unwrap();
            let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
            let action = if step == 0 {
                root
            } else if matches!(root, Action::Play(_)) && step >= 2 {
                Action::Discard(CardId::new(if step == 2 { 12 } else { 30 }))
            } else {
                select_h_group_action(&d, HGroupProfile::Max).unwrap()
            };
            public = apply_symbolic_action(&public, &d, &inferred, public.current_player, action)
                .unwrap()
                .0;
        }
        values.push(
            super::frontier_value::evaluate(&source, &public, HGroupProfile::Max, root).unwrap(),
        );
    }
    // User-reviewed counterfactuals, p4v0s1 turn 30: b5 / Save / discard /
    // discard versus 4s / r4 / Save / discard. No hidden draws are supplied.
    assert_eq!(values[0].score, values[1].score);
    assert!(values[1].playable_finesse_opportunities > values[0].playable_finesse_opportunities);
    assert!(values[1].development_preference(values[0], 1, 2));
    assert!(!values[0].development_preference(values[1], 2, 1));
    let analysis = crate::analyze_position(
        &source,
        crate::SupportedConvention::HGroup(HGroupProfile::Max),
        crate::PlannerConfig::default(),
    )
    .unwrap();
    assert_eq!(
        analysis.planner.best_action, roots[1],
        "{:#?}",
        analysis.planner
    );
    for root in roots {
        let result = analysis
            .planner
            .root_actions
            .iter()
            .find(|candidate| candidate.action == root)
            .unwrap();
        assert_eq!(result.symbolic_line.first_rotation.unwrap().actions, 4);
    }
}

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
) -> Result<(SymbolicLineOutcome, super::ProjectionEvidence), crate::AnalysisStopped> {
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
    let _memo = super::begin_analysis_replay_memo();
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
) -> Result<(SymbolicLineOutcome, super::ProjectionEvidence), crate::AnalysisStopped> {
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
    opportunities: super::frontier_value::RootOpportunities<'a>,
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
            opportunities: super::frontier_value::RootOpportunities::new(source, profile, root),
        }
    }

    fn evaluate(&self, frontier: &PlayerView) -> Option<crate::ProjectedPositionValue> {
        super::frontier_value::evaluate_with(
            self.source,
            frontier,
            self.profile,
            &self.opportunities,
        )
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

#[allow(clippy::too_many_lines)]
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
        plan.record_window(super::ActionWindow::from_inferences(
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
            if super::sight_of(&public, card).is_hidden()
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
    actor_replay: &super::HGroupState,
    strategic: bool,
) -> Result<ClueAdmission, crate::AnalysisStopped> {
    let profile = cx.profile;
    let compiled = super::with_prospective_analysis_cache(actor_deductions.view(), profile, || {
        super::candidate_pipeline::compile(actor_deductions, profile, actor_replay)
    });
    let admitted = compiled
        .admitted
        .iter()
        .find(|candidate| candidate.action == current);
    let proceed = if crate::diagnostics::enabled() {
        ClueAdmission::Proceed {
            kind: admitted.and_then(|candidate| candidate.move_kind()),
            response: admitted.and_then(|candidate| candidate.required_response),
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
    let requirement = super::ProjectionRequirement {
        actor,
        action: current,
        evidence_turn: public.turn,
        kind: super::ProjectionRequirementKind::ClueAdmission { checks },
    };
    let assessment = super::projection_requirements::assess(public, &requirement);
    if strategic
        && plan.len() > 0
        && matches!(
            assessment.status,
            super::DependencyStatus::Conditional { .. }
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
    actor_inferences: &super::HGroupInferences,
    reading: Option<&ObserverReading>,
    strategic: bool,
) {
    let profile = cx.profile;
    let risk = reading.is_none_or(|(deductions, source_inferred)| {
        super::chop_safety::discard_domain(deductions, source_inferred, profile, card).is_none_or(
            |identities| {
                identities.iter().any(|identity| {
                    super::is_eventually_useful(public, identity)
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
    let required_protection = super::projected_h_group_replay(public, profile, actor).is_some_and(
        |(deductions, replay)| {
            super::decision::emergency_discard_is_required(
                deductions.view(),
                actor_inferences,
                &replay,
                profile,
            )
        },
    );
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
    let signals = PerspectiveProjector::new(after, profile)
        .project_with_evidence(giver, PerspectiveDepth::NestedRecipients)
        .map_or_default(|projected| {
            infer_h_group_from_replay(&projected.deductions, projected.replay, profile)
                .signals
                .into_iter()
                .filter(|signal| signal.turn == before.turn)
                .collect()
        });
    crate::diagnostics::record_clue_meaning(source, before, giver, action, kind, response, signals);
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
) -> (Option<super::SavePrincipleViolation>, Option<Card>) {
    use super::SavePrincipleViolation as Loss;
    let observed = source.identity(card);
    if observed.is_some_and(|identity| !super::is_eventually_useful(source, identity)) {
        return (None, None);
    }
    if observed.is_some_and(|identity| source.is_last_copy(identity)) {
        return (Some(Loss::CriticalCard), None);
    }
    let Ok(deductions) = LogicalDeductions::new(source.clone()) else {
        return (None, None);
    };
    let inferred = super::infer_h_group(&deductions, profile);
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
    if !super::is_eventually_useful(source, identity) {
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
            let position = super::finesse_position(hand, gotten, 0).map(|card| card.id);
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
    inferred: &super::HGroupInferences,
    action: Action,
) -> bool {
    inferred
        .projection_requirements
        .iter()
        .filter(|requirement| requirement.action == action)
        .any(|requirement| {
            super::projection_requirements::assess(source, requirement).status
                != super::DependencyStatus::Supported
        })
}

pub(super) fn apply_symbolic_action(
    source: &PlayerView,
    actor_deductions: &LogicalDeductions,
    actor_inferences: &super::HGroupInferences,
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
    inferences: &super::HGroupInferences,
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
type ObserverReading = (LogicalDeductions, super::HGroupInferences);

fn observer_reading(source: &PlayerView, profile: HGroupProfile) -> Option<ObserverReading> {
    let deductions = LogicalDeductions::new(source.clone()).ok()?;
    let inferred = super::infer_h_group(&deductions, profile);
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
            !super::is_eventually_useful(source, identity)
                || source
                    .hands
                    .iter()
                    .flatten()
                    .any(|held| held.id != card && held.identity == Some(identity))
        })
        .then_some(domain)
}

/// Unlike `hand::touched_cards`, a blank card counts as touched when its clue
/// facts guarantee it; a blank card with contradictory facts gives `None`.
fn touched_cards(source: &PlayerView, target: PlayerId, clue: Clue) -> Option<Vec<CardId>> {
    let hand = source.hands.get(target.index())?;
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
        };
        if matches {
            touched.push(card.id);
        }
    }
    (!touched.is_empty()).then_some(touched)
}

#[cfg(test)]
mod tests {
    use crate::{IdentitySet, SymbolicStopReason};
    use hanabi_core::{FullState, PlayerId, standard_deck};

    use super::*;

    #[test]
    fn first_seed_projected_follow_up_preserves_the_reviewed_discharge() {
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "tests/fixtures/game-p4v0s1-before-turn18-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(33).unwrap();
        let source = state.view_for(PlayerId::new(1)).unwrap();
        let d = LogicalDeductions::new(source.clone()).unwrap();
        let inferred = super::super::infer_h_group(&d, HGroupProfile::Max);
        let after = apply_symbolic_action(
            &source,
            &d,
            &inferred,
            source.current_player,
            Action::Clue {
                target: PlayerId::new(0),
                clue: Clue::Rank(hanabi_core::Rank::Four),
            },
        )
        .unwrap()
        .0;
        let (d, _) = PerspectiveProjector::new(&after, HGroupProfile::Max)
            .project(after.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let yellow = super::super::h_group_clue_candidates(&d, HGroupProfile::Max)
            .into_iter()
            .find(|candidate| {
                candidate.action
                    == Action::Clue {
                        target: PlayerId::new(0),
                        clue: Clue::Suit(hanabi_core::Suit::Yellow),
                    }
            })
            .unwrap();
        let outcome = super::super::clue_outcome::scheduled_clue_outcome(
            d.view(),
            HGroupProfile::Max,
            &yellow,
        )
        .unwrap();
        assert_eq!(
            outcome.clue_efficiency, 2,
            "the reviewed response obtains r4 and r5"
        );
        assert!(outcome.demonstrated_trash.contains(&CardId::new(29)));
        assert_eq!(
            yellow.checks().good_touch.verdict,
            crate::PrincipleVerdict::Exception
        );
        let mut unsupported = outcome.clone();
        unsupported.demonstrated_trash.clear();
        let validation = super::super::principle_validation::validate(
            &d,
            HGroupProfile::Max,
            &super::super::replay_h_group(&d, HGroupProfile::Max),
            &yellow,
            Some(&unsupported),
        );
        assert_eq!(
            validation.checks.good_touch.verdict,
            crate::PrincipleVerdict::Fail
        );
        let action = choose_follow_up(
            d.view(),
            &d,
            HGroupProfile::Max,
            &crate::AnalysisControl::default(),
            &[],
        )
        .unwrap();
        assert_eq!(
            action,
            Some(Action::Clue {
                target: PlayerId::new(0),
                clue: Clue::Suit(hanabi_core::Suit::Yellow),
            })
        );
    }

    #[test]
    fn first_seed_projected_purple_five_keeps_its_direct_clue() {
        // Counterfactual from reviewed p4v0s1 turn 29, not a new optimal-move
        // oracle: playing r2 and then cluing r4 Prompts Donald's clued r3.
        // That Prompt must not also manufacture a Bluff on Cathy's p5.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "tests/fixtures/game-p4v0s1-before-turn18-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(28).unwrap();
        let mut view = state.view_for(PlayerId::new(0)).unwrap();
        for action in [
            Action::Play(CardId::new(26)),
            Action::Clue {
                target: PlayerId::new(3),
                clue: Clue::Rank(hanabi_core::Rank::Four),
            },
            Action::Discard(CardId::new(18)),
            Action::Play(CardId::new(13)),
        ] {
            let (d, replay) = PerspectiveProjector::new(&view, HGroupProfile::Max)
                .project(view.current_player, PerspectiveDepth::NestedRecipients)
                .unwrap();
            let inferred = infer_h_group_from_replay(&d, replay, HGroupProfile::Max);
            view = apply_symbolic_action(&view, &d, &inferred, view.current_player, action)
                .unwrap()
                .0;
        }
        let d = LogicalDeductions::new(view).unwrap();
        let action = Action::Clue {
            target: PlayerId::new(2),
            clue: Clue::Suit(hanabi_core::Suit::Purple),
        };
        let touched = [CardId::new(22)];
        let primary = super::super::prospective_clue_primary_interpretation(
            d.view(),
            HGroupProfile::Max,
            PlayerId::new(2),
            Clue::Suit(hanabi_core::Suit::Purple),
            &touched,
        );
        let hazard = super::super::prospective_clue_hazard(
            d.view(),
            HGroupProfile::Max,
            PlayerId::new(2),
            CardId::new(22),
            Clue::Suit(hanabi_core::Suit::Purple),
            &touched,
            true,
        );
        assert!(hazard.is_none());
        assert_eq!(
            primary.as_ref().unwrap().play_identities,
            IdentitySet::singleton(Card::new(
                hanabi_core::Suit::Purple,
                hanabi_core::Rank::Five
            ))
        );
        assert!(
            super::super::h_group_clue_candidates(&d, HGroupProfile::Max)
                .iter()
                .any(|c| c.action == action),
            "primary={primary:#?}; hazard={hazard:#?}"
        );
    }

    #[test]
    fn first_seed_projected_save_is_not_penalized_for_an_extra_unknown_turn() {
        // Real turn-23 alternative: the rank-2 line reaches Bob's turn 34
        // with Alice's critical y4 exposed. Do not treat a possible discard
        // later in the Save line as worse than a shorter unknown frontier.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "tests/fixtures/game-p4v0s1-before-turn18-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(22).unwrap();
        let mut view = state.view_for(PlayerId::new(2)).unwrap();
        let actions = [
            Action::Clue {
                target: PlayerId::new(0),
                clue: Clue::Rank(hanabi_core::Rank::Two),
            },
            Action::Play(CardId::new(14)),
            Action::Play(CardId::new(21)),
            Action::Discard(CardId::new(5)),
            Action::Play(CardId::new(25)),
            Action::Play(CardId::new(12)),
            Action::Play(CardId::new(26)),
            Action::Discard(CardId::new(16)),
            Action::Clue {
                target: PlayerId::new(1),
                clue: Clue::Rank(hanabi_core::Rank::Five),
            },
            Action::Play(CardId::new(13)),
            Action::Discard(CardId::new(1)),
        ];
        for action in actions {
            let (d, replay) = PerspectiveProjector::new(&view, HGroupProfile::Max)
                .project(view.current_player, PerspectiveDepth::NestedRecipients)
                .unwrap();
            let inferred = infer_h_group_from_replay(&d, replay, HGroupProfile::Max);
            view = apply_symbolic_action(&view, &d, &inferred, view.current_player, action)
                .unwrap()
                .0;
        }
        let (d, _) = PerspectiveProjector::new(&view, HGroupProfile::Max)
            .project(view.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let selected = choose_follow_up(
            d.view(),
            &d,
            HGroupProfile::Max,
            &crate::AnalysisControl::default(),
            &[],
        )
        .unwrap();
        assert!(
            matches!(selected, Some(Action::Clue { target, .. }) if target == PlayerId::new(0)),
            "{selected:?}"
        );
    }

    #[test]
    fn first_seed_turn_35_eliminates_discard_risk_without_an_exact_face() {
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "tests/fixtures/game-p4v0s1-before-turn18-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(34).unwrap();
        let view = state.view_for(PlayerId::new(2)).unwrap();
        let deductions = LogicalDeductions::new(view.clone()).unwrap();
        let inferred = super::super::infer_h_group(&deductions, HGroupProfile::Max);
        let domain = super::super::chop_safety::discard_domain(
            &deductions,
            &inferred,
            HGroupProfile::Max,
            CardId::new(18),
        )
        .unwrap();
        assert!(domain.len() > 1);
        assert!(
            domain.iter().all(|identity| {
                !super::super::is_eventually_useful(&view, identity)
                    || view
                        .hands
                        .iter()
                        .flatten()
                        .any(|held| held.identity == Some(identity))
            }),
            "{domain:?}"
        );
        let plan = project_h_group_plan(
            &view,
            HGroupProfile::Max,
            Action::Discard(CardId::new(18)),
            1,
        );
        assert_eq!(plan.summarize().discards, 1);
        assert_eq!(plan.summarize().clues_gained, 1);
        let evidence = plan.into_evidence();
        assert_eq!(evidence.discard_branches.len(), domain.len());
        for branch in &evidence.discard_branches {
            assert!(domain.contains(branch.identity));
            assert_eq!(branch.continuation.resources.tokens, 2);
            assert_eq!(
                branch.continuation.steps[0].interpreted_identities,
                Some(domain)
            );
            assert_eq!(branch.continuation.frontier, PlanFrontier::Limit);
            assert_eq!(branch.continuation.checkpoints[0].actions, 1);
        }
        let (_, leaf) = project_leaf_projection(
            &view,
            HGroupProfile::Max,
            Action::Discard(CardId::new(18)),
            &crate::AnalysisControl::default(),
        )
        .unwrap();
        assert_eq!(leaf.discard_branches.len(), domain.len());
        for branch in &leaf.discard_branches {
            assert_eq!(branch.continuation.checkpoints[0].value.clues, 2);
            assert!(branch.continuation.steps.len() <= view.hands.len());
        }
        assert!(evidence.unresolved_discard.is_none());
        // An ordinary unknown card with genuinely useful possibilities is
        // not certified trash by the absence of an observed misplay/loss.
        assert!(
            safe_discard_domain(
                &view,
                observer_reading(&view, HGroupProfile::Max).as_ref(),
                HGroupProfile::Max,
                CardId::new(31)
            )
            .is_none()
        );
        // A hidden last-copy 5 has no BDR in the narrow sense, but is not
        // safe to discard. Never certify safety from the BDR boolean alone.
        let bob = state.view_for(PlayerId::new(1)).unwrap();
        assert!(
            safe_discard_domain(
                &bob,
                observer_reading(&bob, HGroupProfile::Max).as_ref(),
                HGroupProfile::Max,
                CardId::new(19)
            )
            .is_none()
        );
        assert!(
            view.hands[2]
                .iter()
                .find(|held| held.id == CardId::new(18))
                .unwrap()
                .identity
                .is_none()
        );
    }

    #[test]
    fn reviewed_turn_eleven_distinguishes_blue_three_risk_from_yellow_trash() {
        // Human-reviewed p4v0s3 turn 11: 4s to Bob loses Donald's only
        // visible b3; the 3s Self-Bluff instead leaves Bob to discard y1.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "tests/fixtures/game-p4v0s3-before-turn1-purple-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(10).unwrap();
        let source = state.view_for(state.current_player()).unwrap();
        assert_eq!(
            important_discard(&source, HGroupProfile::Max, CardId::new(17)),
            (
                None,
                Some(Card::new(hanabi_core::Suit::Blue, hanabi_core::Rank::Three))
            )
        );
        assert_eq!(
            important_discard(&source, HGroupProfile::Max, CardId::new(5)),
            (None, None)
        );
        // Bob's p4 has a replacement in Cathy's hidden hand, but Cathy cannot
        // use that simulator truth. Donald, who sees both copies, can.
        let donald = state.view_for(PlayerId::new(3)).unwrap();
        assert_eq!(
            important_discard(&donald, HGroupProfile::Max, CardId::new(16)),
            (None, None)
        );
    }

    #[test]
    fn reviewed_fourth_replay_purple_allows_rank_three_self_bluff() {
        // Human-reviewed p4v0s3 turn 11: after Bob's purple clue, Cathy's
        // rank-3 clue to Donald is a Self-Bluff on Donald's newest card.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "tests/fixtures/game-p4v0s3-before-turn1-purple-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(9).unwrap();
        let mut public = state.view_for(state.current_player()).unwrap();
        for clue in [
            Clue::Suit(hanabi_core::Suit::Purple),
            Clue::Rank(hanabi_core::Rank::Three),
        ] {
            let action = Action::Clue {
                target: PlayerId::new(3),
                clue,
            };
            let (d, r) = PerspectiveProjector::new(&public, HGroupProfile::Max)
                .project(public.current_player, PerspectiveDepth::NestedRecipients)
                .unwrap();
            let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
            if matches!(clue, Clue::Rank(_)) {
                let analysis = crate::SupportedConvention::HGroup(HGroupProfile::Max).analyze(&d);
                assert!(
                    analysis
                        .actions
                        .iter()
                        .any(|candidate| candidate.action == action)
                );
            }
            public = apply_symbolic_action(&public, &d, &inferred, public.current_player, action)
                .unwrap()
                .0;
        }
        let (d, _) = PerspectiveProjector::new(&public, HGroupProfile::Max)
            .project(public.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        assert_eq!(
            select_h_group_action(&d, HGroupProfile::Max),
            Some(Action::Play(CardId::new(19)))
        );
    }

    #[test]
    fn reviewed_fourth_replay_turn_ten_projects_strategic_followups() {
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "tests/fixtures/game-p4v0s3-before-turn1-purple-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(9).unwrap();
        let source = state.view_for(state.current_player()).unwrap();
        for (target, suit) in [
            (3, hanabi_core::Suit::Purple),
            (2, hanabi_core::Suit::Green),
        ] {
            let plan = project_h_group_plan(
                &source,
                HGroupProfile::Max,
                Action::Clue {
                    target: PlayerId::new(target),
                    clue: Clue::Suit(suit),
                },
                4,
            );
            if suit == hanabi_core::Suit::Green {
                let mut counterfactual = replay.state_at_turn(9).unwrap();
                counterfactual
                    .apply(Action::Clue {
                        target: PlayerId::new(2),
                        clue: Clue::Suit(hanabi_core::Suit::Green),
                    })
                    .unwrap();
                counterfactual
                    .apply(Action::Clue {
                        target: PlayerId::new(3),
                        clue: Clue::Suit(hanabi_core::Suit::Purple),
                    })
                    .unwrap();
                let d = LogicalDeductions::new(counterfactual.view_for(PlayerId::new(3)).unwrap())
                    .unwrap();
                assert_eq!(
                    super::super::infer_h_group(&d, HGroupProfile::Max)
                        .connection
                        .map(|connection| connection.card),
                    Some(CardId::new(19))
                );
                assert_eq!(
                    plan.into_evidence().steps[1].projected.action,
                    Action::Clue {
                        target: PlayerId::new(3),
                        clue: Clue::Suit(hanabi_core::Suit::Purple)
                    }
                );
            }
        }
    }

    #[test]
    fn reviewed_purple_projection_does_not_invent_a_finesse_from_an_unseen_focus() {
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "tests/fixtures/game-p4v0s3-before-turn1-purple-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(9).unwrap();
        let source = state.view_for(state.current_player()).unwrap();
        let plan = project_h_group_plan(
            &source,
            HGroupProfile::Max,
            Action::Clue {
                target: PlayerId::new(3),
                clue: Clue::Suit(hanabi_core::Suit::Purple),
            },
            12,
        );
        assert_eq!(plan.into_evidence().maximum_strikes(), 0);
    }

    #[test]
    fn reviewed_purple_line_keeps_the_draw_blank() {
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "tests/fixtures/game-p4v0s3-before-turn1-purple-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(9).unwrap();
        let root = Action::Clue {
            target: PlayerId::new(3),
            clue: Clue::Suit(hanabi_core::Suit::Purple),
        };
        // Branch from the reviewed position, not the fixture's later history.
        let source = state.view_for(state.current_player()).unwrap();
        let mut public = source.clone();
        for action in [root, Action::Play(CardId::new(8))] {
            let (d, r) = PerspectiveProjector::new(&public, HGroupProfile::Max)
                .project(public.current_player, PerspectiveDepth::NestedRecipients)
                .unwrap();
            let notes = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
            public = apply_symbolic_action(&public, &d, &notes, public.current_player, action)
                .unwrap()
                .0;
        }
        let clue = Action::Clue {
            target: PlayerId::new(2),
            clue: Clue::Rank(hanabi_core::Rank::Two),
        };
        let touched = touched_cards(
            &public,
            PlayerId::new(2),
            Clue::Rank(hanabi_core::Rank::Two),
        )
        .unwrap();
        let after = ProspectiveTransition::symbolic_clue_by(
            &public,
            public.current_player,
            PlayerId::new(2),
            Clue::Rank(hanabi_core::Rank::Two),
            &touched,
        );
        for blank in public.hands[2]
            .iter()
            .filter(|card| card.identity.is_none())
        {
            assert!(!touched.contains(&blank.id));
            assert_eq!(
                after.hands[2]
                    .iter()
                    .find(|card| card.id == blank.id)
                    .unwrap()
                    .clues,
                blank.clues
            );
            if let hanabi_core::ObservedEvent::Clued {
                touched, untouched, ..
            } = &after.history.last().unwrap().event
            {
                assert!(!touched.contains(&blank.id));
                assert!(!untouched.contains(&blank.id));
            } else {
                panic!("expected clue event");
            }
        }
        let control = crate::AnalysisControl::default();
        let plan = continue_plan::<true>(
            &PlanContext::new(&public, HGroupProfile::Max, clue, 2, &control),
            public.clone(),
            Some(clue),
            ConditionalPlan::new(public.clue_tokens),
            false,
            BranchBudgets {
                reveal: 0,
                private: 32,
            },
        )
        .unwrap();
        let evidence = plan.into_evidence();
        assert_eq!(evidence.clue_branches, []);
        assert_eq!(evidence.steps[0].projected.action, clue);
        assert_eq!(
            evidence.steps[1].projected.action,
            Action::Play(CardId::new(20))
        );
    }

    #[test]
    fn priority_projection_does_not_prove_absence_from_a_blank_hand() {
        // Reviewed p4v0s415 turn 19, projected from Cathy: her hidden r5
        // cannot be used as either present or absent in Bob's visible hands.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(18).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let (outcome, evidence) = project_h_group_projection(
            &view,
            HGroupProfile::Max,
            Action::Clue {
                target: PlayerId::new(0),
                clue: Clue::Suit(hanabi_core::Suit::Purple),
            },
            32,
            &crate::AnalysisControl::default(),
        )
        .unwrap();
        assert_eq!(outcome.strikes, 0, "{outcome:?}");
        assert!(matches!(
            outcome.stop_reason,
            SymbolicStopReason::UnknownInterpretation | SymbolicStopReason::UnknownIdentity
        ));
        // Priority may select a different preceding play. Test the forbidden
        // inference, not the old policy's exact three-action prefix.
        assert!(
            !evidence.steps.iter().any(|step| {
                step.turn == 21 && step.projected.action == Action::Play(CardId::new(25))
            }),
            "do not execute Bob's unsupported blind play: {evidence:#?}"
        );
        let mut public = ProspectiveTransition::clue_by(
            &view,
            view.current_player,
            PlayerId::new(0),
            Clue::Suit(hanabi_core::Suit::Purple),
            &[CardId::new(19), CardId::new(24)],
        );
        for (actor, card, identity) in [
            (
                3,
                17,
                Card::new(hanabi_core::Suit::Red, hanabi_core::Rank::Four),
            ),
            (
                0,
                19,
                Card::new(hanabi_core::Suit::Purple, hanabi_core::Rank::One),
            ),
        ] {
            public = ProspectiveTransition::successful_play(
                &public,
                PlayerId::new(actor),
                CardId::new(card),
                identity,
            );
        }
        let (deductions, state) = PerspectiveProjector::new(&public, HGroupProfile::Max)
            .project(public.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let inferred = infer_h_group_from_replay(&deductions, state, HGroupProfile::Max);
        let play = Action::Play(CardId::new(25));
        assert!(has_unresolved_requirement(&public, &inferred, play));
        // Algorithmic domain boundary: if every blank excludes red, none can
        // redirect this r5 Priority interpretation. This is not a fixture edit.
        for card in public
            .hands
            .iter_mut()
            .flatten()
            .filter(|card| card.identity.is_none())
        {
            card.clues
                .add_negative_clue(Clue::Suit(hanabi_core::Suit::Red));
        }
        assert!(!has_unresolved_requirement(&public, &inferred, play));
    }

    #[test]
    fn clue_givers_blank_hand_does_not_create_a_charm_branch() {
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "tests/fixtures/game-p4v0s1-before-turn18-revision.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(0).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let target = PlayerId::new(2);
        let clue = Clue::Rank(hanabi_core::Rank::Four);
        let public = ProspectiveTransition::clue_by(
            &view,
            view.current_player,
            target,
            clue,
            &touched_cards(&view, target, clue).unwrap(),
        );
        let (d, r) = PerspectiveProjector::new(&public, HGroupProfile::Max)
            .project(public.current_player, PerspectiveDepth::NestedRecipients)
            .unwrap();
        let inferred = infer_h_group_from_replay(&d, r, HGroupProfile::Max);
        let action = Action::Play(CardId::new(4));
        // September 10 clarification: the giver cannot supply an unknown
        // connector. No invented negative clue facts are needed to rule it out.
        assert!(!has_unresolved_requirement(&public, &inferred, action));
    }

    #[test]
    fn reviewed_save_continues_through_the_next_policy_choice() {
        // p4v0s2 turn 8: test projection mechanics, not optimality of the Save.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(7).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let root = Action::Clue {
            target: PlayerId::new(2),
            clue: Clue::Rank(hanabi_core::Rank::Two),
        };
        let plan = project_h_group_plan(&view, HGroupProfile::Max, root, 32);
        assert!(plan.len() > 1, "must advance beyond the root clue");
        assert!(plan.len() <= 32);
    }

    #[test]
    fn reusing_selected_perspectives_preserves_complete_projection_evidence() {
        // A reviewed replay branch, used only to compare implementations, not
        // to assert that the Save is strategically preferred.
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(include_str!(
            "../../../hanabi-protocol/tests/fixtures/game-p4v0s2.json"
        ))
        .unwrap();
        let state = replay.state_at_turn(7).unwrap();
        let view = state.view_for(state.current_player()).unwrap();
        let root = Action::Clue {
            target: PlayerId::new(2),
            clue: Clue::Rank(hanabi_core::Rank::Two),
        };
        for limit in [0, 1, 2, 16] {
            let control = crate::AnalysisControl::default();
            let original = project_h_group_plan_with_control::<false>(
                &view,
                HGroupProfile::Max,
                root,
                limit,
                &control,
            )
            .unwrap();
            let reused = project_h_group_plan_with_control::<true>(
                &view,
                HGroupProfile::Max,
                root,
                limit,
                &control,
            )
            .unwrap();
            assert_eq!(original, reused, "projection horizon {limit}");
        }
    }

    #[test]
    fn unknown_root_identity_ends_the_line_at_a_symbolic_branch() {
        let state = FullState::new_standard(2, standard_deck()).unwrap();
        let view = state.view_for(PlayerId::new(0)).unwrap();
        let outcome = project_h_group_line(
            &view,
            HGroupProfile::Max,
            Action::Play(view.hands[0][0].id),
            32,
        );

        assert_eq!(outcome.actions, 0);
        assert_eq!(outcome.stop_reason, SymbolicStopReason::UnknownIdentity);
    }

    #[test]
    fn symbolic_action_limit_has_a_distinct_stop_reason() {
        let state = FullState::new_standard(2, standard_deck()).unwrap();
        let view = state.view_for(PlayerId::new(0)).unwrap();
        let outcome = project_h_group_line(
            &view,
            HGroupProfile::Max,
            Action::Play(view.hands[0][0].id),
            0,
        );

        assert_eq!(outcome.actions, 0);
        assert_eq!(outcome.stop_reason, SymbolicStopReason::Limit);
    }
}
