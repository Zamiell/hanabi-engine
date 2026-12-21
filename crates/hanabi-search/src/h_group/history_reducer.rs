//! Event-specific history reduction. One owned state is mutated in the same
//! order as the public journal; post-event recognizers still receive the
//! restricted `HGroupRuleEffects` capability, not this reducer.
use super::identity::{is_delayed_at, is_trash_at};
use super::ledger::ConventionCardSets;
use super::{
    ActorBeliefBefore, BluffTargetKind, Card, CardId, CardSet, Clue, ClueConnectionStep, ClueFacts,
    ClueInterpretationHypothesis, ClueInterpretationPlan, ConnectionManager, ConnectionObligation,
    ConnectionPlanningContext, ConnectionTransitionReason, ConventionCardState, ConventionJournal,
    ConventionKnowledge, ConventionTransitionDelta, ConventionTransitionResult, CurrentClueTouches,
    DirectPlayDeclines, EffectSource, FixObligations, HGroupClueInterpretation, HGroupClueKind,
    HGroupConnectionKind, HGroupMoveKind, HGroupProfile, HGroupRuleEffects, HGroupRuleId,
    HGroupState, HGroupTurnContext, HGroupTurnSnapshot, HGroupTurnView, HistoricalView,
    IdentitySet, LogicalDeductions, MAX_CLUE_TOKENS, ObservedEvent, ObservedHistoryEntry,
    PerspectiveDepth, PlayerId, PlayerSet, PlayerView, PrimaryClueInputs, PromiseId,
    PromptableBeforeClue, Rank, ReplayMemoKey, RuleExecutionContext, SnapshotContext,
    SubjectiveReplayRequest, Suit, active_invisibly_clued, apply_post_event_rules,
    bluff_play_connects, bluff_target_kind_at, bluff_target_order_is_legal,
    build_convention_knowledge, chop, claimed_identities_at_clue,
    clue_permits_direct_play_deferral, elimination_finesse_card, finesse_position_id,
    five_chop_moved_card, focus, interpretation, is_playable_at, loaded_connection_plan, primary,
    public_layers, push_signal, reconcile_connection_fact_lifecycles, record_declined_direct_plays,
    remove_card, rule_enabled, snapshot_good_touch_identities, snapshot_play_identities,
    snapshot_save_identities, subjective_action_context_before, unique_in_order, was_clued_before,
    was_clued_before_with,
};
use hanabi_core::{
    EndReason, GameStatus, IDENTITY_COUNT, STANDARD_DECK_SIZE, last_action, record_clue_facts,
};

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
    declined_direct_plays: CardSet,
    declined_direct_play_turns: Vec<(CardId, u32)>,
    implicit_saves: Vec<(CardId, IdentitySet)>,
    required_fixes: FixObligations,
    transitions: Vec<ConventionTransitionResult>,
    historical_clue_tokens: u8,
}

/// How many full rounds after an entry its reduction may see. With one round,
/// three reviewed readings changed; two rounds keep every reviewed reading.
const LOOKAHEAD_ROUNDS: u32 = 2;

/// The first turn whose start view no longer limits what `entry_index` may see.
fn entry_horizon(view: &PlayerView, entry_index: usize) -> u32 {
    let players = u32::from(view.player_count());
    view.history[entry_index].turn + 1 + LOOKAHEAD_ROUNDS * players
}

/// The state after the entries settled by a round boundary, keyed like a
/// whole replay by the view truncated there: views that share that past
/// share the state.
type CheckpointKey = ReplayMemoKey;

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

/// Two generations of at most `CHECKPOINT_LIMIT` entries each; reaching the
/// bound drops cached states only. Lives only within a replay memo scope.
#[derive(Default)]
struct Checkpoints {
    entries: std::collections::HashMap<CheckpointKey, ReplayReducer>,
    previous: std::collections::HashMap<CheckpointKey, ReplayReducer>,
}

const CHECKPOINT_LIMIT: usize = 4_096;

impl Checkpoints {
    fn get(&mut self, key: &CheckpointKey) -> Option<ReplayReducer> {
        if let Some(state) = self.entries.get(key) {
            return Some(state.clone());
        }
        let state = self.previous.remove(key)?;
        self.insert(key.clone(), state.clone());
        Some(state)
    }

    fn insert(&mut self, key: CheckpointKey, state: ReplayReducer) {
        if self.entries.len() >= CHECKPOINT_LIMIT {
            self.previous = std::mem::take(&mut self.entries);
        }
        self.entries.insert(key, state);
    }
}

thread_local! {
    static CHECKPOINTS: std::cell::RefCell<Checkpoints> = std::cell::RefCell::default();
}

#[cfg(test)]
thread_local! {
    static DISABLE_CHECKPOINTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn checkpoints_enabled() -> bool {
    #[cfg(test)]
    if DISABLE_CHECKPOINTS.get() {
        return false;
    }
    super::replay_memo_active()
}

pub(super) fn clear_checkpoints() {
    CHECKPOINTS.take();
}

/// The state cached for `key`, if any.
fn cached_checkpoint(key: &CheckpointKey) -> Option<ReplayReducer> {
    CHECKPOINTS.with_borrow_mut(|memo| memo.get(key))
}

fn store_checkpoint(key: CheckpointKey, state: ReplayReducer) {
    CHECKPOINTS.with_borrow_mut(|memo| memo.insert(key, state));
}

/// Round boundaries, oldest first, that settle at least one entry and lie
/// within `view`'s past.
fn checkpoint_boundaries(view: &PlayerView) -> impl DoubleEndedIterator<Item = u32> {
    let players = u32::from(view.player_count());
    (LOOKAHEAD_ROUNDS + 1..=view.turn / players).map(move |round| round * players)
}

/// How many entries are reduced only with what was known by `boundary`.
fn entries_settled_by(view: &PlayerView, boundary: u32) -> usize {
    let players = u32::from(view.player_count());
    view.history
        .partition_point(|entry| entry.turn + 1 + LOOKAHEAD_ROUNDS * players <= boundary)
}

/// The observer's view at the start of `turn`: what they knew then, with the
/// player who was to act then.
fn known_before_turn(view: &PlayerView, turn: u32) -> PlayerView {
    let mut known = super::chop_safety::before_historical_turn(view, turn);
    // The player to act then is whoever acted at that turn.
    known.current_player = view
        .history
        .iter()
        .find(|entry| entry.turn == turn)
        .map_or(view.current_player, |entry| entry.event.actor());
    // Once the deck is empty, each later turn counted the final round down by
    // one, except a last action that ended the game another way.
    let ended_otherwise = matches!(view.status, GameStatus::Finished(reason) if reason != EndReason::FinalRoundComplete);
    let counted = view.turn - turn - u32::from(ended_otherwise && turn < view.turn);
    known.final_turns_remaining = (known.deck_size == 0)
        .then_some(view.final_turns_remaining)
        .flatten()
        .map(|remaining| remaining.saturating_add(u8::try_from(counted).unwrap_or(u8::MAX)));
    // Identities of the observer's own cards revealed later stay known: a
    // card's identity never changes, and earlier readings already rely on it.
    let observer = known.observer.index();
    for card in &mut known.hands[observer] {
        if card.identity.is_none() {
            card.identity = view.identity(card.id);
        }
    }
    known
}

/// The Play reading selected for a clue, handed to the commit phase.
#[derive(Clone, Copy)]
struct PlayCommit<'a> {
    focus: CardId,
    gotten: &'a CardSet,
    previously_promptable: &'a CardSet,
    play_identities: IdentitySet,
    direct_play: IdentitySet,
    current_clue: &'a HGroupClueInterpretation,
    connection_identity: Option<Card>,
}

