use hanabi_core::{Action, Card, CardId, PlayerId, PlayerView, Rank};

use super::{
    candidate::{ClueProposal, CluePurpose},
    clue_outcome::clue_line_value,
    hand::card_owner,
    identity::{is_eventually_useful, is_playable_at, is_playable_now},
    line_state::{ProjectedLineState, projected_line_state},
    move_kind::HGroupMoveKind,
    outcome::{LineOutcome, RecipientCardDisposition},
    prospective::compiled_baseline_team,
    rules::{HGroupRuleId, rule_enabled},
};
use crate::{HGroupProfile, IdentitySet, LogicalDeductions, h_group::prospective::ProspectiveClue};

const TEAM_ACTION_COVERAGE_PENALTY: u16 = 80;
const TEAM_ACTION_COUNT_PENALTY: u16 = 100;
const CLUE_EFFICIENCY_DEFICIT_PENALTY: u16 = 80;
const TEAM_MULTI_CARD_PROTECTION_BONUS: u16 = 80;
const TEAM_ACTION_DELAY_PENALTY: u16 = 2;
const TEAM_OCCUPIED_TARGET_PENALTY: u16 = 20;
const PLAY_OVER_SAVE_PENALTY: u16 = 80;
const CRITICAL_CHOP_DEADLINE_PENALTY: u16 = 80;
const BOTTOM_DECK_RISK_PROTECTION_BONUS: u16 = 80;
/// Moving a chop onto a worse bottom-deck risk costs what protecting one earns.
const WORSENED_CHOP_EXPOSURE_PENALTY: u16 = BOTTOM_DECK_RISK_PROTECTION_BONUS;
const UNNECESSARY_CONNECTION_COMPLEXITY_PENALTY: u16 = 24;
const STALLED_MULTI_STEP_CONNECTION_PENALTY: u16 = 280;
// A heuristic cost for destroying a verified positional opportunity while
// postponing it in favor of a recoverable direct clue. Not a Bluff bonus.
const POSITIONAL_OPPORTUNITY_LOSS_PENALTY: u16 = 40;
/// Each blind play the clue forgoes is a lost positional opportunity.
const FOREGONE_BLIND_PLAY_PENALTY: u16 = POSITIONAL_OPPORTUNITY_LOSS_PENALTY;
/// Each conditional Prompt chain the clue keeps open is worth what losing a
/// positional opportunity costs.
const CONDITIONAL_PROMPT_CHAIN_BONUS: u16 = POSITIONAL_OPPORTUNITY_LOSS_PENALTY;

/// `weight` once per `count`, saturating.
fn scaled(weight: u16, count: usize) -> u16 {
    weight.saturating_mul(u16::try_from(count).unwrap_or(u16::MAX))
}

impl LineOutcome {
    /// The actions the line establishes: its convention's count when that
    /// is known, and never fewer than the actions it covers.
    fn effective_action_count(&self) -> usize {
        self.convention_action_count
            .unwrap_or(self.action_coverage)
            .max(self.action_coverage)
    }
}

/// Compares whole clue outcomes after ordinary legality and convention
/// interpretation have produced the candidate set.
///
/// [Level 6's Clarity Principle](https://hanabi.github.io/level-6/#clarity-principle-part-1)
/// prefers the least complicated route when both the promised actions and
/// every clued card's owner-visible identity superposition are identical. Its
/// broader [Part 2](https://hanabi.github.io/level-6/#clarity-principle-part-2)
/// is represented by the general penalties for confusing, stalled multi-step
/// connections. Team action coverage separately rewards a clue that establishes
/// useful future actions for more than one teammate.
pub(super) fn apply_strategic_clue_values(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    candidates: &mut [ClueProposal],
) {
    if !rule_enabled(profile, HGroupRuleId::TempoCluesAndClarity) {
        return;
    }
    // Burns are deliberately useless clues: they get no cards and start no
    // line, so team value has nothing to compare. Their own score already
    // prefers re-cluing a known playable card.
    // https://hanabi.github.io/level-8/#burning-end-game-stalling
    if candidates
        .iter()
        .all(|candidate| candidate.move_kind() == Some(HGroupMoveKind::Burn))
    {
        return;
    }
    let Some(comparison) = StrategicComparison::new(deductions, profile, candidates) else {
        return;
    };
    for (index, candidate) in candidates.iter_mut().enumerate() {
        comparison.adjust(index, candidate);
    }
    rank_below_owner_refinements(candidates, &comparison.values);
}

