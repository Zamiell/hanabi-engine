//! Event-specific history reduction. One owned state is mutated in the same
//! order as the public journal; post-event recognizers still receive the
//! restricted `HGroupRuleEffects` capability, not this reducer.

use hanabi_core::{
    Card, CardId, Clue, ClueFacts, IDENTITY_COUNT, MAX_CLUE_TOKENS, ObservedEvent,
    ObservedHistoryEntry, PlayerId, PlayerView, Rank, STANDARD_DECK_SIZE,
};

use super::{
    connection::ConnectionManager,
    interpretation::build_convention_knowledge,
    journal::ConventionJournal,
    knowledge_effects::ConventionKnowledge,
    ledger::{ConventionCardSets, EffectSource, reconcile_connection_fact_lifecycles},
    model::{
        CardSet, ConventionCardState, FixObligations, HGroupClueInterpretation,
        HGroupConnectionKind, HGroupState, PerspectiveDepth, PlayerSet, active_invisibly_clued,
    },
    move_kind::HGroupMoveKind,
    replay_memo::ReplayMemoKey,
    rule_effects::HGroupRuleEffects,
    rule_engine::{RuleExecutionContext, apply_post_event_rules},
    rules::{HGroupRuleId, rule_enabled},
    transition::{ConventionTransitionDelta, ConventionTransitionResult},
    turn_context::{
        ActorBeliefBefore, HGroupTurnContext, HGroupTurnSnapshot, HGroupTurnView, HistoricalView,
    },
};
use crate::{HGroupProfile, IdentitySet, LogicalDeductions};

mod checkpoints;
mod clue_connections;
mod clue_fix;
mod clue_reading;
mod direct_play_declines;
mod permission_to_discard;
mod play_discard;
mod public_layers;

pub(super) use checkpoints::clear_checkpoints;
use checkpoints::{
    cached_checkpoint, checkpoint_boundaries, checkpoints_enabled, entries_settled_by,
    entry_horizon, known_before_turn, store_checkpoint,
};
use clue_connections::frame_reread_double_finesse;
use direct_play_declines::{DeclinedDirectPlays, clue_permits_direct_play_deferral};

#[derive(Clone, Debug)]
struct ReplayReducer {
    hands: Vec<Vec<CardId>>,
    cards: ConventionCardSets,
    clues: Vec<HGroupClueInterpretation>,
    /// Copies of each identity discarded or misplayed so far.
    public_removed: [u8; IDENTITY_COUNT],
    /// Whether any rank-5 clue has been given so far.
    five_clue_seen: bool,
    facts: Vec<ClueFacts>,
    stack_heights: [u8; 5],
    historical_deck_size: usize,
    pending_connections: ConnectionManager,
    early_game: bool,
    signals: ConventionJournal,
    discard_now: Vec<CardId>,
    must_clue: PlayerSet,
    /// 2s a teammate visibly chose not to save because they see the other
    /// copy (see `declined_two_save`).
    unneeded_two_saves: Vec<Card>,
    invalidated_focuses: CardSet,
    declined_direct_plays: DeclinedDirectPlays,
    implicit_saves: Vec<(CardId, IdentitySet)>,
    required_fixes: FixObligations,
    transitions: Vec<ConventionTransitionResult>,
    historical_clue_tokens: u8,
}

/// What a replay reduction is configured with, beyond the view it reduces.
#[derive(Clone, Copy, Debug)]
pub(super) struct ReplayConfig {
    pub(super) profile: HGroupProfile,
    pub(super) perspective_depth: PerspectiveDepth,
    pub(super) allow_blind_reverse_empathy: bool,
}

impl ReplayConfig {
    /// The key of the state reduced from `view` with this configuration.
    fn memo_key(self, view: PlayerView) -> ReplayMemoKey {
        ReplayMemoKey {
            view,
            profile: self.profile,
            perspective_depth: self.perspective_depth,
            allow_blind_reverse_empathy: self.allow_blind_reverse_empathy,
            counterfactual: super::inverse_planning::is_active(),
        }
    }
}