/// What the Fix phase of a clue hands to the interpretation phase.
struct FixPhase {
    priority_load: IdentitySet,
    is_required_fix: bool,
    out_of_order_repairs: Vec<ConnectionObligation>,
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
            declined_direct_plays: CardSet::default(),
            declined_direct_play_turns: Vec::new(),
            implicit_saves: Vec::new(),
            required_fixes: FixObligations::default(),
            transitions: Vec::new(),
            historical_clue_tokens: MAX_CLUE_TOKENS,
        }
    }

    #[allow(clippy::too_many_lines)]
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
    #[allow(clippy::too_many_lines)]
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
        self.declined_direct_plays.retain(|card| {
            self.declined_direct_play_turns
                .iter()
                .find_map(|(declined, turn)| (declined == card).then_some(*turn))
                .is_none_or(|turn| view.turn < turn.saturating_add(u32::from(view.player_count())))
        });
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
                declined_direct_plays,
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

    /// A newly observed Fix can explain a loaded clue even when the modeled
    /// observer cannot see the repaired card. Reconstruct only the immediate
    /// lie-component repair; do not assign the hypothetical face to knowledge.
    fn observed_hidden_prefix_fix(&self, frame: &ReplayEvent<'_>, event: ClueEvent<'_>) -> bool {
        if !rule_enabled(frame.config.profile, HGroupRuleId::Extras) {
            return false;
        }
        let ClueEvent {
            giver,
            target,
            clue,
            touched,
            ..
        } = event;
        let Some(prior) = self.clues.last() else {
            return false;
        };
        if prior.turn + 1 != frame.entry.turn
            || giver != prior.giver.next_player(self.hands.len())
            || target == frame.view.observer
            || !self.pending_connections.actor_had_pending_before(
                prior.target,
                prior.turn,
                prior.focus,
            )
        {
            return false;
        }
        let Some(focus_identity) = frame.historical.identity(prior.focus) else {
            return false;
        };
        let gotten = self.cards.protected();
        // One copy of the view, with each hidden touched card in turn given
        // each identity it could have.
        let mut conditional = frame.view.clone();
        for card in touched
            .iter()
            .filter(|card| frame.historical.identity(**card).is_none())
        {
            let Some(slot) = conditional.hands[target.index()]
                .iter()
                .position(|slot| slot.id == *card)
            else {
                continue;
            };
            let shown = conditional.hands[target.index()][slot].identity;
            for identity in IdentitySet::from_facts(self.facts[card.index()])
                .iter()
                .filter(|identity| {
                    clue.matches(*identity)
                        && !is_playable_at(self.stack_heights, *identity)
                        && frame.historical.has_unseen_copy(*identity, &self.hands)
                })
            {
                conditional.hands[target.index()][slot].identity = Some(identity);
                if loaded_connection_plan(
                    &conditional,
                    Some(&self.hands),
                    Some(&self.facts),
                    Some(&HistoricalView::new(&conditional, prior.turn)),
                    prior.giver,
                    prior.target,
                    prior.focus,
                    focus_identity,
                    &gotten,
                    &self.cards.already_playing,
                    &self.pending_connections,
                    self.stack_heights,
                )
                .flatten()
                .is_some_and(|required| {
                    required.actor == giver
                        && required.target == target
                        && required.focus == *card
                        && clue.matches(required.identity)
                }) {
                    return true;
                }
            }
            conditional.hands[target.index()][slot].identity = shown;
        }
        false
    }

    /// How many of `player`'s cards have a positive rank-1 clue.
    fn clued_ones(&self, player: PlayerId) -> usize {
        self.hands[player.index()]
            .iter()
            .filter(|card| self.facts[card.index()].has_positive_clue(Clue::Rank(Rank::One)))
            .count()
    }

    /// Permission to Discard: in the Early Game, a player who plays or
    /// discards without cluing tells the next player that they see no Play
    /// Clue, Save Clue, or required 5 Stall for that next player to give.
    /// The next player may then discard, so the actor would have protected
    /// their chop if it held a card worth a Play or Save Clue: a playable
    /// card a clue could touch without breaking Good Touch, a 5, a critical
    /// card, or a 2 with no other copy visible to the actor. The chop is read
    /// after the action's own effects, such as an Order Chop Move. When the
    /// actor sees a clue the next player must give, that player will not
    /// discard anyway, and nothing follows about their chop.
    ///
    /// Sources:
    /// - <https://hanabi.github.io/level-9/#permission-to-discard-ptd>
    /// - <https://hanabi.github.io/level-9/#extinguishing-every-clue>
    /// - User review of p4v0s1 #19 and p4v0s9 #5 (2026-12-11)
    fn apply_permission_to_discard(
        &mut self,
        view: &PlayerView,
        entry_index: usize,
        actor: PlayerId,
    ) {
        let entry = &view.history[entry_index];
        let observer = view.observer;
        let active_invisible = self.active_invisible();
        let gotten = self.cards.protected_with(&active_invisible);
        let Some(chop_card) = chop(&self.hands[observer.index()], &gotten) else {
            return;
        };
        // Extinguishing every clue excludes cards an upcoming player holding
        // two or more clued 1s will almost certainly Order Chop Move.
        if self.clued_ones(observer) >= 2 {
            return;
        }
        let historical = HistoricalView::new(view, entry.turn + 1);
        let (discarded, five_stalled) = self.losses_and_five_clue(&view.history[..=entry_index]);
        let stacks = self.stack_heights;
        // Hands both the actor and the observer can see.
        let shared = |player: usize| player != actor.index() && player != observer.index();
        let face = |card: CardId| historical.identity(card);
        let gotten_copy = |identity: Card, except: CardId| {
            gotten.iter().any(|card| {
                *card != except
                    && historical.identity(*card).map_or_else(
                        || self.signals.facts().known_identity(*card) == Some(identity),
                        |known| known == identity,
                    )
            })
        };
        let useful = |identity: Card| !is_trash_at(stacks, identity);
        let needs_save = |identity: Card| {
            let rank = identity.rank.number();
            useful(identity)
                && (rank == 5
                    || discarded[identity.index()] + 1 >= identity.rank.copies()
                    || (rank == 2
                        && !self.hands.iter().enumerate().any(|(player, hand)| {
                            shared(player)
                                && hand.iter().any(|card| face(*card) == Some(identity))
                                && chop(hand, &gotten)
                                    .is_none_or(|chop| face(chop) != Some(identity))
                        })))
        };
        let playable = |identity: Card| is_playable_at(stacks, identity);
        // A clue to `hand` that touches only new useful cards, no duplicate.
        let clean = |hand: &[CardId], clue: Clue| {
            let touched = hand
                .iter()
                .filter(|card| face(**card).is_some_and(|identity| clue.matches(identity)))
                .collect::<Vec<_>>();
            touched.iter().enumerate().all(|(index, card)| {
                gotten.contains(card)
                    || face(**card).is_some_and(|identity| {
                        useful(identity)
                            && !gotten_copy(identity, **card)
                            && !touched[..index]
                                .iter()
                                .any(|other| historical.identity(**other) == Some(identity))
                    })
            })
        };
        // In a modelled perspective a hand the actor saw may be unknown here;
        // an unseen card could have been the clue the actor left.
        if self
            .hands
            .iter()
            .enumerate()
            .any(|(player, hand)| shared(player) && hand.iter().any(|card| face(*card).is_none()))
        {
            return;
        }
        let clue_to_give = self.hands.iter().enumerate().any(|(player, hand)| {
            shared(player)
                && (chop(hand, &gotten).and_then(face).is_some_and(needs_save)
                    || hand.iter().any(|card| {
                        !gotten.contains(card)
                            && face(*card).is_some_and(|known| {
                                (playable(known) || (!five_stalled && known.rank == Rank::Five))
                                    && [Clue::Suit(known.suit), Clue::Rank(known.rank)]
                                        .into_iter()
                                        .any(|clue| clean(hand, clue))
                            })
                    }))
        });
        if clue_to_give {
            return;
        }
        let excluded = IdentitySet::all()
            .iter()
            .filter(|identity| {
                (playable(*identity) && !gotten_copy(*identity, chop_card)) || needs_save(*identity)
            })
            .collect::<Vec<_>>();
        for identity in excluded {
            push_signal(
                &mut self.signals,
                entry,
                actor,
                Some(observer),
                HGroupMoveKind::PermissionToDiscard,
                vec![chop_card],
                Some(identity),
            );
        }
    }

    /// The actor and their previous player when this entry is an Early Game
    /// play or discard that grants the observer Permission to Discard.
    fn permission_to_discard_actor(
        &self,
        view: &PlayerView,
        profile: HGroupProfile,
        entry_index: usize,
    ) -> Option<(PlayerId, PlayerId)> {
        let entry = &view.history[entry_index];
        let (actor, played) = match &entry.event {
            ObservedEvent::Played { player, card, .. } => (*player, Some(*card)),
            ObservedEvent::Discarded { player, .. } => (*player, None),
            _ => return None,
        };
        let player_count = self.hands.len();
        let previous = actor.previous_player(player_count);
        let guided = played.is_some_and(|card| {
            rule_enabled(profile, HGroupRuleId::Bluffs)
                && !was_clued_before(view, entry.turn, card)
                && self.signals.iter().any(|signal| {
                    signal.turn < entry.turn
                        && signal.cards.contains(&card)
                        && super::decision::guided_blind_play(signal.kind)
                })
        });
        (self.early_game
            && rule_enabled(profile, HGroupRuleId::Stalling)
            && self.historical_clue_tokens > 0
            && view.observer == actor.next_player(player_count)
            && !guided)
            .then_some((actor, previous))
    }

    /// A Bluff must be revealed by its target's immediate blind-play. If the
    /// target's next action is anything else, the Bluff reading was wrong:
    /// cancel its blind-play obligation and withdraw its identity claim.
    /// The card may still have that identity; nothing is excluded.
    /// <https://hanabi.github.io/level-11/#lie-principle>
    fn withdraw_unrevealed_bluffs(&mut self, entry: &ObservedHistoryEntry) {
        let Some(actor) = entry.event.acting_player() else {
            return;
        };
        let played = match entry.event {
            ObservedEvent::Played { card, .. } => Some(card),
            _ => None,
        };
        let unrevealed = self
            .signals
            .facts()
            .identity_claims()
            .iter()
            .filter(|claim| {
                claim.source == HGroupMoveKind::Bluff
                    && claim.target == Some(actor)
                    && claim.turn < entry.turn
                    && played.is_none_or(|card| !claim.cards.contains(&card))
            })
            .map(|claim| (claim.actor, claim.cards.clone(), claim.identity))
            .collect::<Vec<_>>();
        for (giver, cards, identity) in unrevealed {
            self.pending_connections.cancel_where(
                entry.turn,
                ConnectionTransitionReason::Superseded,
                |connection| {
                    connection.actor == actor
                        && connection.expected == identity
                        && connection.cards.iter().all(|card| cards.contains(card))
                },
            );
            for card in &cards {
                if !self
                    .pending_connections
                    .iter()
                    .any(|connection| connection.cards.contains(card))
                {
                    self.cards
                        .already_playing
                        .retract_card(*card, ConnectionTransitionReason::Superseded);
                    if !self.cards.explicitly_clued.contains(card) {
                        self.cards
                            .invisibly_clued
                            .retract_card(*card, ConnectionTransitionReason::Superseded);
                    }
                }
            }
            push_signal(
                &mut self.signals,
                entry,
                giver,
                Some(actor),
                HGroupMoveKind::UnrevealedBluff,
                cards,
                Some(identity),
            );
        }
    }

    #[allow(clippy::too_many_lines)]
    fn reduce_clue(&mut self, frame: &mut ReplayEvent<'_>, event: ClueEvent<'_>) {
        let view = frame.view;
        let profile = frame.config.profile;
        let allow_blind_reverse_empathy = frame.config.allow_blind_reverse_empathy;
        let entry = frame.entry;
        let clue_tokens_before = frame.before.clue_tokens;
        let ClueEvent {
            giver,
            target,
            clue,
            touched,
            untouched,
        } = event;

        let Some(FixPhase {
            priority_load,
            is_required_fix,
            out_of_order_repairs,
        }) = self.settle_fix_before_clue(frame, event)
        else {
            return;
        };
        let historical = &frame.historical;
        let before = &frame.before;
        let active_invisible = self.active_invisible();
        let gotten = self.cards.protected_with(&active_invisible);
        let old_chop = chop(&self.hands[target.index()], &gotten);
        // Chop movement protects a card but does not give it a Good Touch
        // promise. Its first physical clue must create the same continuing
        // collateral promise as a first clue on any other unpromised card.
        // https://hanabi.github.io/level-6/#chop-moves--tempo-clues
        let newly_touched = touched
            .iter()
            .copied()
            .filter(|card| {
                !self.cards.explicitly_clued.contains(card) && !active_invisible.contains(card)
            })
            .collect::<Vec<_>>();
        let previously_promptable = self
            .cards
            .explicitly_clued
            .union(&active_invisible)
            .copied()
            .collect::<CardSet>();
        self.displace_giver_connections(giver, touched, historical, entry.turn);
        record_clue_facts(&mut self.facts, clue, touched, untouched);
        self.cards.explicitly_clued.extend(touched.iter().copied());
        if let Some(focus) = focus(&self.hands[target.index()], touched, old_chop, &gotten) {
            let focus_identity = historical.identity(focus);
            // Save meaning depends on the actual pre-clue chop, not
            // another card that could be a Positional Discard.
            // https://hanabi.github.io/level-1/#the-5-save
            let focus_was_chop = old_chop == Some(focus);
            let raw_focus_identities = self.identity_domain(historical, focus);
            // The Load Clue relocates the connector promised by Priority.
            // It does not introduce an unrelated delayed rank-clue branch.
            let raw_focus_identities = if priority_load.is_empty() {
                raw_focus_identities
            } else {
                raw_focus_identities.intersection(priority_load)
            };
            let mut focus_identities = raw_focus_identities;
            let mut claimed_identities = IdentitySet::default();
            if focus_identity.is_none() {
                // Good Touch lets a recipient eliminate identities
                // already promised on live cards elsewhere. Apply the
                // elimination to the whole focus domain, including
                // Save possibilities: a newly touched 2 beside an
                // existing saved Red 2 cannot itself be Red 2.
                claimed_identities = claimed_identities_at_clue(
                    focus,
                    &self.hands,
                    historical,
                    &self.facts,
                    self.signals.facts(),
                    &self.clues,
                    &gotten,
                    &self.pending_connections,
                );
                focus_identities = focus_identities.without(claimed_identities);
            }
            let active_connector_identity = self
                .pending_connections
                .active()
                .find(|connection| {
                    connection.actor == target
                        && connection.cards.first() == Some(&focus)
                        && clue.matches(connection.expected)
                })
                .map(|connection| connection.expected);
            let snapshot_context = SnapshotContext {
                profile,
                giver,
                target,
                focus,
                view,
                hands: &self.hands,
                facts: &self.facts,
                gotten: &previously_promptable,
                already_playing: &self.cards.already_playing,
                pending_connections: &self.pending_connections,
                convention_facts: self.signals.facts(),
                chop_moved: &self.cards.chop_moved,
                stack_heights: self.stack_heights,
                allow_blind_reverse_empathy,
            };
            let mut play_identities = active_connector_identity.map_or_else(
                || snapshot_play_identities(&snapshot_context, focus_identities, entry.turn),
                IdentitySet::singleton,
            );
            if focus_identity.is_none()
                && clue == Clue::Rank(Rank::Two)
                && !claimed_identities.is_empty()
            {
                // Good Touch rejects a duplicated direct play, but it
                // must not erase an independently valid delayed
                // connection before the recipient can retain that
                // branch in superposition. For example, a rank-2 clue
                // can still mean green 2 through a visible green-1
                // Reverse Finesse even when another touched card is
                // provisionally claimed as green 2. Candidate
                // validation decides whether the overall clue is a
                // useful duplication; rank-2 identity compilation must
                // first preserve every convention-readable branch.
                let delayed_claimed = raw_focus_identities
                    .intersection(claimed_identities)
                    .iter()
                    .filter(|identity| is_delayed_at(self.stack_heights, *identity))
                    .collect::<IdentitySet>();
                let delayed_claimed_plays =
                    snapshot_play_identities(&snapshot_context, delayed_claimed, entry.turn);
                focus_identities = focus_identities.union(delayed_claimed_plays);
                play_identities = play_identities.union(delayed_claimed_plays);
            }
            // Speculation reads this pre-clue convention snapshot. Pushing
            // the new Play signal may reactivate a previously fixed card,
            // and commit plans from the facts after that push; so commit
            // takes its Fix from the speculative hypothesis instead of
            // recomputing one, which would manufacture a loaded connection
            // and Fix that simulation never proposed.
            let convention_facts_before_clue = self.signals.facts().clone();
            let connection_context = ConnectionPlanningContext {
                profile,
                view,
                turn: entry.turn,
                giver,
                target,
                focus,
                clue,
                touches: CurrentClueTouches(touched),
                hands: &self.hands,
                facts: &self.facts,
                facts_before: &before.facts,
                clues: &self.clues,
                promptable_before: PromptableBeforeClue(&previously_promptable),
                protected_before: &gotten,
                already_playing: &self.cards.already_playing,
                declined_direct_plays: &self.declined_direct_plays,
                convention_facts: &convention_facts_before_clue,
                chop_moved: &self.cards.chop_moved,
                stack_heights: self.stack_heights,
                allow_blind_reverse_empathy,
            };
            let impossible_shorter_readings;
            (play_identities, impossible_shorter_readings) = self.longer_connection_readings(
                &connection_context,
                historical,
                focus_was_chop,
                focus_identities,
                play_identities,
            );
            let three_bluff_targets =
                self.three_bluff_targets(&connection_context, historical, focus_identities);
            let mut intermediate_bluff = !three_bluff_targets.is_empty();
            play_identities = play_identities.union(three_bluff_targets);
            let (interpretation_plan, low_score_number_five) = self.primary_reading(
                &connection_context,
                historical,
                focus_was_chop,
                focus_identities,
                play_identities,
                clue_tokens_before,
                is_required_fix,
            );
            let kind = interpretation_plan.kind;
            // An observer can recognize a visible Finesse prefix
            // without knowing the hidden continuation. Keep that
            // evidence separate from committed card identities.
            // https://hanabi.github.io/level-5/#the-ambiguous-finesse
            let unresolved_visible_prefix = if kind == HGroupClueKind::Unrecognized
                && interpretation_plan.suppression.is_none()
                && matches!(clue, Clue::Suit(_))
                && rule_enabled(profile, HGroupRuleId::BasicMoves)
            {
                self.visible_finesse_prefix(&connection_context, historical)
            } else {
                Vec::new()
            };
            play_identities = interpretation_plan.play_identities;
            let save_identities = interpretation_plan.save_identities;
            let target_already_loaded = self.pending_connections.actor_has_active(target);
            let direct_play = play_identities
                .iter()
                .filter(|identity| {
                    is_playable_at(self.stack_heights, *identity)
                        && !self.pending_connections.identity_is_queued(*identity)
                })
                .collect::<IdentitySet>();
            let mut connection_hypotheses = play_identities
                .iter()
                .map(|identity| {
                    connection_context.simulate(
                        identity,
                        &self.pending_connections,
                        &self.cards.invisibly_clued,
                    )
                })
                .collect::<Vec<_>>();
            // A rank-3 clue may superficially look like a Self 3
            // Bluff, but a complete two-card chain to the focus is a
            // Double Finesse instead. Bluff recognition is the
            // fallback only when the recipient cannot see that full
            // connecting line.
            // Sources:
            // - https://hanabi.github.io/level-2/#the-reverse-finesse
            // - https://hanabi.github.io/level-13/#the-3-bluff
            if intermediate_bluff
                && connection_hypotheses
                    .iter()
                    .any(|hypothesis| hypothesis.connection_steps.len() > 1)
            {
                intermediate_bluff = false;
            }
            for hypothesis in &connection_hypotheses {
                let Some(required) = hypothesis.required_fix else {
                    continue;
                };
                if focus_identity == Some(hypothesis.focus_identity) {
                    self.required_fixes.insert_unconditional(required);
                } else if focus_identity.is_none() {
                    self.required_fixes.insert_conditional(
                        entry.turn,
                        focus,
                        hypothesis.focus_identity,
                        required,
                    );
                }
            }
            // When the receiver reads the longer Double Finesse because every
            // copy of the shorter identity is visible, that shorter reading
            // is impossible: Alice sees both purple 4s at p4v0s1 #19, so her
            // purple card reads as purple 2 or purple 5 and the delayed
            // purple 5 connection is unique.
            if !impossible_shorter_readings.is_empty() {
                let possible = play_identities.without(impossible_shorter_readings);
                if !possible.is_empty() {
                    play_identities = possible;
                    connection_hypotheses
                        .retain(|hypothesis| play_identities.contains(hypothesis.focus_identity));
                }
            }
            let connection_identity = self.choose_connection_identity(
                profile,
                focus_identity,
                play_identities,
                &connection_hypotheses,
                target_already_loaded && !direct_play.is_empty(),
            );
            let focus_identities = if focus_was_chop {
                play_identities.union(save_identities)
            } else {
                play_identities
            };
            let new_non_focus = newly_touched
                .iter()
                .copied()
                .filter(|card| *card != focus)
                .collect::<Vec<_>>();
            let completing_suit = matches!(kind, HGroupClueKind::Play)
                .then(|| play_identities.single())
                .flatten()
                .filter(|identity| {
                    clue == Clue::Suit(identity.suit)
                        && identity.rank == Rank::Five
                        && is_playable_at(self.stack_heights, *identity)
                });
            let (non_focus_identities, non_focus_trash_identities) = self.non_focus_readings(
                &connection_context,
                historical,
                &new_non_focus,
                focus_identities,
                completing_suit.is_some(),
            );
            let current_clue = HGroupClueInterpretation {
                turn: entry.turn,
                giver,
                target,
                clue,
                touched: touched.to_vec(),
                stack_heights: self.stack_heights,
                focus,
                focus_was_chop,
                kind,
                focus_identities,
                play_identities,
                save_identities,
                new_non_focus,
                non_focus_identities,
                non_focus_trash_identities,
                // Prompt candidates need actual clue information.
                // A chop-moved card is protected for chop/layout
                // purposes, but remains an unknown card and cannot be
                // Prompted merely because it was moved.
                previously_gotten: previously_promptable.iter().copied().collect(),
                hypotheses: connection_hypotheses,
                unresolved_visible_prefix,
            };
            self.clues.push(current_clue.clone());
            let signal_kind = match kind {
                HGroupClueKind::Play | HGroupClueKind::PlayOrSave => Some(HGroupMoveKind::PlayClue),
                HGroupClueKind::Save(_) => Some(HGroupMoveKind::SaveClue),
                HGroupClueKind::Unrecognized => None,
            };
            if let Some(signal_kind) = signal_kind {
                let signal_identity = if signal_kind == HGroupMoveKind::PlayClue {
                    connection_identity.or(focus_identity)
                } else {
                    focus_identity
                };
                push_signal(
                    &mut self.signals,
                    entry,
                    giver,
                    Some(target),
                    signal_kind,
                    vec![focus],
                    signal_identity,
                );
            }
            if matches!(kind, HGroupClueKind::Play) && !low_score_number_five && !intermediate_bluff
            {
                self.commit_play_connections(
                    frame,
                    event,
                    &PlayCommit {
                        focus,
                        gotten: &gotten,
                        previously_promptable: &previously_promptable,
                        play_identities,
                        direct_play,
                        current_clue: &current_clue,
                        connection_identity,
                    },
                );
            }
            if is_required_fix {
                self.required_fixes.retain(|obligation| {
                    !obligation
                        .required
                        .is_fixed_by(giver, target, clue, touched)
                });
            }
        }
        for connection in out_of_order_repairs {
            self.pending_connections.cancel_where(
                entry.turn,
                ConnectionTransitionReason::Fixed,
                |old| old.focus == connection.focus && old.expected == connection.expected,
            );
            // The Fix disambiguates the original color clue. Its collateral
            // cannot keep the trash note derived from the rejected external
            // Finesse, and the original focus retains its Play promise.
            for prior in &mut self.clues {
                if prior.focus == connection.focus && prior.turn < entry.turn {
                    prior
                        .non_focus_trash_identities
                        .retain(|(card, _)| !connection.cards.contains(card));
                    for (card, identities) in &mut prior.non_focus_identities {
                        if connection.cards.contains(card) {
                            *identities = IdentitySet::singleton(connection.expected);
                        }
                    }
                }
            }
            push_signal(
                &mut self.signals,
                entry,
                giver,
                Some(target),
                HGroupMoveKind::PlayClue,
                vec![connection.focus],
                Some(connection.focus_identity),
            );
            push_signal(
                &mut self.signals,
                entry,
                giver,
                Some(target),
                HGroupMoveKind::Prompt,
                connection.cards.clone(),
                Some(connection.expected),
            );
            let focus = connection.focus;
            let promise = self.pending_connections.start(entry.turn, connection);
            self.cards
                .already_playing
                .insert_from(EffectSource::Promise(promise), focus);
        }
        self.historical_clue_tokens = self.historical_clue_tokens.saturating_sub(1);
    }

    /// The single identity whose connection this clue commits, if any: the
    /// visible focus, a unique play identity, a unique delayed identity, or
    /// the best loaded line.
    fn choose_connection_identity(
        &self,
        profile: HGroupProfile,
        focus_identity: Option<Card>,
        play_identities: IdentitySet,
        connection_hypotheses: &[ClueInterpretationHypothesis],
        direct_play_to_loaded_target: bool,
    ) -> Option<Card> {
        let inferred_connection_identity = focus_identity
            .or_else(|| play_identities.single())
            .or_else(|| {
                // The recipient can initially have both a direct
                // and a delayed identity in their note. Preserve a
                // unique delayed interpretation so intervening
                // blind plays can demonstrate and resolve it.
                let delayed = play_identities
                    .iter()
                    .filter(|identity| is_delayed_at(self.stack_heights, *identity))
                    .collect::<IdentitySet>();
                delayed.single()
            })
            .or_else(|| {
                // A loaded clue can leave the recipient with
                // several delayed identities. Prefer a clean line
                // over one that first requires a Fix, then compare
                // full executable line lengths, including playable
                // layers before a connector. Rank alone cannot
                // distinguish a plain Purple-2 Finesse from a
                // Red-2 Clandestine Finesse through Purple 1.
                rule_enabled(profile, HGroupRuleId::Extras)
                    .then(|| {
                        connection_hypotheses
                            .iter()
                            .filter(|hypothesis| hypothesis.loaded)
                            .max_by_key(|hypothesis| {
                                let identity = hypothesis.focus_identity;
                                let base = identity
                                    .rank
                                    .number()
                                    .saturating_sub(self.stack_heights[identity.suit.index()]);
                                let layers = hypothesis
                                    .connection_steps
                                    .iter()
                                    .map(|connection| connection.cards.len().saturating_sub(1))
                                    .sum::<usize>();
                                (
                                    hypothesis.required_fix.is_none(),
                                    usize::from(base) + layers,
                                    core::cmp::Reverse(identity.index()),
                                )
                            })
                            .map(|hypothesis| hypothesis.focus_identity)
                    })
                    .flatten()
            });
        if focus_identity.is_none()
            && direct_play_to_loaded_target
            && !inferred_connection_identity.is_some_and(|identity| {
                connection_hypotheses.iter().any(|hypothesis| {
                    hypothesis.focus_identity == identity
                        && hypothesis.loaded
                        && hypothesis.required_fix.is_some()
                })
            })
        {
            // A new direct Play Clue to a loaded player gives them
            // another explicit play. It does not manufacture a
            // second speculative finesse from delayed identities
            // that happen to match the same rank/color clue.
            None
        } else {
            inferred_connection_identity
        }
    }

    /// What the newly touched cards other than the focus may be under Good
    /// Touch, and which of them the clue marks as known trash.
    /// <https://hanabi.github.io/level-1/#good-touch-principle>
    #[allow(clippy::type_complexity)]
    fn non_focus_readings(
        &self,
        context: &ConnectionPlanningContext<'_>,
        historical: &HistoricalView<'_>,
        new_non_focus: &[CardId],
        focus_identities: IdentitySet,
        completes_suit: bool,
    ) -> (Vec<(CardId, IdentitySet)>, Vec<(CardId, IdentitySet)>) {
        let view = context.view;
        let previously_promptable = context.promptable_before.0;
        let non_focus_identities = new_non_focus
            .iter()
            .copied()
            .map(|card| {
                let direct = self.identity_domain(historical, card);
                let good_touch = snapshot_good_touch_identities(
                    card,
                    direct,
                    view,
                    &self.hands,
                    previously_promptable,
                    self.stack_heights,
                    self.public_removed,
                );
                // Good Touch forbids an actual duplicate, but an
                // ambiguous focus does not claim every identity in
                // its domain. For a two-card rank-1 clue, the
                // non-focus card is still safe as the first play;
                // subtracting the focus's entire mask erased that
                // promise. Larger duplicate-rank clues retain
                // focused-play semantics: representing all their
                // pairwise distinctness requires correlated belief
                // branches rather than independent card masks.
                let claimed_focus = if focus_identities.len() == 1 || new_non_focus.len() != 1 {
                    focus_identities
                } else {
                    IdentitySet::default()
                };
                let good_touch = good_touch.without(claimed_focus);
                (card, good_touch)
            })
            .collect::<Vec<_>>();
        let non_focus_trash_identities = non_focus_identities
            .iter()
            .filter_map(|(card, good_touch)| {
                let direct = self.identity_domain(historical, *card);
                let trash = if completes_suit {
                    direct.without(focus_identities).without(*good_touch)
                } else if good_touch.is_empty() {
                    // Every useful identity is already accounted for
                    // (including the exact focus). Collateral can be
                    // known trash, including identities secured in other hands,
                    // not an impossible Good-Touch promise
                    // that falls back to the full literal domain.
                    // https://hanabi.github.io/level-1/#good-touch-principle
                    let useful = snapshot_good_touch_identities(
                        *card,
                        direct,
                        view,
                        &self.hands,
                        previously_promptable,
                        self.stack_heights,
                        self.public_removed,
                    );
                    direct.without(useful)
                } else {
                    IdentitySet::default()
                };
                (!trash.is_empty()).then_some((*card, trash))
            })
            .collect();
        (non_focus_identities, non_focus_trash_identities)
    }

    /// The focus identities a 3 clue could be Bluffing with: none unless the
    /// next player's Finesse Position holds a card that would play without
    /// connecting to the clue.
    /// <https://hanabi.github.io/level-13/#the-3-bluff>
    fn three_bluff_targets(
        &self,
        context: &ConnectionPlanningContext<'_>,
        historical: &HistoricalView<'_>,
        focus_identities: IdentitySet,
    ) -> IdentitySet {
        let clue = context.clue;
        if !rule_enabled(context.profile, HGroupRuleId::IntermediateBluffs)
            || clue != Clue::Rank(Rank::Three)
            || focus_identities
                .iter()
                .any(|identity| is_playable_at(self.stack_heights, identity))
        {
            return IdentitySet::default();
        }
        let actor = context.giver.next_player(self.hands.len());
        let bluff_card =
            finesse_position_id(&self.hands[actor.index()], context.protected_before, 0);
        let bluff_is_credible = bluff_card.is_some_and(|card| {
            historical
                .identity(card)
                .map_or(actor == context.view.observer, |identity| {
                    is_playable_at(self.stack_heights, identity)
                        && !bluff_play_connects(clue, identity)
                })
        });
        if !bluff_target_order_is_legal(clue, actor, context.target) || !bluff_is_credible {
            return IdentitySet::default();
        }
        focus_identities
            .iter()
            .filter(|identity| {
                bluff_target_kind_at(self.stack_heights, clue, *identity)
                    == Some(BluffTargetKind::Three)
            })
            .collect::<IdentitySet>()
    }

    /// Level 9 changes where a Save may be given, not what
    /// needs saving. Resolve secured identities from this
    /// event's information, never from later draws/reveals.
    /// <https://hanabi.github.io/level-9/#the-8-clue-save-8cs>
    fn eight_clue_save_identities(
        &self,
        context: &ConnectionPlanningContext<'_>,
        historical: &HistoricalView<'_>,
        focus_identities: IdentitySet,
    ) -> IdentitySet {
        let focus = context.focus;
        let gotten = context.protected_before;
        focus_identities
            .iter()
            .filter(|identity| {
                !is_trash_at(self.stack_heights, *identity)
                    && !gotten.iter().copied().any(|other| {
                        if other == focus {
                            return false;
                        }
                        historical.identity(other) == Some(*identity)
                            || primary::protected_identity_from_clues(
                                other,
                                context.facts_before[other.index()],
                                self.stack_heights,
                                self.clues.iter(),
                            ) == Some(*identity)
                    })
            })
            .collect::<IdentitySet>()
    }

    /// Reconfirming an existing play is a Burn/Fill-In, not a fresh Play or
    /// Tempo promise. Preserve the older promise.
    /// <https://hanabi.github.io/level-6/#the-tempo-clue>
    fn reclues_only_existing_plays(&self, context: &ConnectionPlanningContext<'_>) -> bool {
        let touched = context.touches.0;
        let previously_promptable = context.promptable_before.0;
        let convention_facts_before_clue = context.convention_facts;
        touched.iter().all(|card| {
            previously_promptable.contains(card)
                && (self.cards.already_playing.contains(card)
                    || primary::prior_play_is_ready(
                        *card,
                        context.facts_before[card.index()],
                        self.stack_heights,
                        self.clues.iter(),
                    )
                    || convention_facts_before_clue
                        .known_identity(*card)
                        .is_some_and(|identity| is_playable_at(self.stack_heights, identity)))
        })
    }

    /// Chooses the clue's primary reading (Play, Save, or neither) from the
    /// focus's possible identities, after the stalls and other readings that
    /// suppress it. Also reports a Low Score Phase number 5.
    #[allow(clippy::too_many_arguments)]
    fn primary_reading(
        &self,
        context: &ConnectionPlanningContext<'_>,
        historical: &HistoricalView<'_>,
        focus_was_chop: bool,
        focus_identities: IdentitySet,
        play_identities: IdentitySet,
        clue_tokens_before: u8,
        is_required_fix: bool,
    ) -> (ClueInterpretationPlan, bool) {
        let profile = context.profile;
        let view = context.view;
        let turn = context.turn;
        let (giver, target, clue) = (&context.giver, &context.target, &context.clue);
        let touched = context.touches.0;
        let focus = context.focus;
        let gotten = context.protected_before;
        let eight_clue_save_position = rule_enabled(profile, HGroupRuleId::Stalling)
            && !self.early_game
            && clue_tokens_before == MAX_CLUE_TOKENS
            && !gotten.contains(&focus)
            && self.hands[target.index()].last() != Some(&focus);
        let eight_save_identities = if eight_clue_save_position {
            self.eight_clue_save_identities(context, historical, focus_identities)
        } else {
            IdentitySet::default()
        };
        let eight_clue_save = !eight_save_identities.is_empty();
        let save_identities = snapshot_save_identities(
            if eight_clue_save_position {
                eight_save_identities
            } else {
                focus_identities
            },
            *clue,
            *giver,
            focus,
            focus_was_chop,
            eight_clue_save,
            view,
            &self.hands,
            gotten,
            play_identities,
            self.stack_heights,
            self.public_removed,
        );
        let score = self
            .stack_heights
            .iter()
            .map(|height| usize::from(*height))
            .sum::<usize>();
        let low_score_number_five = rule_enabled(profile, HGroupRuleId::FiveTech)
                    && *clue == Clue::Rank(Rank::Five)
                    // Level 19 turns off Play Clues, not ordinary 5 Saves.
                    // https://hanabi.github.io/level-19/#no-play-clues-with-a-number-5-clue-in-the-low-score-phase
                    && save_identities.is_empty()
                    && score < 2 * Suit::ALL.len();
        let early_five_stall = rule_enabled(profile, HGroupRuleId::BasicMoves)
            && self.early_game
            && *clue == Clue::Rank(Rank::Five)
            && !focus_was_chop;
        let eight_clue_five_stall = rule_enabled(profile, HGroupRuleId::Stalling)
                    && !self.early_game
                    && clue_tokens_before == MAX_CLUE_TOKENS
                    && *clue == Clue::Rank(Rank::Five)
                    && !focus_was_chop
                    && !eight_clue_save
                    // Eight tokens allow a last-resort Stall; they do
                    // not erase a valid Play Clue on an off-chop five.
                    // https://hanabi.github.io/level-9/#5-stalls-are-a-last-resort
                    && play_identities.is_empty();
        let five_chop_move = rule_enabled(profile, HGroupRuleId::ChopMoves)
            && *clue == Clue::Rank(Rank::Five)
            && !early_five_stall
            && !eight_clue_five_stall
            && five_chop_moved_card(&self.hands[target.index()], touched, gotten).is_some();
        let no_information_reclue = touched
            .iter()
            .all(|card| was_clued_before_with(view, turn, *card, *clue));
        let already_playing_reclue = self.reclues_only_existing_plays(context);
        let interpretation_plan = ClueInterpretationPlan::resolve(PrimaryClueInputs {
            clue: *clue,
            play_identities,
            save_identities,
            stack_heights: self.stack_heights,
            eight_clue_save,
            suppressions: [
                is_required_fix.then_some(primary::PrimarySuppression::Fix),
                five_chop_move.then_some(primary::PrimarySuppression::FiveChopMove),
                low_score_number_five.then_some(primary::PrimarySuppression::LowScoreFive),
                early_five_stall.then_some(primary::PrimarySuppression::EarlyFiveStall),
                eight_clue_five_stall.then_some(primary::PrimarySuppression::EightClueFiveStall),
                no_information_reclue.then_some(primary::PrimarySuppression::NoInformationReclue),
                already_playing_reclue.then_some(primary::PrimarySuppression::AlreadyPlayingReclue),
            ],
        });
        debug_assert_eq!(
            interpretation_plan.suppression.is_some(),
            matches!(interpretation_plan.kind, HGroupClueKind::Unrecognized)
                && (is_required_fix
                    || five_chop_move
                    || low_score_number_five
                    || early_five_stall
                    || eight_clue_five_stall
                    || no_information_reclue
                    || already_playing_reclue)
        );
        (interpretation_plan, low_score_number_five)
    }

    /// An observer can recognize a visible Finesse prefix without knowing the
    /// hidden continuation. Returns the visible Finesse steps of a complete,
    /// feasible line to the focus, kept apart from committed identities.
    /// <https://hanabi.github.io/level-5/#the-ambiguous-finesse>
    fn visible_finesse_prefix(
        &self,
        connection_context: &ConnectionPlanningContext<'_>,
        historical: &HistoricalView<'_>,
    ) -> Vec<ClueConnectionStep> {
        let view = connection_context.view;
        let focus = connection_context.focus;
        historical
            .identity(focus)
            .and_then(|identity| {
                let height = self.stack_heights[identity.suit.index()];
                if identity.rank.number() <= height + 2 {
                    return None;
                }
                let context = ConnectionPlanningContext {
                    allow_blind_reverse_empathy: true,
                    ..*connection_context
                };
                let plan = context.simulate(
                    identity,
                    &self.pending_connections,
                    &self.cards.invisibly_clued,
                );
                let complete = self.connection_complete(&context, identity, &plan);
                let feasible = plan.connection_steps.iter().all(|step| {
                    step.cards.last().is_some_and(|card| {
                        historical.identity(*card) == Some(step.expected)
                            || (step.actor == view.observer
                                && step.cards.iter().all(|candidate| {
                                    self.facts[candidate.index()].allows(step.expected)
                                })
                                && historical.has_unseen_copy(step.expected, &self.hands))
                    })
                });
                (complete && feasible && plan.required_fix.is_none()).then(|| {
                    plan.connection_steps
                        .into_iter()
                        .take_while(|step| {
                            step.kind == HGroupConnectionKind::Finesse
                                && step.cards.last().is_some_and(|card| {
                                    historical.identity(*card) == Some(step.expected)
                                })
                        })
                        .collect::<Vec<_>>()
                })
            })
            .unwrap_or_default()
    }

    /// A giver who clues a card they were themselves promised to play has
    /// handed that play to the recipient: their own pending connections for
    /// the touched identities are cancelled.
    fn displace_giver_connections(
        &mut self,
        giver: PlayerId,
        touched: &[CardId],
        historical: &HistoricalView<'_>,
        turn: u32,
    ) {
        let displaced_connections = self
            .pending_connections
            .iter()
            .filter(|connection| connection.actor == giver)
            .filter(|connection| {
                touched
                    .iter()
                    .any(|card| historical.identity(*card) == Some(connection.expected))
            })
            .flat_map(|connection| connection.cards.iter().copied())
            .collect::<CardSet>();
        if !displaced_connections.is_empty() {
            self.pending_connections.cancel_where(
                turn,
                ConnectionTransitionReason::DisplacedByClue,
                |connection| {
                    connection.actor == giver
                        && touched
                            .iter()
                            .any(|card| historical.identity(*card) == Some(connection.expected))
                },
            );
            for displaced in displaced_connections {
                self.cards.already_playing.remove(&displaced);
                self.release_invisible(displaced);
            }
        }
    }

    /// Phase 4 of a clue: commit the chosen Play reading's connections.
    #[allow(clippy::too_many_lines)]
    fn commit_play_connections(
        &mut self,
        frame: &ReplayEvent<'_>,
        event: ClueEvent<'_>,
        chosen: &PlayCommit<'_>,
    ) {
        let PlayCommit {
            focus,
            gotten,
            previously_promptable,
            play_identities,
            direct_play,
            current_clue,
            connection_identity,
        } = *chosen;
        let focus_identity = frame.historical.identity(focus);
        let event_connection_transition_start = frame.event_connection_transition_start;
        let view = frame.view;
        let profile = frame.config.profile;
        let allow_blind_reverse_empathy = frame.config.allow_blind_reverse_empathy;
        let entry = frame.entry;
        let historical = &frame.historical;
        let before = &frame.before;
        let ClueEvent {
            giver,
            target,
            clue,
            touched,
            ..
        } = event;

        let previous_connections = self.pending_connections.iter().cloned().collect::<Vec<_>>();
        let committed_plan = ConnectionPlanningContext {
            profile,
            view,
            turn: entry.turn,
            giver,
            target,
            focus,
            clue,
            touches: CurrentClueTouches(touched),
            hands: &self.hands,
            facts: &self.facts,
            facts_before: &before.facts,
            clues: &self.clues,
            promptable_before: PromptableBeforeClue(previously_promptable),
            protected_before: gotten,
            already_playing: &self.cards.already_playing,
            declined_direct_plays: &self.declined_direct_plays,
            convention_facts: self.signals.facts(),
            chop_moved: &self.cards.chop_moved,
            stack_heights: self.stack_heights,
            allow_blind_reverse_empathy,
        };
        let (new_connections, _recomputed_fix) = committed_plan.commit(
            connection_identity,
            &mut self.pending_connections,
            &mut self.cards.invisibly_clued,
        );
        // Anyone who cannot see the focus (the receiver, or a
        // modeled player who shares that blindness) waits for the
        // optional last blind play before settling the reading.
        if focus_identity.is_none()
            && let Some(reading) = connection_identity
            && let Some(extension) = double_finesse_extension(
                reading,
                clue,
                focus,
                &new_connections,
                &self.hands,
                gotten,
                &self.cards.already_playing,
                historical,
                self.facts[focus.index()],
            )
        {
            // The optional step's card is reserved like any
            // other blind connector until its actor declines it.
            if let Some(card) = self
                .pending_connections
                .start_double_finesse_extension(entry.turn, extension, reading)
            {
                self.cards.invisibly_clued.insert(card);
            }
        }
        // The hypothesis is the canonical speculative result.
        // Commit materializes its connection graph, but must
        // not independently invent a repair obligation after
        // clue-state mutations have occurred.
        let scheduled_fix = connection_identity.and_then(|identity| {
            current_clue
                .hypotheses
                .iter()
                .find(|hypothesis| hypothesis.focus_identity == identity)
                .and_then(|hypothesis| hypothesis.required_fix)
        });
        if let (Some(required), Some(identity)) = (scheduled_fix, connection_identity) {
            if focus_identity.is_some() {
                self.required_fixes.insert_unconditional(required);
            } else {
                self.required_fixes
                    .insert_conditional(entry.turn, focus, identity, required);
            }
        }
        reconcile_connection_fact_lifecycles(
            &self.pending_connections,
            event_connection_transition_start,
            &mut self.cards.invisibly_clued,
            &mut self.cards.already_playing,
            &mut self.cards.forced_playable,
        );
        for connection in &new_connections {
            let elimination_finesse = self.signals.facts().identity_claims().iter().any(|claim| {
                claim.source == HGroupMoveKind::Elimination
                    && claim.target == Some(connection.actor)
                    && claim.identity == connection.expected
                    && connection
                        .cards
                        .first()
                        .is_some_and(|card| claim.cards.contains(card))
            });
            push_signal(
                &mut self.signals,
                entry,
                giver,
                Some(connection.actor),
                if elimination_finesse {
                    HGroupMoveKind::EliminationFinesse
                } else if connection.kind == HGroupConnectionKind::Finesse
                    && connection.cards.len() > 1
                {
                    HGroupMoveKind::LayeredFinesse
                } else {
                    match connection.kind {
                        HGroupConnectionKind::Prompt => HGroupMoveKind::Prompt,
                        HGroupConnectionKind::Finesse => HGroupMoveKind::Finesse,
                    }
                },
                connection.cards.clone(),
                Some(connection.expected),
            );

            let player_count = self.hands.len();
            let target_distance = giver.seat_distance(target, player_count);
            let actor_distance = giver.seat_distance(connection.actor, player_count);
            if connection.kind == HGroupConnectionKind::Finesse && actor_distance > target_distance
            {
                // The executable graph is also the source of
                // the named Level-2 interpretation. Deriving
                // Reverse Finesse independently from the
                // focus identity failed whenever that identity
                // was hidden from the recipient.
                // Source: https://hanabi.github.io/level-2/#the-reverse-finesse
                push_signal(
                    &mut self.signals,
                    entry,
                    giver,
                    Some(connection.actor),
                    HGroupMoveKind::ReverseFinesse,
                    connection.cards.clone(),
                    Some(connection.expected),
                );
            }

            // The ordered graph is the executable mechanism,
            // but preserve the exact Level-5 name as an audit
            // signal. This keeps Hidden, Clandestine, Queued,
            // and Ambiguous Finesses distinguishable without
            // giving each one a second transition system.
            // Sources:
            // - https://hanabi.github.io/level-5/#the-hidden-finesse
            // - https://hanabi.github.io/level-5/#the-clandestine-finesse
            // - https://hanabi.github.io/level-5/#the-queued-finesse
            // - https://hanabi.github.io/level-5/#the-ambiguous-finesse
            if rule_enabled(profile, HGroupRuleId::SpecialFinesses)
                && connection.kind == HGroupConnectionKind::Finesse
            {
                let was_queued = previous_connections
                    .iter()
                    .any(|prior| prior.actor == connection.actor);
                let matching_finesse_positions = self
                    .hands
                    .iter()
                    .enumerate()
                    .filter(|(player, _)| *player != target.index())
                    .filter_map(|(player, hand)| {
                        finesse_position_id(hand, previously_promptable, 0)
                            .filter(|card| historical.identity(*card) == Some(connection.expected))
                            .map(|_| player)
                    })
                    .count();
                let first_actual = connection
                    .cards
                    .first()
                    .and_then(|card| historical.identity(*card));
                let exact = if was_queued {
                    Some(HGroupMoveKind::QueuedFinesse)
                } else if matching_finesse_positions > 1 {
                    Some(HGroupMoveKind::AmbiguousFinesse)
                } else if connection.cards.len() > 1
                    && first_actual.is_some_and(|identity| bluff_play_connects(clue, identity))
                {
                    Some(HGroupMoveKind::ClandestineFinesse)
                } else if connection.cards.len() > 1 {
                    Some(HGroupMoveKind::LayeredFinesse)
                } else if new_connections.iter().any(|other| {
                    // Hidden only when the Prompted card is not the
                    // promised card: it plays as something else and
                    // the Finesse follows. A correct Prompt beside a
                    // Finesse is the Level-2 Prompt + Finesse.
                    // https://hanabi.github.io/level-5/#the-hidden-finesse
                    other.actor == connection.actor
                        && other.kind == HGroupConnectionKind::Prompt
                        && other
                            .cards
                            .first()
                            .and_then(|card| historical.identity(*card))
                            .is_some_and(|identity| identity != other.expected)
                }) {
                    Some(HGroupMoveKind::HiddenFinesse)
                } else {
                    None
                };
                if let Some(exact) = exact {
                    push_signal(
                        &mut self.signals,
                        entry,
                        giver,
                        Some(connection.actor),
                        exact,
                        connection.cards.clone(),
                        Some(connection.expected),
                    );
                }
            }
        }
        // A Play interpretation is an executable promise only
        // when the focus can play now or the shared connection
        // graph contains the Prompt/Finesse path that makes it
        // playable later. Merely finding a delayed identity
        // mask is not enough; treating it as a persistent play
        // manufactured phantom obligations from otherwise
        // unresolved clues.
        if (!play_identities.is_empty() && direct_play == play_identities)
            || !new_connections.is_empty()
        {
            if new_connections.is_empty() {
                self.cards
                    .already_playing
                    .insert_from(EffectSource::Event(entry.turn), focus);
            } else {
                for connection in &new_connections {
                    self.cards
                        .already_playing
                        .insert_from(EffectSource::Promise(connection.promise), focus);
                }
            }
        }
    }

    /// Phase 2 of a clue: add the focus identities that need a longer
    /// connection than the one-connector snapshot proves.
    ///
    /// Returns the widened Play identities and the shorter readings the
    /// receiver can rule out because they see every blind connector.
    #[allow(clippy::too_many_lines)]
    fn longer_connection_readings(
        &self,
        connection_context: &ConnectionPlanningContext<'_>,
        historical: &HistoricalView<'_>,
        focus_was_chop: bool,
        focus_identities: IdentitySet,
        mut play_identities: IdentitySet,
    ) -> (IdentitySet, IdentitySet) {
        let view = connection_context.view;
        let profile = connection_context.profile;
        let (giver, target, clue) = (
            &connection_context.giver,
            &connection_context.target,
            &connection_context.clue,
        );
        let focus = connection_context.focus;
        let convention_facts_before_clue = connection_context.convention_facts;
        let focus_identity = historical.identity(focus);
        let mut impossible_shorter_readings = IdentitySet::default();

        // The snapshot shortcut handles one missing connector.
        // An Elimination Finesse can also start a longer sequence:
        // prove that sequence with the same planner that will
        // materialize its obligations, not a special clue score.
        // https://hanabi.github.io/level-18/#the-elimination-finesse
        for identity in focus_identities.without(play_identities).iter() {
            let height = self.stack_heights[identity.suit.index()];
            if identity.rank.number() <= height + 2 {
                continue;
            }
            let elimination_claimed = rule_enabled(profile, HGroupRuleId::Elimination)
                && convention_facts_before_clue
                    .identity_claims()
                    .iter()
                    .any(|claim| {
                        claim.source == HGroupMoveKind::Elimination
                            && claim.identity.suit == identity.suit
                            && claim.identity.rank.number() > height
                            && claim.identity.rank.number() < identity.rank.number()
                    });
            // Level 2 Double/Triple Finesses (and Prompt + Finesse) need
            // two or more connectors that the one-connector snapshot
            // cannot account for. Prove them with the same planner.
            // https://hanabi.github.io/level-2/#the-double-finesse--triple-finesse--quadruple-finesse
            // A chop focus keeps its Save/Charm meanings; only an
            // off-chop Play Clue extends to a longer blind sequence.
            if !elimination_claimed
                && (focus_was_chop || !rule_enabled(profile, HGroupRuleId::BasicMoves))
            {
                continue;
            }
            let hypothesis = connection_context.simulate(
                identity,
                &self.pending_connections,
                &self.cards.invisibly_clued,
            );
            let complete = self.connection_complete(connection_context, identity, &hypothesis);
            // Visible connectors must match. The blind reactor,
            // however, learns their own connection from the clue:
            // requiring prior identity knowledge would prevent an
            // Elimination Finesse from ever reaching its owner.
            // Only accept the ordered Finesse slots selected by
            // the shared planner, with literal/count feasibility.
            let evidenced = hypothesis.connection_steps.iter().all(|step| {
                step.cards.last().is_some_and(|card| {
                    historical.identity(*card) == Some(step.expected)
                        || self.facts[card.index()].pins(step.expected)
                        || convention_facts_before_clue.known_identity(*card) == Some(step.expected)
                        || (step.actor == view.observer
                            && *giver != view.observer
                            && step.kind == HGroupConnectionKind::Finesse
                            && step.cards.iter().all(|candidate| {
                                self.facts[candidate.index()].allows(step.expected)
                            })
                            && historical.has_unseen_copy(step.expected, &self.hands))
                }) || (step.actor == view.observer
                    && *giver != view.observer
                    && step.kind == HGroupConnectionKind::Prompt
                    && step
                        .cards
                        .iter()
                        .any(|candidate| self.facts[candidate.index()].allows(step.expected)))
            });
            let uses_elimination = hypothesis.connection_steps.iter().any(|step| {
                rule_enabled(profile, HGroupRuleId::Elimination)
                    && elimination_finesse_card(
                        step.actor,
                        &self.hands[step.actor.index()],
                        focus,
                        step.expected,
                        convention_facts_before_clue,
                        &self.cards.chop_moved,
                        |card| self.facts[card.index()].allows(step.expected),
                    )
                    .is_some_and(|card| step.cards == [card])
            });
            let blind_steps = hypothesis
                .connection_steps
                .iter()
                .filter(|step| step.kind == HGroupConnectionKind::Finesse)
                .count();
            // The receiver cannot see the focus but can see every blind
            // connector of this longer chain on teammates' hands. When
            // every copy of the next-lower identity is also visible, the
            // shorter reading is impossible and this Double Finesse is
            // the receiver's reading (p4v0s1 #19: Alice sees both purple
            // 4s, so her purple card is purple 5, not purple 4). While a
            // lower copy is unseen, the receiver reads the shorter chain
            // and waits for the optional last step instead.
            // https://hanabi.github.io/level-2/#the-double-finesse--triple-finesse--quadruple-finesse
            let shorter = Rank::ALL
                .get(usize::from(identity.rank.number()).saturating_sub(2))
                .map(|rank| Card::new(identity.suit, *rank));
            let receiver_sees_every_blind_connector = focus_identity.is_none()
                && *target == view.observer
                && shorter.is_some_and(|shorter| !historical.has_unseen_copy(shorter, &self.hands))
                && hypothesis.connection_steps.iter().all(|step| {
                    step.actor != view.observer
                        && step
                            .cards
                            .iter()
                            .all(|card| historical.identity(*card) == Some(step.expected))
                });
            // An observer cannot complete a chain that mixes their own
            // hidden blind plays with another player's: they keep only
            // its visible prefix until the plays resolve it. A chain held
            // entirely in the observer's hand (or fully visible) is
            // complete. https://hanabi.github.io/level-5/#the-ambiguous-finesse
            let observer_blind = hypothesis.connection_steps.iter().any(|step| {
                step.actor == view.observer && step.kind == HGroupConnectionKind::Finesse
            });
            let self_contained = !observer_blind
                || hypothesis.connection_steps.iter().all(|step| {
                    step.actor == view.observer || step.kind != HGroupConnectionKind::Finesse
                });
            // Too many blind plays from the very next player instead
            // mean a 5 Color Ejection (two or more on a 5) or a 4 Charm
            // (three or more on a 4). Prompts do not count.
            // https://hanabi.github.io/level-16/#the-5-color-ejection-5ce
            // https://hanabi.github.io/level-23/#the-4-charm
            let reactor = giver.next_player(self.hands.len());
            let reactor_blind_steps = hypothesis
                .connection_steps
                .iter()
                .filter(|step| step.actor == reactor && step.kind == HGroupConnectionKind::Finesse)
                .count();
            let ejects = match identity.rank {
                Rank::Five => matches!(clue, Clue::Suit(_)) && reactor_blind_steps >= 2,
                Rank::Four => reactor_blind_steps >= 3,
                _ => false,
            };
            if complete
                && evidenced
                && (uses_elimination
                    || (!elimination_claimed
                        && (focus_identity == Some(identity)
                            || receiver_sees_every_blind_connector)
                        && blind_steps >= 2
                        && !ejects
                        && self_contained))
            {
                play_identities.insert(identity);
                if receiver_sees_every_blind_connector
                    && focus_identity != Some(identity)
                    && let Some(shorter) = shorter
                {
                    impossible_shorter_readings.insert(shorter);
                }
            }
        }
        (play_identities, impossible_shorter_readings)
    }

    /// Record a clue's literal information without any convention promise.
    fn record_literal_clue(
        &mut self,
        frame: &ReplayEvent<'_>,
        event: ClueEvent<'_>,
        kinds: &[HGroupMoveKind],
    ) {
        let entry = frame.entry;
        let ClueEvent {
            giver,
            target,
            clue,
            touched,
            untouched,
        } = event;
        let previously_gotten = self
            .cards
            .explicitly_clued
            .iter()
            .copied()
            .collect::<Vec<_>>();
        if let Some(focus) = touched.first().copied() {
            self.clues.push(HGroupClueInterpretation {
                turn: entry.turn,
                giver,
                target,
                clue,
                touched: touched.to_vec(),
                stack_heights: self.stack_heights,
                focus,
                focus_was_chop: false,
                kind: HGroupClueKind::Unrecognized,
                focus_identities: IdentitySet::default(),
                play_identities: IdentitySet::default(),
                save_identities: IdentitySet::default(),
                new_non_focus: Vec::new(),
                non_focus_identities: Vec::new(),
                non_focus_trash_identities: Vec::new(),
                previously_gotten,
                hypotheses: Vec::new(),
                unresolved_visible_prefix: Vec::new(),
            });
        }
        for card in touched {
            self.facts[card.index()].add_positive_clue(clue);
            self.cards.explicitly_clued.insert(*card);
        }
        for card in untouched {
            self.facts[card.index()].add_negative_clue(clue);
        }
        self.historical_clue_tokens = self.historical_clue_tokens.saturating_sub(1);
        for kind in kinds {
            push_signal(
                &mut self.signals,
                entry,
                giver,
                Some(target),
                *kind,
                touched.to_vec(),
                None,
            );
        }
    }

    /// A player who ends the Early Game by discarding saw nothing to clue.
    /// When the player directly before them has an unsaved, needed 2 on chop,
    /// that alone proves little: nobody is obliged to save the player who
    /// acts last before their own next turn, so the discarder may simply be
    /// leaving the 2 Save to the others. But when the very next player has a
    /// known playable card, leaving it to them would make them stop to save
    /// and lose tempo, so the discard instead shows the Visible Rule applies:
    /// the discarder sees the other copy of that 2 (user ruling, p4v0s3 #7
    /// forecast, 2026-12-13). Returns that 2 as the reader sees it; `None`
    /// when the reader holds the chop card.
    fn declined_two_save(
        &self,
        frame: &ReplayEvent<'_>,
        discarder: PlayerId,
        gotten: &CardSet,
    ) -> Option<Card> {
        let players = self.hands.len();
        let previous = discarder.previous_player(players).index();
        let next = discarder.next_player(players).index();
        if players < 3 {
            return None;
        }
        let identity = frame
            .historical
            .identity(chop(&self.hands[previous], gotten)?)?;
        if identity.rank != Rank::Two || is_trash_at(self.stack_heights, identity) {
            return None;
        }
        let next_has_known_play = self.hands[next].iter().any(|card| {
            let literal = crate::IdentitySet::from_facts(self.facts[card.index()]);
            let known = literal.single().or_else(|| {
                self.signals
                    .facts()
                    .known_identity_before(*card, frame.entry.turn)
            });
            known.is_some_and(|known| super::is_playable_at(self.stack_heights, known))
        });
        next_has_known_play.then_some(identity)
    }

    /// A Fill-In Clue or Hard Burn from a player in a Double Discard
    /// situation, with a Locked Hand or at 8 clues: it only touches cards
    /// that are already clued or Chop Moved, and the reader can see no
    /// higher-precedence clue the giver could have given instead (a Play
    /// Clue, a Save Clue or a 5 Stall). "Players in stalling situations are
    /// not able to give tricky-looking Finesses, because everyone else will
    /// think that they are just giving a stall clue."
    /// - <https://hanabi.github.io/level-9/#stalling-situations>
    /// - <https://hanabi.github.io/level-9/#double-discard-avoidance-dda>
    fn stalling_situation_stall(
        &self,
        frame: &ReplayEvent<'_>,
        event: ClueEvent<'_>,
    ) -> Option<HGroupMoveKind> {
        let ClueEvent {
            giver,
            clue,
            touched,
            ..
        } = event;
        let gotten = |card: &CardId| {
            self.cards.explicitly_clued.contains(card) || self.cards.chop_moved.contains(card)
        };
        if touched.is_empty() || !touched.iter().all(gotten) {
            return None;
        }
        let gotten_cards = self
            .hands
            .iter()
            .flatten()
            .copied()
            .filter(|card| gotten(card))
            .collect::<CardSet>();
        let history = &frame.view.history[..frame.entry_index];
        let (discarded, _) = self.losses_and_five_clue(history);
        let locked = self.hands[giver.index()].iter().all(gotten);
        let at_eight = self.historical_clue_tokens == MAX_CLUE_TOKENS && frame.entry.turn > 0;
        // The previous player discarded or misplayed a card, and the giver's
        // own chop could be its last copy.
        let double_discard = last_action(history)
            .and_then(|prior| prior.event.lost_identity())
            .is_some_and(|identity| {
                !is_trash_at(self.stack_heights, identity)
                    && discarded[identity.index()] + 1 == identity.rank.copies()
                    && chop(&self.hands[giver.index()], &gotten_cards)
                        .is_some_and(|card| self.facts[card.index()].allows(identity))
            });
        if !(locked || at_eight || double_discard) {
            return None;
        }
        let adds_information = touched.iter().any(|card| {
            let mut after = self.facts[card.index()];
            after.add_positive_clue(clue);
            after.identity_mask() != self.facts[card.index()].identity_mask()
        });
        let better_clue_is_visible = self.hands.iter().enumerate().any(|(player, hand)| {
            if player == giver.index() {
                return false;
            }
            let chop = chop(hand, &gotten_cards);
            hand.iter().any(|card| {
                if gotten(card) {
                    return false;
                }
                let Some(identity) = frame.historical.identity(*card) else {
                    return false;
                };
                let needed = !is_trash_at(self.stack_heights, identity);
                let on_chop = chop == Some(*card);
                is_playable_at(self.stack_heights, identity)
                    || (needed
                        && on_chop
                        && (identity.rank.number() == 2
                            || discarded[identity.index()] + 1 >= identity.rank.copies()))
                    || (needed && identity.rank.number() == 5)
            })
        });
        (!better_clue_is_visible).then_some(if adds_information {
            HGroupMoveKind::FillInClue
        } else {
            HGroupMoveKind::Burn
        })
    }

    /// Phase 1 of a clue: retract superseded promises and decide whether the
    /// clue is a required Fix, repairing the promises it fixes. `None` when
    /// the clue is fully handled here (a fully clued endgame stall).
    #[allow(clippy::too_many_lines)]
    fn settle_fix_before_clue(
        &mut self,
        frame: &mut ReplayEvent<'_>,
        event: ClueEvent<'_>,
    ) -> Option<FixPhase> {
        let view = frame.view;
        let profile = frame.config.profile;
        let entry = frame.entry;
        let historical = &frame.historical;
        let ClueEvent {
            giver,
            target,
            clue,
            touched,
            ..
        } = event;

        let priority_load = if rule_enabled(profile, HGroupRuleId::Priority) {
            super::recognition::retract_loaded_priority(
                entry,
                &self.hands,
                &mut self.cards.forced_playable,
                &mut self.signals,
            )
        } else {
            IdentitySet::default()
        };

        if rule_enabled(profile, HGroupRuleId::Stalling)
            && self.required_fixes.iter().next().is_none()
            && super::primary::fully_clued_endgame(
                self.stack_heights,
                self.historical_deck_size,
                self.hands.len(),
                self.hands.iter().flatten().map(|card| {
                    let identities = self.identity_domain(historical, *card);
                    let identities = if historical.identity(*card).is_none() {
                        identities
                            .iter()
                            .filter(|identity| historical.has_unseen_copy(*identity, &self.hands))
                            .collect::<IdentitySet>()
                    } else {
                        identities
                    };
                    let identities = if self.cards.explicitly_clued.contains(card)
                        && historical.identity(*card).is_none()
                        && identities.len() != 1
                        // Refining an entirely played domain cannot cover
                        // any missing rank in fully_clued_endgame. Avoid
                        // recursively rebuilding owner knowledge for it.
                        && identities.iter().any(|identity| {
                            !is_trash_at(self.stack_heights, identity)
                        }) {
                        subjective_action_context_before(
                            SubjectiveReplayRequest {
                                source: view,
                                profile,
                                observer: view.observer,
                                history: &view.history[..frame.entry_index],
                                hands: &self.hands,
                                facts: &self.facts,
                                deck_size: self.historical_deck_size,
                            },
                            *card,
                        )
                        .and_then(|context| context.known_identity)
                        .map_or(identities, IdentitySet::singleton)
                    } else {
                        identities
                    };
                    (self.cards.explicitly_clued.contains(card), identities)
                }),
            )
        {
            // Preserve literal information, but do not manufacture a new
            // convention promise after the team's remaining plays are clued.
            self.record_literal_clue(frame, event, &[HGroupMoveKind::Burn]);
            return None;
        }

        if let Some(stall) = (rule_enabled(profile, HGroupRuleId::Stalling)
            && self.required_fixes.iter().next().is_none())
        .then(|| self.stalling_situation_stall(frame, event))
        .flatten()
        {
            // A player in a stalling situation with no better clue to give
            // is stalling. The
            // clue adds its literal information only; it is not a Play Clue
            // and starts no Prompt or Finesse.
            // https://hanabi.github.io/level-9/#the-fill-in-clue
            self.record_literal_clue(frame, event, &[stall, HGroupMoveKind::Stall]);
            return None;
        }

        for card in touched {
            self.declined_direct_plays.remove(card);
            self.declined_direct_play_turns
                .retain(|(declined, _)| declined != card);
        }
        let promised_card_fix = self.pending_connections.active().any(|connection| {
            connection.actor == target
                && !clue.matches(connection.expected)
                && connection
                    .cards
                    .first()
                    .is_some_and(|card| touched.contains(card))
        });
        let signaled_card_fix = touched.iter().any(|card| {
            !self.signals.facts().fixed_cards().contains(card)
                && self
                    .signals
                    .facts()
                    .identity_claims()
                    .iter()
                    .rev()
                    .any(|claim| {
                        // Historical claims are explanations, not live promises.
                        // An unrelated new layer can include the same physical
                        // card without reviving a cancelled older identity.
                        let live = self.pending_connections.active().any(|connection| {
                            connection.actor == target
                                && connection.cards.first() == Some(card)
                                && connection.expected == claim.identity
                        }) || self.cards.invisibly_clued.sources(*card).iter().any(
                            |source| {
                                matches!(source,
                            EffectSource::Event(turn) | EffectSource::Rule { turn, .. }
                                if *turn == claim.turn)
                            },
                        );
                        live && claim.turn < entry.turn
                            && claim.target == Some(target)
                            && claim.cards.first() == Some(card)
                            && !clue.matches(claim.identity)
                            && matches!(
                                claim.source,
                                HGroupMoveKind::Finesse
                                    | HGroupMoveKind::ReverseFinesse
                                    | HGroupMoveKind::SelfFinesse
                                    | HGroupMoveKind::LayeredFinesse
                                    | HGroupMoveKind::ClandestineFinesse
                                    | HGroupMoveKind::QueuedFinesse
                                    | HGroupMoveKind::AmbiguousFinesse
                            )
                    })
        });
        let pre_clue_active_invisible = self.active_invisible();
        let pre_clue_gotten = self.cards.protected_with(&pre_clue_active_invisible);
        let hypothetical_connection_fix = self.clues.iter().rev().any(|prior| {
            if !self.pending_connections.actor_had_pending_before(
                prior.target,
                prior.turn,
                prior.focus,
            ) {
                return false;
            }
            prior.play_identities.iter().any(|identity| {
                let first_connector = Card::new(
                    identity.suit,
                    Rank::from_number(prior.stack_heights[identity.suit.index()] + 1)
                        .expect("a played identity's stack is below 5"),
                );
                if matches!(prior.clue, Clue::Rank(_))
                    && !self
                        .pending_connections
                        .identity_was_demonstrated_after(first_connector, prior.turn)
                {
                    // A rank clue's delayed branch is not established
                    // merely by being structurally possible. A later
                    // clue fixes that branch only after its first
                    // connector publicly demonstrates it. Loaded color
                    // clues retain the immediate lie-component Fix
                    // exception.
                    return false;
                }
                loaded_connection_plan(
                    view,
                    Some(&self.hands),
                    Some(&self.facts),
                    Some(&HistoricalView::new(view, prior.turn)),
                    prior.giver,
                    prior.target,
                    prior.focus,
                    identity,
                    &pre_clue_gotten,
                    &self.cards.already_playing,
                    &self.pending_connections,
                    self.stack_heights,
                )
                .flatten()
                .is_some_and(|required| required.is_fixed_by(giver, target, clue, touched))
            })
        });
        let out_of_order_repairs = if rule_enabled(profile, HGroupRuleId::OutOfOrderPlay) {
            self.out_of_order_repairs(view, entry, giver, target, clue, touched)
        } else {
            Vec::new()
        };
        let is_required_fix = self.observed_hidden_prefix_fix(frame, event)
            || !out_of_order_repairs.is_empty()
            || promised_card_fix
            || signaled_card_fix
            || hypothetical_connection_fix
            || self.required_fixes.iter().any(|obligation| {
                let required = obligation.required;
                required.is_fixed_by(giver, target, clue, touched)
                    && !was_clued_before_with(view, entry.turn, required.focus, clue)
            });
        frame.outcome.declined_with_clue = Some(giver);
        frame.outcome.required_clue_deferral = is_required_fix;
        if is_required_fix {
            // https://hanabi.github.io/level-3/#the-fix-clue
            // Promise repair is decided and applied here, before the
            // per-level recognizers run. Journal the same transition
            // at its canonical mutation point so current facts do not
            // mistake the physical clue for a Play/Tempo promise.
            push_signal(
                &mut self.signals,
                entry,
                giver,
                Some(target),
                HGroupMoveKind::FixClue,
                touched.to_vec(),
                None,
            );
            let fixed_cards = touched.iter().copied().collect::<CardSet>();
            let mut occupied = self.cards.protected();
            occupied.extend(
                self.pending_connections
                    .iter()
                    .flat_map(|connection| connection.cards.iter().copied()),
            );
            self.pending_connections.repair_actor(
                entry.turn,
                target,
                |card| fixed_cards.contains(&card),
                |_| {
                    let next = self.hands[target.index()]
                        .iter()
                        .rev()
                        .copied()
                        .find(|card| !fixed_cards.contains(card) && !occupied.contains(card));
                    if let Some(next) = next {
                        occupied.insert(next);
                        self.cards.invisibly_clued.insert(next);
                    }
                    next
                },
            );
            for fixed in fixed_cards {
                self.cards.invisibly_clued.remove(&fixed);
            }
        }
        Some(FixPhase {
            priority_load,
            is_required_fix,
            out_of_order_repairs,
        })
    }

    /// A reactor who fills the delayed focus instead of playing tells the
    /// recipient to use their own touched connector (the OOO Corollary).
    /// <https://hanabi.github.io/level-20/#the-out-of-order-corollary>
    fn out_of_order_repairs(
        &self,
        view: &PlayerView,
        entry: &ObservedHistoryEntry,
        giver: PlayerId,
        target: PlayerId,
        clue: Clue,
        touched: &[CardId],
    ) -> Vec<ConnectionObligation> {
        self.pending_connections
            .active()
            .filter_map(|connection| {
                if connection.actor != giver
                    || !touched.contains(&connection.focus)
                    || connection.kind != HGroupConnectionKind::Finesse
                    || !clue.matches(connection.focus_identity)
                    || was_clued_before_with(view, entry.turn, connection.focus, clue)
                {
                    return None;
                }
                let prior = self.clues.iter().rev().find(|prior| {
                    prior.focus == connection.focus
                        && prior.target == target
                        && prior.clue == Clue::Suit(connection.expected.suit)
                        && prior.turn < entry.turn
                })?;
                let mut focus_facts = self.facts[connection.focus.index()];
                focus_facts.add_positive_clue(clue);
                if !focus_facts.pins(connection.focus_identity) {
                    return None;
                }
                // Public response supplies the convention evidence; no hidden
                // face is consulted. A visible nonmatching connector cannot be
                // skipped to manufacture a successful Prompt.
                let card = self.hands[target.index()]
                    .iter()
                    .rev()
                    .copied()
                    .find(|card| {
                        prior.new_non_focus.contains(card)
                            && self.facts[card.index()].allows(connection.expected)
                    })?;
                if super::sight_of(view, card)
                    .is_seen_as(|identity| identity != connection.expected)
                {
                    return None;
                }
                Some(ConnectionObligation {
                    promise: PromiseId::UNASSIGNED,
                    actor: target,
                    cards: vec![card],
                    kind: HGroupConnectionKind::Prompt,
                    ..connection.clone()
                })
            })
            .collect()
    }

    /// Commits the connection graph of a Play clue once later public
    /// evidence leaves only one of its original hypotheses.
    ///
    /// A recipient who cannot see their own focus records one hypothesis per
    /// possible identity. Later blind plays, negative clue information and
    /// completed stacks remove hypotheses, so the remaining delayed meaning
    /// is as binding as if it had been unique when the clue was given. Its
    /// unplayed connectors (including finessed cards the recipient can see
    /// in a teammate's hand) are then reserved for this clue, like every
    /// other observer already reserved them.
    ///
    /// User ruling, p4v0s415 #12: Bob's #7 red clue to Donald could be red 1
    /// to red 4 for Donald. Alice's red 1 and Cathy's red 2 played, and Bob's
    /// #11 3 clue gave the red card negative 3, so it is red 4 and Cathy's
    /// red 3 is finessed for it.
    ///
    /// Sources:
    /// - <https://hanabi.github.io/level-2/#the-finesse>
    /// - <https://hanabi.github.io/level-5/#the-layered-finesse>
    fn commit_settled_clue_hypotheses(&mut self, view: &PlayerView, turn: u32) {
        for clue in &self.clues {
            let focus = clue.focus;
            if clue.kind != HGroupClueKind::Play
                || clue.hypotheses.len() < 2
                || !self.hands.iter().any(|hand| hand.contains(&focus))
                || self
                    .pending_connections
                    .transitions()
                    .iter()
                    .any(|transition| transition.focus == focus)
            {
                continue;
            }
            let stacks = self.stack_heights;
            let unplayed = |identity: Card| !is_trash_at(stacks, identity);
            // Only public facts eliminate a hypothesis: negative clue
            // information, or its identity already being played (Good
            // Touch). A connector card leaving its hand is not proof,
            // because a Finesse Position moves with the hand.
            let mut live = clue.hypotheses.iter().filter(|hypothesis| {
                self.facts[focus.index()].allows(hypothesis.focus_identity)
                    && unplayed(hypothesis.focus_identity)
            });
            let (Some(settled), None) = (live.next(), live.next()) else {
                continue;
            };
            let settled = settled.clone();
            // Commit only connectors the observer can see. A hidden step's
            // clue-time card is a positional guess that later draws,
            // plays and discards may have invalidated.
            let Some(remaining) = settled
                .connection_steps
                .iter()
                .enumerate()
                .filter(|(_, step)| unplayed(step.expected))
                .map(|(step_index, step)| {
                    let hand = &self.hands[step.actor.index()];
                    let card = step.cards.iter().chain(hand).copied().find(|card| {
                        hand.contains(card) && view.identity(*card) == Some(step.expected)
                    })?;
                    Some((step_index, step, card))
                })
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            if remaining.is_empty() {
                continue;
            }
            for (step_index, step, card) in remaining {
                let cards = vec![card];
                let promise = self.pending_connections.start(
                    turn,
                    ConnectionObligation {
                        promise: PromiseId::UNASSIGNED,
                        actor: step.actor,
                        cards: cards.clone(),
                        expected: step.expected,
                        focus_identity: settled.focus_identity,
                        kind: step.kind,
                        focus,
                        step: u8::try_from(step_index).unwrap_or(u8::MAX),
                    },
                );
                if promise == PromiseId::UNASSIGNED {
                    continue;
                }
                if step.kind == HGroupConnectionKind::Finesse {
                    self.cards
                        .invisibly_clued
                        .extend_from(EffectSource::Promise(promise), cards);
                }
                self.cards
                    .already_playing
                    .insert_from(EffectSource::Promise(promise), focus);
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn reduce_play(&mut self, frame: &ReplayEvent<'_>, event: PlayEvent) {
        let view = frame.view;
        let profile = frame.config.profile;
        let entry = frame.entry;
        let PlayEvent {
            player,
            card,
            identity,
            successful,
        } = &event;

        if rule_enabled(profile, HGroupRuleId::SpecialFinesses)
            && let Some(proof) = public_layers::demonstrated_hidden_layer(
                view,
                entry,
                &self.hands,
                &self.clues,
                &self.facts,
                &self.cards.explicitly_clued,
                &self.cards.forced_playable,
                &self.pending_connections,
                self.stack_heights,
            )
        {
            let clue = &mut self.clues[proof.clue_index];
            self.pending_connections.cancel_where(
                entry.turn,
                ConnectionTransitionReason::Superseded,
                |connection| connection.focus == clue.focus,
            );
            for old in clue
                .focus_identities
                .iter()
                .filter(|identity| *identity != proof.focus_identity)
            {
                push_signal(
                    &mut self.signals,
                    entry,
                    clue.giver,
                    Some(clue.target),
                    HGroupMoveKind::Retraction,
                    vec![clue.focus],
                    Some(old),
                );
            }
            clue.kind = HGroupClueKind::Play;
            clue.focus_identities = IdentitySet::singleton(proof.focus_identity);
            clue.play_identities = clue.focus_identities;
            clue.hypotheses = vec![ClueInterpretationHypothesis {
                focus_identity: proof.focus_identity,
                connection_steps: vec![ClueConnectionStep {
                    actor: proof.actor,
                    cards: proof.cards.clone(),
                    expected: proof.expected,
                    kind: HGroupConnectionKind::Finesse,
                }],
                required_fix: None,
                loaded: false,
            }];
            let promise = self.pending_connections.start(
                clue.turn,
                ConnectionObligation {
                    promise: PromiseId::UNASSIGNED,
                    actor: proof.actor,
                    cards: proof.cards.clone(),
                    expected: proof.expected,
                    focus_identity: proof.focus_identity,
                    kind: HGroupConnectionKind::Finesse,
                    focus: clue.focus,
                    step: 0,
                },
            );
            self.cards.invisibly_clued.extend_from(
                EffectSource::Promise(promise),
                proof
                    .cards
                    .iter()
                    .copied()
                    .filter(|candidate| candidate != card),
            );
            push_signal(
                &mut self.signals,
                entry,
                clue.giver,
                Some(clue.target),
                HGroupMoveKind::Context,
                vec![clue.focus],
                Some(proof.focus_identity),
            );
            push_signal(
                &mut self.signals,
                entry,
                clue.giver,
                Some(proof.actor),
                HGroupMoveKind::LayeredFinesse,
                proof.cards,
                Some(proof.expected),
            );
        }
        // A successful off-suit blind play can demonstrate that a
        // visible, later Finesse connector was only one branch of an
        // Ambiguous Layered Finesse. The player immediately after the
        // blind play must then test their own Finesse Position before
        // the visible connector acts. This refinement is necessarily
        // observer-relative: everyone else can see that hidden card
        // and scheduled it from the original clue, while the possible
        // blind player initially had to trust the later visible copy.
        //
        // Sources:
        // - https://hanabi.github.io/level-5/#the-layered-finesse
        // - https://hanabi.github.io/level-5/#the-ambiguous-finesse
        // A blind play straight after a clue from the player before answers
        // that clue (a Bluff or a Finesse of its own). It demonstrates
        // nothing about an older clue's connector (p4v0s2 #12: Bob's Bluffed
        // purple 4 must not put Cathy's red 3 Finesse on her own hand).
        let answered_clue = self.clues.last().filter(|clue| {
            clue.turn + 1 == entry.turn
                && clue.giver.next_player(self.hands.len()) == *player
                && clue.target != *player
        });
        let demonstrated_layer = (*successful
            && rule_enabled(profile, HGroupRuleId::SpecialFinesses)
            && player.next_player(self.hands.len()) == view.observer
            && !was_clued_before(view, entry.turn, *card)
            && !self
                .pending_connections
                .active_starting_with(*player, *card))
        .then(|| {
            self.pending_connections
                .active()
                .find(|connection| {
                    connection.kind == HGroupConnectionKind::Finesse
                        // Transfers share the scheduling kind, but are not
                        // ambiguous clue connections. An unrelated blind
                        // play cannot add a layer to an exact GD recipient.
                        && !connection.cards.iter().any(|card| {
                            self.signals
                                .facts()
                                .is_exact_transfer(*card, connection.expected)
                        })
                        && connection.actor != *player
                        && connection.actor != view.observer
                        && connection.actor == view.observer.next_player(self.hands.len())
                        && connection.expected != *identity
                        && answered_clue.is_none_or(|clue| clue.focus == connection.focus)
                })
                .cloned()
        })
        .flatten();
        if let Some(prior) = demonstrated_layer {
            let active_invisible = self.active_invisible();
            let mut gotten = self.cards.protected_with(&active_invisible);
            gotten.extend(self.cards.already_playing.iter().copied());
            if let Some(next_card) =
                finesse_position_id(&self.hands[view.observer.index()], &gotten, 0)
            {
                let promise = self.pending_connections.start(
                    entry.turn,
                    ConnectionObligation {
                        promise: PromiseId::UNASSIGNED,
                        actor: view.observer,
                        cards: vec![next_card],
                        expected: prior.expected,
                        focus_identity: prior.focus_identity,
                        kind: HGroupConnectionKind::Finesse,
                        focus: prior.focus,
                        step: prior.step,
                    },
                );
                if promise != PromiseId::UNASSIGNED {
                    self.cards
                        .invisibly_clued
                        .insert_from(EffectSource::Promise(promise), next_card);
                }
            }
        }
        let advance = self.pending_connections.advance_play(
            entry.turn,
            *player,
            *card,
            *identity,
            *successful,
        );
        self.pending_connections
            .prioritize_active_prompts(entry.turn, |connection, candidate| {
                self.cards.explicitly_clued.contains(&candidate)
                    && self.facts[candidate.index()].allows(connection.expected)
            });
        let failed_connections = advance.failed_focuses;
        let released_candidates = advance.released_candidates;
        for focus in failed_connections {
            self.cards.already_playing.remove(&focus);
            self.cards.forced_playable.remove(&focus);
            self.invalidated_focuses.insert(focus);
        }
        for released in released_candidates {
            self.release_invisible(released);
        }
        self.remove_from_hand(*player, *card);
        if *successful {
            self.stack_heights[identity.suit.index()] = identity.rank.number();
            if identity.rank == Rank::Five {
                self.historical_clue_tokens =
                    hanabi_core::refunded_clues(self.historical_clue_tokens);
            }
            let satisfied_elsewhere = self
                .pending_connections
                .iter()
                .filter(|connection| connection.expected == *identity)
                .flat_map(|connection| connection.cards.iter().copied())
                .collect::<CardSet>();
            let disproved_prompts = unique_in_order(
                self.pending_connections
                    .iter()
                    .filter(|connection| {
                        connection.expected == *identity
                            && connection.kind == HGroupConnectionKind::Prompt
                    })
                    .flat_map(|connection| connection.cards.iter().copied()),
            );
            if !disproved_prompts.is_empty() {
                push_signal(
                    &mut self.signals,
                    entry,
                    *player,
                    None,
                    HGroupMoveKind::Retraction,
                    disproved_prompts,
                    Some(*identity),
                );
            }
            self.pending_connections.cancel_where(
                entry.turn,
                ConnectionTransitionReason::IdentitySatisfiedElsewhere,
                |connection| connection.expected == *identity,
            );
            for satisfied in satisfied_elsewhere {
                self.cards.already_playing.remove(&satisfied);
                self.cards.forced_playable.remove(&satisfied);
                self.release_invisible(satisfied);
            }
        } else {
            self.public_removed[identity.index()] += 1;
        }
        self.must_clue.remove(player);
    }

    #[allow(clippy::too_many_lines)]
    fn reduce_discard(&mut self, frame: &mut ReplayEvent<'_>, event: DiscardEvent) {
        let view = frame.view;
        let profile = frame.config.profile;
        let perspective_depth = frame.config.perspective_depth;
        let entry_index = frame.entry_index;
        let entry = frame.entry;
        let action_is_settled = frame.action_is_settled;
        let DiscardEvent {
            player,
            card,
            identity,
        } = &event;

        let physically_clued = was_clued_before(view, entry.turn, *card);
        let needs_actor_projection = physically_clued
            || (perspective_depth.models_other_players() && *player != view.observer);
        let subjective = needs_actor_projection
            .then(|| {
                subjective_action_context_before(
                    SubjectiveReplayRequest {
                        source: view,
                        profile,
                        observer: *player,
                        history: &view.history[..entry_index],
                        hands: &self.hands,
                        facts: &self.facts,
                        deck_size: self.historical_deck_size,
                    },
                    *card,
                )
            })
            .flatten();
        if physically_clued {
            frame.outcome.actor_known_discard_identity =
                subjective.and_then(|context| context.known_identity);
        }
        if action_is_settled && !self.discard_now.contains(card) {
            self.decline_direct_plays(*player, entry.turn, Some(entry.turn));
        }
        // A discard declines every currently actionable blind-play
        // promise in the actor's hand. Keeping those one-turn
        // obligations alive made later clues appear unsafe because
        // the reducer still expected a Bluff/Finesse card that the
        // player had publicly declined several turns earlier.
        // Delayed connection steps are represented by the connection
        // graph rather than `forced_playable`, so clearing this set
        // does not erase a downstream obligation that is not due yet.
        for declined in &self.hands[player.index()] {
            self.cards.forced_playable.remove(declined);
        }
        let active_invisible = self.active_invisible();
        let gotten = self.cards.protected_with(&active_invisible);
        frame.outcome.actor_saw_normal_discard = chop(&self.hands[player.index()], &gotten)
            == Some(*card)
            || (perspective_depth.models_other_players()
                && *player != view.observer
                && subjective.and_then(|context| context.chop) == Some(*card));
        if chop(&self.hands[player.index()], &gotten) == Some(*card) {
            if self.early_game
                && frame.before.clue_tokens > 0
                && let Some(two) = self
                    .declined_two_save(frame, *player, &gotten)
                    .filter(|two| !self.unneeded_two_saves.contains(two))
            {
                self.unneeded_two_saves.push(two);
            }
            self.early_game = false;
        }
        // A clue that touched two copies of its focus still promises the
        // connectors after one copy is discarded: the other copy takes over
        // as the focus (p4v0s2 #41: Cathy's 4 touched both of Alice's green
        // 4s as a Finesse on Bob's green 3, and Alice discards one of them).
        let historical = &frame.historical;
        let surviving_copy = self
            .clues
            .iter()
            .rev()
            .find(|clue| clue.focus == *card)
            .and_then(|clue| {
                self.hands[player.index()].iter().copied().find(|other| {
                    other != card
                        && clue.touched.contains(other)
                        && self.facts[other.index()].allows(*identity)
                        && historical
                            .identity(*other)
                            .is_none_or(|seen| seen == *identity)
                })
            });
        self.pending_connections
            .discard(entry.turn, *player, *card, surviving_copy);
        self.remove_from_hand(*player, *card);
        self.public_removed[identity.index()] += 1;
        self.must_clue.remove(player);
        self.historical_clue_tokens = hanabi_core::refunded_clues(self.historical_clue_tokens);
    }

    /// `actor` acted at `turn` instead of making the direct plays promised in
    /// their hand. `temporary_from_turn` is set for a discard, a one-round
    /// hesitation; a clue declines until a later clue retouches the card.
    fn decline_direct_plays(
        &mut self,
        actor: PlayerId,
        turn: u32,
        temporary_from_turn: Option<u32>,
    ) {
        // Declining does not falsify an already exact, playable identity.
        // Preserve the known play instead of requiring a redundant re-clue.
        let known_playable = self.hands[actor.index()]
            .iter()
            .copied()
            .filter(|card| {
                self.signals
                    .facts()
                    .known_identity_before(*card, turn)
                    .is_some_and(|identity| is_playable_at(self.stack_heights, identity))
            })
            .collect();
        record_declined_direct_plays(
            actor,
            temporary_from_turn,
            &self.hands,
            &self.clues,
            &self.cards.already_playing,
            &self.pending_connections,
            &mut DirectPlayDeclines {
                cards: &mut self.declined_direct_plays,
                turns: &mut self.declined_direct_play_turns,
                known_playable,
            },
        );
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

    /// Takes a played or discarded card out of `player`'s hand and out of
    /// the promises that only a held card can carry.
    fn remove_from_hand(&mut self, player: PlayerId, card: CardId) {
        remove_card(&mut self.hands[player.index()], card);
        // A card that left the hand cannot still require a repair, nor
        // sustain a conditional repair of another card.
        self.required_fixes.remove_card(card);
        self.cards.invisibly_clued.remove(&card);
        self.cards.already_playing.remove(&card);
    }

    /// What `card` may be: its identity when `historical` shows it, else
    /// what its clues allow.
    fn identity_domain(&self, historical: &HistoricalView<'_>, card: CardId) -> IdentitySet {
        historical.identity(card).map_or_else(
            || IdentitySet::from_facts(self.facts[card.index()]),
            IdentitySet::singleton,
        )
    }

    /// Whether every connector between the stack and `identity` is already
    /// queued, accounted for before the clue, or a step of `plan`.
    fn connection_complete(
        &self,
        context: &ConnectionPlanningContext<'_>,
        identity: Card,
        plan: &ClueInterpretationHypothesis,
    ) -> bool {
        identity
            .connectors(self.stack_heights[identity.suit.index()])
            .all(|expected| {
                self.pending_connections.identity_is_queued(expected)
                    || interpretation::snapshot_accounted(
                        expected,
                        context.focus,
                        context.view,
                        &self.hands,
                        &self.facts,
                        context.promptable_before.0,
                    )
                    || plan
                        .connection_steps
                        .iter()
                        .any(|step| step.expected == expected)
            })
    }

    fn reduce_draw(&mut self, player: PlayerId, card: CardId) {
        self.hands[player.index()].push(card);
        self.historical_deck_size = self.historical_deck_size.saturating_sub(1);
    }
}

/// Level 2: a receiver who cannot see the focus but sees the next connector
/// on the last blind actor's Finesse Position keeps the Double Finesse open
/// ("she sees that when the clue happened, there was a red 2 next to the
/// red 1. Thus, Cathy discards, giving Bob a chance to blind-play the red
/// 2"). Returns that optional last step.
/// <https://hanabi.github.io/level-2/#the-double-finesse--triple-finesse--quadruple-finesse>
#[allow(clippy::too_many_arguments)]
fn double_finesse_extension(
    reading: Card,
    clue: Clue,
    focus: CardId,
    chain: &[ConnectionObligation],
    hands: &[Vec<CardId>],
    gotten: &CardSet,
    already_playing: &CardSet,
    historical: &HistoricalView<'_>,
    focus_facts: hanabi_core::ClueFacts,
) -> Option<ConnectionObligation> {
    let last_blind = chain
        .iter()
        .filter(|step| step.focus == focus && step.kind == HGroupConnectionKind::Finesse)
        .max_by_key(|step| step.step)?;
    let extended = reading.successor()?;
    if !clue.matches(extended) || !focus_facts.allows(extended) {
        return None;
    }
    let mut excluded = gotten.clone();
    excluded.extend(already_playing.iter().copied());
    for step in chain {
        excluded.extend(step.cards.iter().copied());
    }
    let next = finesse_position_id(&hands[last_blind.actor.index()], &excluded, 0)?;
    (historical.identity(next) == Some(reading)).then(|| ConnectionObligation {
        promise: PromiseId::UNASSIGNED,
        actor: last_blind.actor,
        cards: vec![next],
        expected: reading,
        focus_identity: extended,
        kind: HGroupConnectionKind::Finesse,
        focus,
        step: chain
            .iter()
            .filter(|step| step.focus == focus)
            .map(|step| step.step)
            .max()
            .unwrap_or(0)
            + 1,
    })
}

/// The receiver's optional Double Finesse step was blind-played: the focus is
/// the higher identity, not the fallback.
fn frame_reread_double_finesse(
    signals: &mut ConventionJournal,
    clues: &mut [HGroupClueInterpretation],
    entry: &ObservedHistoryEntry,
    extension: super::connection::DoubleFinesseExtension,
) {
    let Some(clue) = clues
        .iter_mut()
        .rev()
        .find(|clue| clue.focus == extension.focus)
    else {
        return;
    };
    push_signal(
        signals,
        entry,
        clue.giver,
        Some(clue.target),
        HGroupMoveKind::Retraction,
        vec![extension.focus],
        Some(extension.fallback),
    );
    push_signal(
        signals,
        entry,
        clue.giver,
        Some(clue.target),
        HGroupMoveKind::PlayClue,
        vec![extension.focus],
        Some(extension.extended),
    );
    clue.focus_identities = IdentitySet::singleton(extension.extended);
    clue.play_identities = clue.focus_identities;
    let extended = clue
        .hypotheses
        .iter()
        .find(|hypothesis| hypothesis.focus_identity == extension.extended)
        .cloned()
        .or_else(|| {
            let mut longer = clue
                .hypotheses
                .iter()
                .find(|hypothesis| hypothesis.focus_identity == extension.fallback)?
                .clone();
            longer.focus_identity = extension.extended;
            longer.connection_steps.push(ClueConnectionStep {
                actor: extension.actor,
                cards: vec![extension.card],
                expected: extension.fallback,
                kind: HGroupConnectionKind::Finesse,
            });
            Some(longer)
        });
    clue.hypotheses = extended.into_iter().collect();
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

/// Checks for bounded lookahead and prefix reuse on the expert replays.
#[cfg(test)]
mod prefix_reuse {
    use super::*;

    fn fixtures() -> Vec<(&'static str, hanabi_protocol::HanabiLiveReplay)> {
        ["p4v0s1", "p4v0s2", "p4v0s3", "p4v0s9", "p4v0s415"]
            .into_iter()
            .map(|name| {
                let path = format!(
                    "{}/../hanabi-protocol/tests/fixtures/game-{name}.json",
                    env!("CARGO_MANIFEST_DIR")
                );
                let replay = hanabi_protocol::HanabiLiveReplay::from_json(
                    &std::fs::read_to_string(path).unwrap(),
                )
                .unwrap();
                (name, replay)
            })
            .collect()
    }

    /// A truncated view must be the view the observer actually had then (plus
    /// their own cards' identities revealed later), and truncating twice must
    /// equal truncating once. Then the state after a
    /// prefix depends only on the view truncated at its horizon.
    #[test]
    fn truncated_views_are_the_observers_past_views() {
        for (name, replay) in fixtures() {
            let turn = u32::try_from(replay.actions.len()).unwrap();
            let state = replay.state_at_turn(turn).unwrap();
            for observer in 0..4 {
                let view = state.view_for(PlayerId::new(observer)).unwrap();
                for past in 1..turn {
                    let mut actual = replay
                        .state_at_turn(past)
                        .unwrap()
                        .view_for(PlayerId::new(observer))
                        .unwrap();
                    for card in &mut actual.hands[usize::from(observer)] {
                        card.identity = card.identity.or_else(|| view.identity(card.id));
                    }
                    let truncated = known_before_turn(&view, past);
                    assert_eq!(truncated, actual, "{name} observer {observer} turn {past}");
                    for earlier in 1..past {
                        assert_eq!(
                            known_before_turn(&truncated, earlier),
                            known_before_turn(&view, earlier),
                            "{name} observer {observer} turns {earlier} within {past}"
                        );
                    }
                }
            }
        }
    }

    /// Resuming from checkpoints must give the same states as reducing every
    /// view from the start, for every observer at every expert replay
    /// position (views at later positions resume from earlier ones).
    #[test]
    fn checkpoints_match_reducing_from_the_start() {
        use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
        let hash = |state: &HGroupState| {
            BuildHasherDefault::<DefaultHasher>::default().hash_one(format!("{state:?}"))
        };
        for (name, replay) in fixtures() {
            let views = (1..=u32::try_from(replay.actions.len()).unwrap())
                .flat_map(|turn| {
                    let state = replay.state_at_turn(turn).unwrap();
                    (0..4).map(move |observer| state.view_for(PlayerId::new(observer)).unwrap())
                })
                .collect::<Vec<_>>();
            let reduce_all = || {
                let _memo = super::super::begin_analysis_replay_memo();
                views
                    .iter()
                    .flat_map(|view| {
                        let deductions = LogicalDeductions::new(view.clone()).unwrap();
                        [
                            PerspectiveDepth::ObserverOnly,
                            PerspectiveDepth::NestedRecipients,
                        ]
                        .map(|depth| {
                            hash(&replay_h_group_inner_uncached(
                                &deductions,
                                HGroupProfile::Max,
                                depth,
                                false,
                            ))
                        })
                    })
                    .collect::<Vec<_>>()
            };
            let resumed = reduce_all();
            let previous = DISABLE_CHECKPOINTS.replace(true);
            let from_start = reduce_all();
            DISABLE_CHECKPOINTS.set(previous);
            let differing = resumed
                .iter()
                .zip(&from_start)
                .filter(|(a, b)| a != b)
                .count();
            assert_eq!(differing, 0, "{name}: {differing} states differ");
        }
    }
}