/// What every candidate's adjustment compares against: each candidate's line
/// and the best of them on each measure.
struct StrategicComparison<'a> {
    deductions: &'a LogicalDeductions,
    profile: HGroupProfile,
    source: &'a PlayerView,
    baselines: Vec<ProjectedLineState>,
    values: Vec<Option<LineOutcome>>,
    best_coverage: usize,
    opportunity_losses: Vec<bool>,
    immediately_actionable: Vec<bool>,
    best_action_count: usize,
    best_action_distance: usize,
    best_connection_action_count: Option<usize>,
    best_observed_efficiency: Option<usize>,
    current_stack_heights: [u8; 5],
    /// Per player: whether their baseline already schedules a play.
    has_scheduled_play: Vec<bool>,
    critical_chop_deadline_values: Vec<usize>,
    best_critical_chop_deadline_value: usize,
    bottom_deck_risk_values: Vec<usize>,
    has_unoccupied_immediate_target: bool,
    best_immediate_action_count_by_target: Vec<Option<usize>>,
    /// The giver's closed public commitments.
    giver_commitments: Vec<(CardId, Card)>,
    cards_in_hands: usize,
}

impl<'a> StrategicComparison<'a> {
    /// A flat list of independent aggregates over the candidates' lines.
    #[expect(clippy::too_many_lines)]
    fn new(
        deductions: &'a LogicalDeductions,
        profile: HGroupProfile,
        candidates: &[ClueProposal],
    ) -> Option<Self> {
        let source = deductions.view();
        let baseline_team = compiled_baseline_team(source, profile);
        let baselines = (0..source.hands.len())
            .map(|player| {
                let observer = PlayerId::from_index(player);
                baseline_team
                    .projection(observer)
                    .map(|projection| projected_line_state(source, &projection))
            })
            .collect::<Option<Vec<_>>>()?;
        let values = candidates
            .iter()
            .map(|candidate| {
                clue_line_value(
                    source,
                    profile,
                    candidate.action,
                    &baselines,
                    candidate.move_kind(),
                )
            })
            .collect::<Vec<_>>();
        let best_coverage = values
            .iter()
            .filter_map(|value| value.as_ref().map(LineOutcome::covered_players))
            .max()
            .unwrap_or(0);
        let opportunity_losses = positional_opportunity_losses(source, profile, candidates);
        let immediately_actionable = values
            .iter()
            .map(|value| {
                value.as_ref().is_some_and(|value| {
                    let mut actions = value.play_consequences().peekable();
                    actions.peek().is_some()
                        && actions.all(|consequence| {
                            consequence.disposition == RecipientCardDisposition::PlayNow
                        })
                })
            })
            .collect::<Vec<_>>();
        let best_action_count = values
            .iter()
            .zip(&immediately_actionable)
            .filter_map(|(value, immediate)| {
                (*immediate).then(|| value.as_ref().map(|value| value.action_coverage))?
            })
            .max()
            .unwrap_or(0);
        let best_action_distance = values
            .iter()
            .filter_map(|value| {
                value.as_ref().map(|value| {
                    value.first_action_distance(source.current_player, source.hands.len())
                })
            })
            .min()
            .unwrap_or(source.hands.len());
        let best_connection_action_count = values
            .iter()
            .filter_map(|value| value.as_ref()?.convention_action_count)
            .max();
        let best_observed_efficiency = values
            .iter()
            .flatten()
            .filter(|value| value.convention_action_count.is_some())
            .map(|value| value.clue_efficiency)
            .max();
        let current_stack_heights = source.stack_heights();
        let has_scheduled_play = baselines
            .iter()
            .enumerate()
            .map(|(player, baseline)| {
                scheduled_play_continuation_value(
                    source,
                    baseline,
                    PlayerId::from_index(player),
                    current_stack_heights,
                )
                .is_some()
            })
            .collect::<Vec<_>>();
        let occupied_by_connection =
            baseline_team
                .projection(source.observer)
                .map_or_default(|projection| {
                    occupied_by_visible_connection(source, &projection.replay)
                });
        let critical_chop_deadline_values = values
            .iter()
            .map(|value| {
                value.as_ref().map_or(0, |value| {
                    secured_critical_chop_deadline_value(
                        source,
                        &baselines,
                        value,
                        current_stack_heights,
                        &occupied_by_connection,
                    )
                })
            })
            .collect::<Vec<_>>();
        let best_critical_chop_deadline_value = critical_chop_deadline_values
            .iter()
            .copied()
            .max()
            .unwrap_or(0);
        let bottom_deck_risk_values = values
            .iter()
            .map(|value| {
                value.as_ref().map_or(0, |value| {
                    bottom_deck_risk_protection(source, &baselines, value)
                })
            })
            .collect::<Vec<_>>();
        let has_unoccupied_immediate_target = candidates.iter().any(|candidate| {
            candidate.immediate_play() && !has_scheduled_play[candidate.target().index()]
        });
        let best_immediate_action_count_by_target =
            best_immediate_action_count_by_target(source, &baselines, candidates, &values);
        let giver_commitments =
            baselines[source.observer.index()].closed_public_commitments(source);
        Some(Self {
            deductions,
            profile,
            source,
            baselines,
            values,
            best_coverage,
            opportunity_losses,
            immediately_actionable,
            best_action_count,
            best_action_distance,
            best_connection_action_count,
            best_observed_efficiency,
            current_stack_heights,
            has_scheduled_play,
            critical_chop_deadline_values,
            best_critical_chop_deadline_value,
            bottom_deck_risk_values,
            has_unoccupied_immediate_target,
            best_immediate_action_count_by_target,
            giver_commitments,
            cards_in_hands: source.hands.iter().map(Vec::len).sum(),
        })
    }