/// A clue's fields, destructured once by the event dispatcher.
#[derive(Clone, Copy)]
struct ClueEvent<'a> {
    giver: PlayerId,
    target: PlayerId,
    clue: Clue,
    touched: &'a [CardId],
    untouched: &'a [CardId],
}

/// A play's fields, destructured once by the event dispatcher.
#[derive(Clone, Copy)]
struct PlayEvent {
    player: PlayerId,
    card: CardId,
    identity: Card,
    successful: bool,
}

/// A discard's fields, destructured once by the event dispatcher.
#[derive(Clone, Copy)]
struct DiscardEvent {
    player: PlayerId,
    card: CardId,
    identity: Card,
}

/// One history entry being reduced: what its handlers share, and what they
/// report back to the post-event rules.
struct ReplayEvent<'a> {
    event_connection_transition_start: usize,
    view: &'a PlayerView,
    config: ReplayConfig,
    entry_index: usize,
    entry: &'a ObservedHistoryEntry,
    historical: HistoricalView<'a>,
    before: HGroupTurnSnapshot,
    action_is_settled: bool,
    outcome: ReplayEventOutcome,
}

#[derive(Default)]
struct ReplayEventOutcome {
    actor_saw_normal_discard: bool,
    actor_known_discard_identity: Option<Card>,
    declined_with_clue: Option<PlayerId>,
    required_clue_deferral: bool,
}

pub(super) fn replay_h_group_inner_uncached(
    deductions: &LogicalDeductions,
    profile: HGroupProfile,
    perspective_depth: PerspectiveDepth,
    allow_blind_reverse_empathy: bool,
) -> HGroupState {
    debug_assert!(rule_enabled(profile, HGroupRuleId::Basic));
    ReplayReducer::new(deductions.view()).run(
        deductions,
        ReplayConfig {
            profile,
            perspective_depth,
            allow_blind_reverse_empathy,
        },
    )
}

impl ReplayReducer {
    fn new(view: &PlayerView) -> Self {
        let hand_size = super::hand::hand_size_for(view.hands.len());
        let hands = (0..view.hands.len())
            .map(|player| {
                let first = player * hand_size;
                (first..first + hand_size).map(CardId::new).collect()
            })
            .collect::<Vec<Vec<CardId>>>();
        let historical_deck_size = view.deck_size
            + view
                .history
                .iter()
                .filter(|entry| matches!(entry.event, ObservedEvent::Drew { .. }))
                .count();
        Self {
            hands,
            cards: ConventionCardSets::default(),
            clues: Vec::new(),
            public_removed: [0; IDENTITY_COUNT],
            five_clue_seen: false,
            facts: vec![ClueFacts::default(); STANDARD_DECK_SIZE],
            stack_heights: [0; 5],
            historical_deck_size,
            pending_connections: ConnectionManager::default(),
            early_game: true,
            signals: ConventionJournal::default(),
            discard_now: Vec::new(),
            must_clue: PlayerSet::default(),
            unneeded_two_saves: Vec::new(),
            invalidated_focuses: CardSet::default(),
            declined_direct_plays: DeclinedDirectPlays::default(),
            implicit_saves: Vec::new(),
            required_fixes: FixObligations::default(),
            transitions: Vec::new(),
            historical_clue_tokens: MAX_CLUE_TOKENS,
        }
    }

