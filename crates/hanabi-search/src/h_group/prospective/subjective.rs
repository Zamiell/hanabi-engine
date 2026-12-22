//! One player's own reading of a position, now or before a past action.

use super::{
    Card, CardId, Clue, ClueFacts, GameStatus, HGroupCardInference, HGroupProfile, HGroupState,
    LogicalDeductions, MAX_CLUE_TOKENS, ObservedCard, ObservedEvent, ObservedHistoryEntry,
    PerspectiveDepth, PerspectiveProjector, PlayerId, PlayerView, ProspectiveTransition, Rank,
    chop, convention_card_inferences, replay_h_group_inner,
};

pub(in crate::h_group) fn subjective_convention_cards(
    source: &PlayerView,
    profile: HGroupProfile,
    observer: PlayerId,
) -> Option<Vec<HGroupCardInference>> {
    let (deductions, replay) = projected_h_group_replay(source, profile, observer)?;
    Some(convention_card_inferences(&deductions, &replay))
}

/// Cards that one named player is already convention-bound to play from their
/// own information. Candidate generation uses this projection instead of the
/// clue giver's visible card faces when deciding whether a proposed clue
/// creates a genuinely new Prompt; it caches this projection per player, so
/// only tests call this uncached form.
#[cfg(test)]
pub(in crate::h_group) fn subjective_playable_cards(
    source: &PlayerView,
    profile: HGroupProfile,
    observer: PlayerId,
) -> Option<Vec<CardId>> {
    let (deductions, replay) = projected_h_group_replay(source, profile, observer)?;
    Some(super::infer_h_group_from_replay(&deductions, replay, profile).playable_now)
}

pub(in crate::h_group) fn projected_h_group_replay(
    source: &PlayerView,
    profile: HGroupProfile,
    observer: PlayerId,
) -> Option<(LogicalDeductions, HGroupState)> {
    PerspectiveProjector::new(source, profile).project(observer, PerspectiveDepth::NestedRecipients)
}

pub(in crate::h_group) fn prospective_clue_view(
    source: &PlayerView,
    target: PlayerId,
    clue: Clue,
    touched: &[CardId],
) -> PlayerView {
    ProspectiveTransition::clue(source, target, clue, touched)
}

pub(in crate::h_group) fn prospective_play_view(
    source: &PlayerView,
    player: PlayerId,
    card: CardId,
    identity: Card,
) -> PlayerView {
    ProspectiveTransition::successful_play(source, player, card, identity)
}

/// Inputs for one actor-relative reconstruction immediately before a public
/// action. Bundling them prevents callers from pairing history, hands, clue
/// facts, or deck size from different temporal snapshots.
#[derive(Clone, Copy)]
pub(in crate::h_group) struct SubjectiveReplayRequest<'a> {
    pub(in crate::h_group) source: &'a PlayerView,
    pub(in crate::h_group) profile: HGroupProfile,
    pub(in crate::h_group) observer: PlayerId,
    pub(in crate::h_group) history: &'a [ObservedHistoryEntry],
    pub(in crate::h_group) hands: &'a [Vec<CardId>],
    pub(in crate::h_group) facts: &'a [ClueFacts],
    pub(in crate::h_group) deck_size: usize,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(in crate::h_group) struct SubjectiveActionContext {
    pub(in crate::h_group) chop: Option<CardId>,
    pub(in crate::h_group) known_identity: Option<Card>,
}

/// Reconstructs the actor's chop and exact knowledge in one replay. Special
/// discard rules must consume this result rather than an observing teammate's
/// visible card faces.
pub(in crate::h_group) fn subjective_action_context_before(
    request: SubjectiveReplayRequest<'_>,
    card: CardId,
) -> Option<SubjectiveActionContext> {
    let (deductions, replay) = subjective_h_group_replay_before_action(request)?;
    let gotten = replay.gotten();
    let actor_chop = chop(&replay.hands[request.observer.index()], &gotten);
    let known_identity = convention_card_inferences(&deductions, &replay)
        .into_iter()
        .find(|inference| inference.card == card)
        .and_then(|inference| inference.identities.single());
    Some(SubjectiveActionContext {
        chop: actor_chop,
        known_identity,
    })
}

fn subjective_h_group_replay_before_action(
    request: SubjectiveReplayRequest<'_>,
) -> Option<(LogicalDeductions, HGroupState)> {
    let view = subjective_view_before_action(
        request.source,
        request.observer,
        request.history,
        request.hands,
        request.facts,
        request.deck_size,
    );
    let deductions = LogicalDeductions::new(view).ok()?;
    let replay = replay_h_group_inner(
        &deductions,
        request.profile,
        PerspectiveDepth::ObserverOnly,
        false,
    );
    Some((deductions, replay))
}

/// Reconstructs a past legal observation without importing later actions or
/// the modeled player's hidden faces. The caller may supply a conditional
/// source hand, but that hand is hidden again if it belongs to `observer`.
pub(in crate::h_group) fn subjective_view_before_action(
    source: &PlayerView,
    observer: PlayerId,
    history: &[ObservedHistoryEntry],
    hands: &[Vec<CardId>],
    facts: &[ClueFacts],
    deck_size: usize,
) -> PlayerView {
    let observed_hands = hands
        .iter()
        .enumerate()
        .map(|(player, hand)| {
            hand.iter()
                .map(|card| ObservedCard {
                    id: *card,
                    identity: (player != observer.index())
                        .then(|| source.identity(*card))
                        .flatten(),
                    clues: facts[card.index()],
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let projected_history = history
        .iter()
        .cloned()
        .map(|mut entry| {
            if let ObservedEvent::Drew {
                player,
                card,
                identity,
            } = &mut entry.event
            {
                *identity = (*player != observer)
                    .then(|| source.identity(*card))
                    .flatten();
            }
            entry
        })
        .collect::<Vec<_>>();
    let mut play_stacks: [Vec<(CardId, Card)>; 5] = std::array::from_fn(|_| Vec::new());
    let mut discard_pile = Vec::new();
    let mut clue_tokens = MAX_CLUE_TOKENS;
    let mut strikes = 0;
    for entry in history {
        match entry.event {
            ObservedEvent::Clued { .. } => clue_tokens = clue_tokens.saturating_sub(1),
            ObservedEvent::Played {
                card,
                identity,
                successful: true,
                ..
            } => {
                play_stacks[identity.suit.index()].push((card, identity));
                if identity.rank == Rank::Five {
                    clue_tokens = hanabi_core::refunded_clues(clue_tokens);
                }
            }
            ObservedEvent::Played {
                card,
                identity,
                successful: false,
                ..
            } => {
                discard_pile.push((card, identity));
                strikes += 1;
            }
            ObservedEvent::Discarded { card, identity, .. } => {
                discard_pile.push((card, identity));
                clue_tokens = hanabi_core::refunded_clues(clue_tokens);
            }
            ObservedEvent::Drew { .. } => {}
        }
    }
    PlayerView {
        observer,
        current_player: observer,
        turn: history
            .last()
            .map_or(0, |entry| entry.turn.saturating_add(1)),
        hands: observed_hands,
        deck_size,
        play_stacks,
        discard_pile,
        clue_tokens,
        strikes,
        final_turns_remaining: None,
        status: GameStatus::InProgress,
        history: projected_history,
    }
}