    /// Applies every strategic adjustment to the candidate at `index`.
    fn adjust(&self, index: usize, candidate: &mut ClueProposal) {
        let Some(value) = &self.values[index] else {
            return;
        };
        let source = self.source;
        candidate.set_preserves_visible_continuation(preserves_visible_continuation(
            source,
            *candidate,
            &self.baselines,
        ));
        let positional =
            super::positional_value::evaluate(self.deductions, self.profile, *candidate);
        candidate.set_positional(positional);
        candidate.value.penalize_opportunity(
            FOREGONE_BLIND_PLAY_PENALTY * u16::from(positional.foregone_blind_plays),
        );
        candidate.value.reward_teamwork(
            CONDITIONAL_PROMPT_CHAIN_BONUS * u16::from(positional.conditional_prompt_chains),
        );
        candidate.set_compiled_line(value);
        candidate.set_expiring_multi_card_opportunity(expiring_multi_card_opportunity(
            source,
            self.profile,
            *candidate,
            value,
            &self.baselines,
        ));
        if self.opportunity_losses[index] {
            candidate
                .value
                .penalize_opportunity(POSITIONAL_OPPORTUNITY_LOSS_PENALTY);
        }
        self.adjust_protection(index, candidate, value);
        self.adjust_clue_efficiency(candidate, value);
        self.penalize_stalled_connection(candidate, value);
        self.adjust_team_actions(index, candidate, value);
        self.reward_consolidated_chop_move(candidate);
        self.penalize_delay_and_complexity(candidate, value);
    }

    /// Credit actual protection, independently of the other candidates. A
    /// deficit from the best clue unfairly penalizes productive clues against
    /// ordinary discards, which are outside this clue-only pass and protect
    /// none of these identities either. Net protection, not a reward for
    /// merely moving the chopping block. The endpoint guards unsafe dominance
    /// claims; this soft preference also applies when neither endpoint
    /// dominates the other. Reviewed p4v0s1 turn 7: protect p4, expose the
    /// needed r3.
    fn adjust_protection(&self, index: usize, candidate: &mut ClueProposal, value: &LineOutcome) {
        if value.worsened_chop_exposure {
            candidate
                .value
                .penalize_teamwork(WORSENED_CHOP_EXPOSURE_PENALTY);
        } else {
            candidate.value.reward_protection(scaled(
                BOTTOM_DECK_RISK_PROTECTION_BONUS,
                self.bottom_deck_risk_values[index],
            ));
        }
        let missed_critical_chop_deadline = self
            .best_critical_chop_deadline_value
            .saturating_sub(self.critical_chop_deadline_values[index]);
        candidate.value.penalize_teamwork(scaled(
            CRITICAL_CHOP_DEADLINE_PENALTY,
            missed_critical_chop_deadline,
        ));
        let same_target_immediate_play_is_at_least_as_productive = self
            .best_immediate_action_count_by_target[candidate.target().index()]
        .is_some_and(|best| best >= value.effective_action_count());
        if candidate.is_save() && same_target_immediate_play_is_at_least_as_productive {
            // An immediate Play Clue occupies the recipient, so their critical
            // chop cannot be discarded on this turn. Prefer advancing the
            // stack over spending the clue only to Save that same player,
            // unless the Save secures a strictly longer action line.
            // Source: https://hanabi.github.io/beginner/other-general-strategy/#give-play-clues-over-save-clues
            candidate.value.penalize_teamwork(PLAY_OVER_SAVE_PENALTY);
        }
    }