    fn run(mut self, deductions: &LogicalDeductions, config: ReplayConfig) -> HGroupState {
        let view = deductions.view();
        // Resume from the latest checkpoint another view shares, then record
        // the later checkpoints this view passes.
        let mut start = 0;
        let mut pending = Vec::new();
        if checkpoints_enabled() {
            for boundary in checkpoint_boundaries(view).rev() {
                let key = config.memo_key(known_before_turn(view, boundary));
                if let Some(state) = cached_checkpoint(&key) {
                    self = state;
                    start = entries_settled_by(view, boundary);
                    break;
                }
                pending.push((boundary, key));
            }
        }
        while let Some((boundary, key)) = pending.pop() {
            let end = entries_settled_by(view, boundary);
            self.reduce_entries(view, config, start..end);
            start = end;
            store_checkpoint(key, self.clone());
        }
        self.reduce_entries(view, config, start..view.history.len());
        self.finish_events(view, config.profile);
        self.finish(deductions)
    }

    /// Reduces `entries`, each with only what was known `LOOKAHEAD_ROUNDS`
    /// rounds after it. An entry's reading may depend on how the next players
    /// responded (for example, who a Finesse falls to), but not on anything
    /// later, so the state after a prefix depends only on the view truncated
    /// at its horizon. Later events revise earlier readings when they happen.
    fn reduce_entries(
        &mut self,
        view: &PlayerView,
        config: ReplayConfig,
        entries: std::ops::Range<usize>,
    ) {
        let mut known: Option<(u32, PlayerView)> = None;
        for entry_index in entries {
            let horizon = entry_horizon(view, entry_index);
            let at_entry = if horizon > view.turn {
                view
            } else {
                if known.as_ref().is_some_and(|(turn, _)| *turn != horizon) {
                    known = None;
                }
                &known
                    .get_or_insert_with(|| (horizon, known_before_turn(view, horizon)))
                    .1
            };
            self.reduce_entry(at_entry, config, entry_index);
        }
    }