    fn adjust_clue_efficiency(&self, candidate: &mut ClueProposal, value: &LineOutcome) {
        let Some(best) = self.best_connection_action_count else {
            return;
        };
        // Connection metrics can include unresolved blind layers. A direct
        // clue has no corresponding layer forecast, so compare its observed
        // gains with the same observed gains on other lines, not with the
        // length of their alternative-slot lists.
        let (best, actual) = value.convention_action_count.map_or_else(
            || {
                (
                    self.best_observed_efficiency.unwrap_or(0),
                    value.clue_efficiency,
                )
            },
            |actual| (best, actual),
        );
        // Compare cards obtained per clue separately from the downstream
        // plays that those cards make available. This remains observer-
        // relative and does not award a bonus for a convention's name.
        candidate.value.penalize_teamwork(scaled(
            CLUE_EFFICIENCY_DEFICIT_PENALTY,
            best.saturating_sub(actual),
        ));
    }

    fn penalize_stalled_connection(&self, candidate: &mut ClueProposal, value: &LineOutcome) {
        let source = self.source;
        let extends_existing_owner_promise = match candidate.action {
            Action::Clue { target, clue } => source.hands[target.index()].iter().any(|card| {
                card.identity.is_some_and(|identity| clue.matches(identity))
                    && self.baselines[target.index()]
                        .owner_promises
                        .iter()
                        .any(|(promised, _)| *promised == card.id)
            }),
            Action::Play(_) | Action::Discard(_) => false,
        };
        let actor_recognizes =
            clue_establishes_actor_recognized_action(source, self.profile, candidate.action);
        let continues_established_suit = value.play_consequences().any(|consequence| {
            consequence.identities.single().is_some_and(|identity| {
                let height = self.current_stack_heights[identity.suit.index()];
                identity.rank.number() > height + 1
                    && identity.connectors(height).all(|connector| {
                        self.giver_commitments
                            .iter()
                            .any(|(_, promised)| *promised == connector)
                    })
            })
        });
        if candidate.purpose() == super::candidate::CluePurpose::Play
            && !candidate.immediate_play()
            && source.turn > 0
            && !extends_existing_owner_promise
            && !continues_established_suit
            && value.action_coverage == 0
            && actor_recognizes != Some(true)
        {
            candidate
                .value
                .penalize_teamwork(STALLED_MULTI_STEP_CONNECTION_PENALTY);
        }
    }

    fn adjust_team_actions(&self, index: usize, candidate: &mut ClueProposal, value: &LineOutcome) {
        let source = self.source;
        let uncovered_players = self.best_coverage.saturating_sub(value.covered_players());
        candidate
            .value
            .penalize_teamwork(scaled(TEAM_ACTION_COVERAGE_PENALTY, uncovered_players));
        // The single-step projection is reliable for comparing concrete
        // remaining plays once the deck is short. Earlier in the game,
        // advanced clues (especially Bluffs) deliberately defer actions past
        // this projection horizon, so a raw action-count penalty would make
        // ordinary multi-card clues incorrectly beat them.
        let missing_actions =
            if source.deck_size <= self.cards_in_hands && self.immediately_actionable[index] {
                // A recognized Bluff/Finesse line can have more deterministic
                // actions than the giver's one-step public-commitment
                // projection. Penalizing only the latter made a two-action
                // Bluff lose to a direct one-for-one clue at the endgame
                // boundary.
                self.best_action_count
                    .saturating_sub(value.effective_action_count())
            } else {
                0
            };
        candidate
            .value
            .penalize_teamwork(scaled(TEAM_ACTION_COUNT_PENALTY, missing_actions));
        if self.has_unoccupied_immediate_target
            && candidate.immediate_play()
            && self.has_scheduled_play[candidate.target().index()]
            && value.action_coverage <= 1
        {
            // Giving a player a second immediate play delays the action they
            // already own. For otherwise equivalent one-action clues, occupy
            // an unoccupied teammate so both promises can advance during the
            // same rotation. Do not erase the value of a clue that establishes
            // multiple actions merely because its recipient is already loaded.
            candidate
                .value
                .penalize_teamwork(TEAM_OCCUPIED_TARGET_PENALTY);
        }
    }

    fn reward_consolidated_chop_move(&self, candidate: &mut ClueProposal) {
        let Action::Clue { target, clue } = candidate.action else {
            return;
        };
        let source = self.source;
        let consolidates_chop_move = source.hands[target.index()].iter().any(|card| {
            card.identity.is_some_and(|identity| clue.matches(identity))
                && self.baselines[source.observer.index()]
                    .chop_moved
                    .contains(&card.id)
        });
        if consolidates_chop_move {
            let extra_protection = source.hands[target.index()]
                .iter()
                .filter_map(|card| card.identity)
                .filter(|identity| clue.matches(*identity))
                .filter(|identity| is_eventually_useful(source, *identity))
                .count()
                .saturating_sub(1);
            candidate
                .value
                .reward_teamwork(scaled(TEAM_MULTI_CARD_PROTECTION_BONUS, extra_protection));
        }
    }

    fn penalize_delay_and_complexity(&self, candidate: &mut ClueProposal, value: &LineOutcome) {
        let action_delay = value
            .first_action_distance(self.source.current_player, self.source.hands.len())
            .saturating_sub(self.best_action_distance);
        candidate
            .value
            .penalize_delay(scaled(TEAM_ACTION_DELAY_PENALTY, action_delay));
        let fewest_equivalent_connections = self
            .values
            .iter()
            .filter_map(Option::as_ref)
            .filter(|other| other.has_same_clarity_outcome(value))
            .map(|other| other.new_connections)
            .min()
            .unwrap_or(value.new_connections);
        let unnecessary_connections = value
            .new_connections
            .saturating_sub(fewest_equivalent_connections);
        candidate.value.penalize_complexity(scaled(
            UNNECESSARY_CONNECTION_COMPLEXITY_PENALTY,
            unnecessary_connections,
        ));
    }
}

/// Per target, the most actions an immediate Play Clue to them (or a clue
/// that occupies their next turn) establishes.
fn best_immediate_action_count_by_target(
    source: &PlayerView,
    baselines: &[ProjectedLineState],
    candidates: &[ClueProposal],
    values: &[Option<LineOutcome>],
) -> Vec<Option<usize>> {
    let mut best_immediate_action_count_by_target: Vec<Option<usize>> =
        vec![None; source.hands.len()];
    for (candidate, value) in candidates.iter().zip(values) {
        let Some(value) = value else {
            continue;
        };
        if !candidate.immediate_play()
            && !occupies_next_turn(
                source,
                baselines,
                value,
                candidate.target(),
                source.stack_heights(),
            )
        {
            continue;
        }
        let action_count = value.effective_action_count();
        let best = &mut best_immediate_action_count_by_target[candidate.target().index()];
        *best = Some(best.map_or(action_count, |prior| prior.max(action_count)));
    }
    best_immediate_action_count_by_target
}

/// Semantic refinement overrides legacy base-category preferences only when
/// all protected cards and public actions are unchanged. Process the
/// strongest knowledge first so chains of refinements remain ordered: each
/// candidate ranks below the lowest-scoring clue to the same target that
/// strictly improves its owner's knowledge.
fn rank_below_owner_refinements(candidates: &mut [ClueProposal], values: &[Option<LineOutcome>]) {
    let mut order = (0..candidates.len()).collect::<Vec<_>>();
    order.sort_by_key(|index| {
        core::cmp::Reverse(
            values[*index]
                .as_ref()
                .map_or(0, |value| value.owner_actions.len()),
        )
    });
    for index in order {
        let Some(value) = &values[index] else {
            continue;
        };
        let ceiling = values
            .iter()
            .enumerate()
            .filter(|(other_index, other)| {
                candidates[*other_index].target() == candidates[index].target()
                    && other
                        .as_ref()
                        .is_some_and(|other| other.strictly_improves_owner_knowledge(value))
            })
            .map(|(other_index, _)| candidates[other_index].score())
            .min();
        if let Some(better_score) = ceiling {
            candidates[index]
                .value
                .rank_below_owner_refinement(better_score);
        }
    }
}

/// Counts distinct, not-yet-playable identities that this clue protects from
/// bottom-deck risk. If every physical copy is already visible, the team can
/// trivially give a normal Save Clue later; protecting that identity now does
/// not mitigate a hidden-copy ordering risk.
/// Protection comes from the compiled causal outcome, including indirect
/// connections, not just physical touches in the clue recipient's hand.
fn bottom_deck_risk_protection(
    source: &PlayerView,
    baselines: &[ProjectedLineState],
    value: &LineOutcome,
) -> usize {
    let heights = source.stack_heights();
    value
        .protected_cards
        .iter()
        .copied()
        // A Play Clue can protect the same threatened critical chop by
        // occupying its owner. Count that protection just as for a direct
        // Save; otherwise a Save gets an artificial bonus over the productive
        // alternative. A non-critical chop needs no Save, so merely delaying
        // its owner's discard protects nothing (reviewed p4v0s9 #10).
        .chain(
            baselines
                .iter()
                .enumerate()
                .filter_map(|(player, baseline)| {
                    let owner = PlayerId::from_index(player);
                    occupies_next_turn(source, baselines, value, owner, heights)
                        .then_some(baseline.chop)
                        .flatten()
                })
                .filter(|chop| {
                    super::identity::sight_of(source, *chop).is_seen_as(|identity| {
                        identity.rank == Rank::Five
                            || super::identity::is_critical_save_identity(source, identity)
                    })
                }),
        )
        .filter(|card| {
            let Some(owner) = card_owner(source, *card) else {
                return false;
            };
            let baseline = &baselines[owner.index()];
            // Protection is not automatically prevention of a loss. Credit
            // only an unoccupied hand's loss exposure here. An already
            // available play leaves time to arrange the clue later; do not
            // charge other productive lines for declining an Early Save.
            // https://hanabi.github.io/beginner/other-general-strategy/#give-play-clues-over-save-clues
            scheduled_play_continuation_value(source, baseline, owner, heights).is_none()
        })
        .filter_map(|card| source.identity(card))
        .filter(|identity| {
            is_eventually_useful(source, *identity)
                && !is_playable_now(source, *identity)
                && source
                    .hands
                    .iter()
                    .flatten()
                    .filter(|card| card.identity == Some(*identity))
                    .count()
                    < usize::from(identity.rank.copies())
        })
        .collect::<IdentitySet>()
        .len()
}