    /// Reduces one history entry. `view` is what was known at the entry's
    /// horizon (see `reduce_entries`), so the state after a prefix can be
    /// shared between views with different futures.
    #[expect(clippy::too_many_lines)]
    fn reduce_entry(&mut self, view: &PlayerView, config: ReplayConfig, entry_index: usize) {
        let profile = config.profile;
        crate::budget::checkpoint();
        let entry = &view.history[entry_index];
        self.withdraw_unrevealed_bluffs(entry);
        let permission_to_discard = self.permission_to_discard_actor(view, profile, entry_index);
        // An ordinary clued play can decline a fresh blind response,
        // unlike fulfilling an older Finesse. The connection manager uses
        // this only for a knowledge-gated recipient Self-Finesse fallback.
        let ordinary_clued_play = match &entry.event {
            ObservedEvent::Played {
                player,
                card,
                successful: true,
                ..
            } => {
                self.cards.explicitly_clued.contains(card)
                    && !self.pending_connections.active().any(|connection| {
                        connection.actor == *player
                            && connection.cards.contains(card)
                            && connection.kind == HGroupConnectionKind::Finesse
                    })
            }
            _ => false,
        };
        let played_obligation = match &entry.event {
            ObservedEvent::Played { player, card, .. } => {
                self.cards.forced_playable.contains(card)
                    || self
                        .pending_connections
                        .active_starting_with(*player, *card)
            }
            _ => false,
        };
        let event_connection_transition_start = self.pending_connections.transitions().len();
        let event_card_snapshot = self.cards.snapshot();
        let action_is_settled = view.history[entry_index + 1..]
            .iter()
            .any(|later| later.turn > entry.turn);
        let preceding_turn = entry.turn.saturating_sub(1);
        let source_predates_preceding_clue = |source: &EffectSource| match source {
            EffectSource::Event(turn) | EffectSource::Rule { turn, .. } => *turn < preceding_turn,
            EffectSource::Promise(promise) => self
                .pending_connections
                .provenance(*promise)
                .is_some_and(|origin| origin.created_turn < preceding_turn),
        };
        let older_play_obligations = self
            .cards
            .already_playing
            .iter()
            .chain(self.cards.forced_playable.iter())
            .filter(|card| {
                self.cards
                    .already_playing
                    .sources(**card)
                    .iter()
                    .chain(self.cards.forced_playable.sources(**card))
                    .any(source_predates_preceding_clue)
            })
            .copied()
            .chain(
                self.pending_connections
                    .active()
                    .filter(|connection| {
                        self.pending_connections
                            .provenance(connection.promise)
                            .is_some_and(|origin| origin.created_turn < preceding_turn)
                    })
                    .flat_map(|connection| connection.cards.iter().copied()),
            )
            .collect();
        let before = HGroupTurnSnapshot {
            hands: self.hands.clone(),
            facts: self.facts.clone(),
            stack_heights: self.stack_heights,
            clue_tokens: self.historical_clue_tokens,
            deck_size: self.historical_deck_size,
            early_game: self.early_game,
            protected: self.cards.protected(),
            already_playing: self.cards.already_playing.materialized().clone(),
            forced_playable: self.cards.forced_playable.materialized().clone(),
            older_play_obligations,
        };
        let mut frame = ReplayEvent {
            event_connection_transition_start,
            view,
            config,
            entry_index,
            entry,
            historical: HistoricalView::new(view, entry.turn),
            before,
            action_is_settled,
            outcome: ReplayEventOutcome::default(),
        };
        let played = match entry.event {
            ObservedEvent::Played { card, .. } => Some(card),
            _ => None,
        };
        if let Some(actor) = entry.event.acting_player() {
            let resolution = self
                .pending_connections
                .resolve_double_finesse_extensions(entry.turn, actor, played);
            for extension in resolution.demonstrated {
                frame_reread_double_finesse(&mut self.signals, &mut self.clues, entry, extension);
            }
            for released in resolution.released {
                self.release_invisible(released);
            }
        }
        match &entry.event {
            ObservedEvent::Clued {
                giver,
                target,
                clue,
                touched,
                untouched,
            } => self.reduce_clue(
                &mut frame,
                ClueEvent {
                    giver: *giver,
                    target: *target,
                    clue: *clue,
                    touched,
                    untouched,
                },
            ),
            ObservedEvent::Played {
                player,
                card,
                identity,
                successful,
            } => self.reduce_play(
                &frame,
                PlayEvent {
                    player: *player,
                    card: *card,
                    identity: *identity,
                    successful: *successful,
                },
            ),
            ObservedEvent::Discarded {
                player,
                card,
                identity,
            } => self.reduce_discard(
                &mut frame,
                DiscardEvent {
                    player: *player,
                    card: *card,
                    identity: *identity,
                },
            ),
            ObservedEvent::Drew { player, card, .. } => self.reduce_draw(*player, *card),
        }
        if let ObservedEvent::Clued {
            clue: Clue::Rank(Rank::Five),
            ..
        } = entry.event
        {
            self.five_clue_seen = true;
        }
        self.commit_settled_clue_hypotheses(view, entry.turn);
        let ReplayEvent {
            historical,
            before,
            outcome:
                ReplayEventOutcome {
                    actor_saw_normal_discard,
                    actor_known_discard_identity,
                    declined_with_clue,
                    required_clue_deferral,
                },
            ..
        } = frame;

        let context = HGroupTurnContext {
            entry,
            historical,
            before,
            after: HGroupTurnView {
                hands: &self.hands,
                facts: &self.facts,
                stack_heights: self.stack_heights,
                clue_tokens: self.historical_clue_tokens,
                deck_size: self.historical_deck_size,
                early_game: self.early_game,
            },
            actor_before: ActorBeliefBefore {
                played_obligation,
                normal_chop_discard: actor_saw_normal_discard,
                discarded_identity: actor_known_discard_identity,
            },
        };
        debug_assert_eq!(context.after.clue_tokens, self.historical_clue_tokens);
        let mut effects = HGroupRuleEffects {
            explicitly_clued: &self.cards.explicitly_clued,
            invisibly_clued: &mut self.cards.invisibly_clued,
            clues: &self.clues,
            already_playing: &mut self.cards.already_playing,
            pending: &mut self.pending_connections,
            chop_moved: &mut self.cards.chop_moved,
            must_clue: &mut self.must_clue,
            forced_playable: &mut self.cards.forced_playable,
            discard_now: &mut self.discard_now,
            implicit_saves: &mut self.implicit_saves,
            required_fixes: &mut self.required_fixes,
            signals: &mut self.signals,
        };
        let execution = RuleExecutionContext::new(&context, view, profile);
        let mut transition = apply_post_event_rules(&execution, &mut effects);
        let declined_actor = match entry.event {
            ObservedEvent::Discarded { player, .. } => Some(player),
            ObservedEvent::Clued { giver, .. }
                if !required_clue_deferral
                    && !clue_permits_direct_play_deferral(&self.signals, entry.turn) =>
            {
                Some(giver)
            }
            _ => None,
        };
        self.pending_connections.resolve_deferred_connections(
            entry.turn,
            declined_actor.unwrap_or(match entry.event {
                ObservedEvent::Played { player, .. } => player,
                _ => view.observer,
            }),
            declined_actor.is_some(),
            ordinary_clued_play,
            context.before.stack_heights,
            self.stack_heights,
        );
        if action_is_settled && let Some(actor) = declined_with_clue {
            let recognized_deferral = clue_permits_direct_play_deferral(&self.signals, entry.turn);
            if !required_clue_deferral && !recognized_deferral {
                // A direct Play interpretation is falsified when its owner
                // voluntarily clues instead. Connections are excluded because
                // their focus can wait for an intervening Prompt/Finesse. A
                // recognized or required Fix is a convention-mandated
                // deferral rather than evidence against the prior promise.
                self.decline_direct_plays(actor, entry.turn, None);
            }
        }
        reconcile_connection_fact_lifecycles(
            &self.pending_connections,
            event_connection_transition_start,
            &mut self.cards.invisibly_clued,
            &mut self.cards.already_playing,
            &mut self.cards.forced_playable,
        );
        self.cards
            .reconcile(&event_card_snapshot, EffectSource::Event(entry.turn));
        if let Some((actor, _)) = permission_to_discard {
            self.apply_permission_to_discard(view, entry_index, actor);
        }
        let event_after = self.cards.snapshot();
        transition.delta = ConventionTransitionDelta {
            card_changes: event_card_snapshot.changes_to(&event_after),
            knowledge_changes: Vec::new(),
        };
        if !transition.proposals.is_empty() || !transition.delta.is_empty() {
            self.transitions.push(transition);
        }
    }