/// A positional 2-for-1 expires when the next player's already-available
/// play draws a blank over its blind-play anchor. Count newly obtained cards,
/// not automatic plays, and require a real scheduled draw rather than assuming
/// every advanced clue is urgent. Reviewed in p4v0s1, turn 22.
/// <https://hanabi.github.io/level-11/#the-bluff>
fn expiring_multi_card_opportunity(
    source: &PlayerView,
    profile: HGroupProfile,
    candidate: ClueProposal,
    outcome: &LineOutcome,
    baselines: &[ProjectedLineState],
) -> Option<CardId> {
    if source.deck_size == 0 || outcome.clue_efficiency < 2 {
        return None;
    }
    let Action::Clue { target, clue } = candidate.action else {
        return None;
    };
    let touched = super::hand::touched_cards(source, target, clue);
    let evidence = ProspectiveClue::new(source, profile, target, clue, &touched)
        .compile()?
        .line_evidence(source, candidate.move_kind())?;
    let reactor = source.current_player.next_player(source.hands.len());
    let anchor = evidence.positional_anchor?;
    (card_owner(source, anchor) == Some(reactor)
        && super::identity::sight_of(source, anchor)
            .is_seen_as(|identity| is_playable_now(source, identity))
        && !baselines[reactor.index()].playable_now.is_empty()
        && !baselines[reactor.index()].playable_now.contains(&anchor))
    .then_some(anchor)
}

/// Compare two concrete orders: a direct play followed by a positional
/// clue, versus the positional clue followed by the still-available direct
/// clue. Drawing after the direct play replaces the known blind-play position
/// with an unknown card. The latter order preserves the direct clue's touch.
///
/// This deliberately does not predict the unknown draw, or treat all advanced
/// clues as urgent. The original direct touch must remain intact after the
/// blind play, and it must not protect a critical card requiring a Save now.
/// <https://hanabi.github.io/level-11/#bluffs>
fn positional_opportunity_losses(
    source: &PlayerView,
    profile: HGroupProfile,
    candidates: &[ClueProposal],
) -> Vec<bool> {
    let mut losses = vec![false; candidates.len()];
    // No Pang of Guilt when 1-for-1 clues already suffice (p4v0s2 #31).
    if source.deck_size == 0 || !super::efficiency::needs_multi_card_clues(source) {
        return losses;
    }
    let reactor = source.current_player.next_player(source.hands.len());
    for alternative in candidates {
        if !matches!(
            alternative.move_kind(),
            Some(HGroupMoveKind::Bluff | HGroupMoveKind::Ejection)
        ) {
            continue;
        }
        let Action::Clue { target, clue } = alternative.action else {
            continue;
        };
        let touched = super::hand::touched_cards(source, target, clue);
        let Some(compiled) =
            ProspectiveClue::new(source, profile, target, clue, &touched).compile()
        else {
            continue;
        };
        let Some(evidence) = compiled.line_evidence(source, alternative.move_kind()) else {
            continue;
        };
        let anchor = evidence.positional_anchor;
        let Some(anchor) = anchor.filter(|card| {
            super::identity::sight_of(source, *card)
                .is_seen_as(|identity| is_playable_now(source, identity))
        }) else {
            continue;
        };
        let hand = &source.hands[reactor.index()];
        let Some(anchor_position) = hand.iter().position(|card| card.id == anchor) else {
            continue;
        };
        for (index, direct) in candidates.iter().enumerate() {
            if direct.target() != reactor
                || !direct.immediate_play()
                || direct.purpose() != CluePurpose::Play
                || direct.is_urgent_save()
            {
                continue;
            }
            let Action::Clue { clue, .. } = direct.action else {
                continue;
            };
            let direct_touch = hand
                .iter()
                .enumerate()
                .filter(|(_, card)| card.identity.is_some_and(|identity| clue.matches(identity)))
                .collect::<Vec<_>>();
            if direct_touch.iter().any(|(_, card)| {
                card.id == anchor
                    || card.identity.is_some_and(|identity| {
                        super::identity::is_critical_save_identity(source, identity)
                    })
            }) {
                continue;
            }
            let playable = direct_touch
                .iter()
                .filter(|(_, card)| {
                    card.identity
                        .is_some_and(|identity| is_playable_now(source, identity))
                })
                .collect::<Vec<_>>();
            let [(position, _)] = playable.as_slice() else {
                continue;
            };
            // Playing an older card then drawing shifts the known blind slot.
            // Playing a newer card can leave that slot unchanged. Conversely,
            // playing the anchor leaves this untouched direct focus in hand.
            losses[index] |= *position < anchor_position;
        }
    }
    losses
}

/// Finds players occupied by a visible, successful pending blind play.
fn occupied_by_visible_connection(
    source: &PlayerView,
    replay: &super::model::HGroupState,
) -> Vec<PlayerId> {
    // A pending blind play occupies its owner even when the owner-relative
    // identity closure does not resolve the card. The giver may verify that
    // the visible first layer succeeds without exposing it to its owner.
    replay
        .pending_connections
        .active()
        .filter(|connection| {
            connection.cards.first().is_some_and(|card| {
                super::identity::sight_of(source, *card)
                    .is_seen_as(|actual| is_playable_now(source, actual))
            })
        })
        .map(|connection| connection.actor)
        .collect()
}

/// Values protection by the turn on which an otherwise-unoccupied player
/// would reach a critical chop. Earlier deadlines dominate later ones.
fn secured_critical_chop_deadline_value(
    source: &PlayerView,
    baselines: &[ProjectedLineState],
    value: &LineOutcome,
    stack_heights: [u8; 5],
    occupied_by_connection: &[PlayerId],
) -> usize {
    let player_count = source.hands.len();
    baselines
        .iter()
        .enumerate()
        .filter_map(|(player, baseline)| {
            let actor = PlayerId::from_index(player);
            let distance = source.current_player.seat_distance(actor, player_count);
            if distance == 0
                || occupied_by_connection.contains(&actor)
                || scheduled_play_continuation_value(source, baseline, actor, stack_heights)
                    .is_some()
            {
                return None;
            }
            let chop = baseline.chop?;
            let identity = source.identity(chop)?;
            if identity.rank != Rank::Five
                && !super::identity::is_critical_save_identity(source, identity)
            {
                return None;
            }
            let protected = value.protects(chop);
            let occupied = occupies_next_turn(source, baselines, value, actor, stack_heights);
            (protected || occupied).then_some(player_count - distance)
        })
        .sum()
}

/// A delayed play protects a chop if its already-scheduled predecessor plays
/// before the recipient acts. Testing the stacks at clue time incorrectly
/// treats this as a missed Save deadline. Advance only single, known existing
/// plays, never a guessed hidden card or an optional choice between plays.
fn occupies_next_turn(
    source: &PlayerView,
    baselines: &[ProjectedLineState],
    value: &LineOutcome,
    target: PlayerId,
    mut heights: [u8; 5],
) -> bool {
    for offset in 1..source.hands.len() {
        let seat = source.current_player.seat_after(offset, source.hands.len());
        if seat == target {
            break;
        }
        let state = &baselines[seat.index()];
        if let [card] = state.playable_now.as_slice()
            && let Some(identity) = source
                .identity(*card)
                .or_else(|| state.epistemic.belief(*card)?.known_identity())
                .filter(|identity| is_playable_at(heights, *identity))
        {
            heights[identity.suit.index()] = identity.rank.number();
        }
    }
    value.play_consequences().any(|consequence| {
        consequence.owner == target
            && consequence
                .identities
                .all_nonempty(|identity| is_playable_at(heights, identity))
    })
}