    /// End-of-history steps that depend on the present view.
    fn finish_events(&mut self, view: &PlayerView, profile: HGroupProfile) {
        if rule_enabled(profile, HGroupRuleId::SpecialDiscards) {
            for pending in self.pending_connections.active().filter(|pending| {
                pending.actor == view.observer && pending.kind == HGroupConnectionKind::Finesse
            }) {
                let Some(blind) = pending.cards.first() else {
                    continue;
                };
                let duplicated_in_own_hand = view.hands[view.observer.index()].iter().any(|card| {
                    card.id != *blind
                        && self.cards.explicitly_clued.contains(&card.id)
                        && card.clues.allows(pending.expected)
                });
                let bluff = self.signals.iter().any(|signal| {
                    signal.kind == HGroupMoveKind::Bluff && signal.cards.contains(blind)
                });
                if duplicated_in_own_hand && !bluff && !self.discard_now.contains(blind) {
                    self.discard_now.push(*blind);
                }
            }
        }
        // A discard instead of a direct play is only a one-round hesitation: if
        // no teammate demonstrates a connection before the owner's next turn,
        // the direct interpretation becomes actionable again. A clue instead of
        // playing is an intentional deferral and therefore has no timestamp here;
        // it remains declined until a later clue retouches the card.
        self.declined_direct_plays
            .expire_hesitations(view.turn, view.player_count());
    }