/// Whether giving a clue now preserves a more valuable sequence of already
/// scheduled plays than taking the giver's own play and passing the clue to a
/// teammate before the target's turn.
///
/// This is an action-ordering comparison, not hidden-card speculation. Every
/// intervening player must already have a certain play. The clue wins only
/// when even the least valuable displaced play unlocks a longer chain of
/// visible successors than the giver's current play.
fn preserves_visible_continuation(
    source: &PlayerView,
    candidate: ClueProposal,
    baselines: &[ProjectedLineState],
) -> bool {
    let Action::Clue { target, clue } = candidate.action else {
        return false;
    };
    if !candidate.immediate_play() {
        return false;
    }
    let useful_touched = source.hands[target.index()]
        .iter()
        .filter_map(|card| card.identity)
        .filter(|identity| clue.matches(*identity))
        .filter(|identity| is_eventually_useful(source, *identity))
        .count();
    if useful_touched < 2 {
        // A one-for-one direct play clue merely substitutes one play for
        // another; it does not create enough additional team progress to
        // preempt the giver's existing play. The scheduling exception is for
        // multi-card setups such as a 4 clue that both plays purple 4 and
        // protects yellow 4.
        return false;
    }
    let player_count = source.hands.len();
    let target_distance = source.current_player.seat_distance(target, player_count);
    if target_distance <= 1 {
        return false;
    }
    let mut projected_heights = source.stack_heights();
    let Some((giver_value, _)) = scheduled_play_continuation_value(
        source,
        &baselines[source.current_player.index()],
        source.current_player,
        projected_heights,
    ) else {
        return false;
    };
    let mut least_intervening_value = usize::MAX;
    for distance in 1..target_distance {
        let player = source.current_player.seat_after(distance, player_count);
        let Some((value, identity)) = scheduled_play_continuation_value(
            source,
            &baselines[player.index()],
            player,
            projected_heights,
        ) else {
            // An unoccupied teammate can give the clue later without delaying
            // a promised play, so giving it now has no scheduling advantage.
            return false;
        };
        least_intervening_value = least_intervening_value.min(value);
        projected_heights[identity.suit.index()] += 1;
    }
    // If the target already has a play when their turn arrives, the clue has
    // no this-rotation deadline. It can wait until a later orbit without
    // displacing any of the intervening plays. This is what distinguishes a
    // genuinely urgent setup clue from merely offering the target a second
    // playable card.
    if scheduled_play_continuation_value(
        source,
        &baselines[target.index()],
        target,
        projected_heights,
    )
    .is_some()
    {
        return false;
    }
    least_intervening_value > giver_value
}

fn scheduled_play_continuation_value(
    source: &PlayerView,
    state: &ProjectedLineState,
    player: PlayerId,
    stack_heights: [u8; 5],
) -> Option<(usize, Card)> {
    let mut commitments = state.closed_public_commitments(source);
    // A target can already be occupied by an exact owner-relative promise
    // even while that promise is waiting for an intervening connector. The
    // public-closure helper intentionally excludes such not-yet-playable
    // promises, but the scheduling projection below advances the stacks and
    // must then recognize them.
    commitments.extend(
        state
            .owner_promises
            .iter()
            .filter_map(|(card, identities)| Some((*card, identities.single()?))),
    );
    commitments.extend(state.playable_now.iter().copied().filter_map(|card| {
        source
            .identity(card)
            .or_else(|| state.epistemic.belief(card)?.known_identity())
            .map(|identity| (card, identity))
    }));
    commitments.sort_unstable_by_key(|(card, identity)| (card.index(), identity.index()));
    commitments.dedup();
    commitments
        .into_iter()
        .filter(|(card, _)| card_owner(source, *card) == Some(player))
        .filter(|(_, identity)| is_playable_at(stack_heights, *identity))
        .map(|(_, identity)| (visible_successor_depth(source, identity), identity))
        .max_by_key(|(value, _)| *value)
}

fn visible_successor_depth(source: &PlayerView, identity: Card) -> usize {
    let mut depth = 0;
    let mut card = identity;
    while let Some(successor) = card.successor() {
        card = successor;
        if !source
            .hands
            .iter()
            .flatten()
            .any(|card| card.identity == Some(successor))
        {
            break;
        }
        depth += 1;
    }
    depth
}

fn clue_establishes_actor_recognized_action(
    source: &PlayerView,
    profile: HGroupProfile,
    action: Action,
) -> Option<bool> {
    let Action::Clue { target, clue } = action else {
        return Some(false);
    };
    let touched = super::hand::touched_cards(source, target, clue);
    let compiled = ProspectiveClue::new(source, profile, target, clue, &touched).compile()?;
    let baseline_team = compiled_baseline_team(source, profile);
    for player in 0..source.hands.len() {
        let observer = PlayerId::from_index(player);
        let baseline = baseline_team.projection(observer)?;
        let projected = compiled.projection(observer)?;
        let gained_play = projected
            .inferred
            .playable_now
            .iter()
            .any(|card| !baseline.inferred.playable_now.contains(card));
        let gained_connection = projected.inferred.connection.is_some_and(|connection| {
            baseline
                .inferred
                .connection
                .is_none_or(|prior| prior != connection)
        });
        let gained_connection_promise = projected
            .inferred
            .connection_promises
            .iter()
            .any(|promise| !baseline.inferred.connection_promises.contains(promise));
        if gained_play || gained_connection || gained_connection_promise {
            return Some(true);
        }
    }
    Some(false)
}

#[cfg(test)]
mod tests;