    fn finish(self, deductions: &LogicalDeductions) -> HGroupState {
        let Self {
            hands,
            cards:
                ConventionCardSets {
                    explicitly_clued,
                    invisibly_clued,
                    already_playing,
                    chop_moved,
                    forced_playable,
                },
            clues,
            pending_connections,
            early_game,
            signals,
            discard_now,
            must_clue,
            unneeded_two_saves,
            invalidated_focuses,
            declined_direct_plays,
            implicit_saves,
            required_fixes,
            transitions,
            ..
        } = self;
        let (signals, convention_facts) = signals.into_parts();
        let mut state = HGroupState {
            strategic_deductions: Vec::new(),
            hands,
            cards: ConventionCardState {
                explicitly_clued,
                invisibly_clued,
                already_playing,
                chop_moved,
                discard_now,
                forced_playable,
                invalidated_focuses,
                declined_direct_plays: declined_direct_plays.into_cards(),
                facts: convention_facts,
            },
            clues,
            pending_connections,
            early_game,
            signals,
            must_clue,
            unneeded_two_saves,
            implicit_saves,
            required_fixes,
            transitions,
            knowledge: ConventionKnowledge::default(),
        };
        state.knowledge = build_convention_knowledge(deductions, &state);
        state
            .knowledge
            .attach_to_transitions(&mut state.transitions);
        debug_assert!(
            state.validate().is_ok(),
            "invalid H-Group replay state: {:?}",
            state.validate()
        );
        state
    }

    /// The invisibly clued cards a pending connection still holds.
    fn active_invisible(&self) -> CardSet {
        active_invisibly_clued(&self.cards.invisibly_clued, &self.pending_connections)
    }

    /// Copies of each identity lost so far, and whether any rank-5 clue has
    /// been given, when `history` holds exactly the entries reduced so far.
    fn losses_and_five_clue(
        &self,
        history: &[ObservedHistoryEntry],
    ) -> ([u8; IDENTITY_COUNT], bool) {
        let tracked = (self.public_removed, self.five_clue_seen);
        debug_assert_eq!(tracked, discards_and_five_stall(history));
        tracked
    }

    /// Drops `card`'s invisible clue once nothing holds it: no physical clue
    /// and no pending connection.
    fn release_invisible(&mut self, card: CardId) {
        if !self.cards.explicitly_clued.contains(&card)
            && !self
                .pending_connections
                .iter()
                .any(|connection| connection.cards.contains(&card))
        {
            self.cards.invisibly_clued.remove(&card);
        }
    }

    /// What `card` may be: its identity when `historical` shows it, else
    /// what its clues allow.
    fn identity_domain(&self, historical: &HistoricalView<'_>, card: CardId) -> IdentitySet {
        historical.identity(card).map_or_else(
            || IdentitySet::from_facts(self.facts[card.index()]),
            IdentitySet::singleton,
        )
    }

    fn reduce_draw(&mut self, player: PlayerId, card: CardId) {
        self.hands[player.index()].push(card);
        self.historical_deck_size = self.historical_deck_size.saturating_sub(1);
    }
}

/// Copies of each identity lost so far, and whether anyone has given a rank-5
/// clue, in `history`. Recounts what the reducer tracks incrementally, to check
/// it in debug builds.
fn discards_and_five_stall(history: &[ObservedHistoryEntry]) -> ([u8; IDENTITY_COUNT], bool) {
    let mut discarded = [0_u8; IDENTITY_COUNT];
    let mut five_stalled = false;
    for earlier in history {
        if let Some(identity) = earlier.event.lost_identity() {
            discarded[identity.index()] += 1;
        } else if let ObservedEvent::Clued {
            clue: Clue::Rank(Rank::Five),
            ..
        } = earlier.event
        {
            five_stalled = true;
        }
    }
    (discarded, five_stalled)
}
