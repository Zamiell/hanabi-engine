use hanabi_core::{Rank, Suit};

use super::*;

fn obligation(cards: Vec<CardId>) -> ConnectionObligation {
    ConnectionObligation {
        promise: PromiseId::UNASSIGNED,
        actor: PlayerId::new(1),
        cards,
        expected: Card::new(Suit::Red, Rank::Two),
        focus_identity: Card::new(Suit::Red, Rank::Three),
        kind: HGroupConnectionKind::Prompt,
        focus: CardId::new(9),
        step: 0,
    }
}

/// Level 2 Double Finesse: the receiver's optional last step resolves
/// only on its actor's turn once it is due. Blind-playing its card
/// re-reads the focus; any other action declines it.
/// <https://hanabi.github.io/level-2/#the-double-finesse--triple-finesse--quadruple-finesse>
#[test]
fn a_double_finesse_extension_resolves_on_its_actors_due_turn() {
    let red = |rank| Card::new(Suit::Red, rank);
    let start = |manager: &mut ConnectionManager| {
        let mut first = obligation(vec![CardId::new(5)]);
        first.kind = HGroupConnectionKind::Finesse;
        first.focus_identity = red(Rank::Two);
        first.expected = red(Rank::One);
        manager.start(3, first);
        let mut extension = obligation(vec![CardId::new(6)]);
        extension.kind = HGroupConnectionKind::Finesse;
        extension.expected = red(Rank::Two);
        extension.step = 1;
        manager.start_double_finesse_extension(3, extension, red(Rank::Two));
    };
    let mut manager = ConnectionManager::default();
    start(&mut manager);
    // Before the first blind play the extension is not due yet.
    assert_eq!(
        manager
            .resolve_double_finesse_extensions(4, PlayerId::new(1), Some(CardId::new(5)))
            .demonstrated,
        vec![]
    );
    manager.advance_play(4, PlayerId::new(1), CardId::new(5), red(Rank::One), true);
    let demonstrated = manager
        .resolve_double_finesse_extensions(8, PlayerId::new(1), Some(CardId::new(6)))
        .demonstrated;
    assert_eq!(demonstrated.len(), 1);
    assert_eq!(demonstrated[0].extended, red(Rank::Three));
    assert_eq!(demonstrated[0].fallback, red(Rank::Two));

    let mut manager = ConnectionManager::default();
    start(&mut manager);
    manager.advance_play(4, PlayerId::new(1), CardId::new(5), red(Rank::One), true);
    // Another player's turn is not the actor's chance.
    assert_eq!(
        manager
            .resolve_double_finesse_extensions(5, PlayerId::new(2), None)
            .released,
        vec![]
    );
    assert!(
        manager
            .iter()
            .any(|connection| connection.cards == [CardId::new(6)])
    );
    // The actor acts otherwise: the optional step is dropped.
    assert_eq!(
        manager
            .resolve_double_finesse_extensions(8, PlayerId::new(1), None)
            .released,
        vec![CardId::new(6)]
    );
    assert!(
        !manager
            .iter()
            .any(|connection| connection.cards == [CardId::new(6)])
    );
}

#[test]
fn deferred_prompt_requires_an_actionable_decline() {
    let mut manager = ConnectionManager::default();
    let mut visible = obligation(vec![CardId::new(5)]);
    visible.kind = HGroupConnectionKind::Finesse;
    let promise = manager.start(3, visible);
    let mut fallback = obligation(vec![CardId::new(7)]);
    fallback.actor = PlayerId::new(2);
    manager.defer_connection(promise, fallback);
    // A turn before the prerequisite plays is not an opportunity.
    manager.resolve_deferred_connections(4, PlayerId::new(1), true, false, [0; 5], [0; 5]);
    assert_eq!(manager.active[0].actor, PlayerId::new(1));
    // Nor is an excused turn, even after the prerequisite plays.
    manager.resolve_deferred_connections(
        8,
        PlayerId::new(1),
        false,
        false,
        [1, 0, 0, 0, 0],
        [1, 0, 0, 0, 0],
    );
    assert_eq!(manager.active[0].actor, PlayerId::new(1));
    manager.resolve_deferred_connections(
        12,
        PlayerId::new(1),
        true,
        false,
        [1, 0, 0, 0, 0],
        [1, 0, 0, 0, 0],
    );
    assert_eq!(manager.active.len(), 1);
    assert_eq!(manager.active[0].actor, PlayerId::new(2));
    assert_eq!(manager.active[0].kind, HGroupConnectionKind::Prompt);
}

#[test]
fn demonstrated_visible_finesse_drops_the_possible_prompt() {
    let mut manager = ConnectionManager::default();
    let promise = manager.start(3, obligation(vec![CardId::new(5)]));
    let mut fallback = obligation(vec![CardId::new(7)]);
    fallback.actor = PlayerId::new(2);
    manager.defer_connection(promise, fallback);
    manager.advance_play(
        4,
        PlayerId::new(1),
        CardId::new(5),
        Card::new(Suit::Red, Rank::Two),
        true,
    );
    manager.resolve_deferred_connections(
        4,
        PlayerId::new(1),
        false,
        false,
        [1, 0, 0, 0, 0],
        [2, 0, 0, 0, 0],
    );
    assert_eq!(manager.deferred_connections, []);
    assert_eq!(manager.active, []);
}

#[test]
fn successful_connection_releases_alternatives_and_records_completion() {
    let mut manager = ConnectionManager::default();
    manager.start(3, obligation(vec![CardId::new(5), CardId::new(7)]));
    let result = manager.advance_play(
        4,
        PlayerId::new(1),
        CardId::new(5),
        Card::new(Suit::Red, Rank::Two),
        true,
    );
    assert_eq!(result.released_candidates, [CardId::new(7)]);
    assert!(manager.is_empty());
    assert_eq!(
        manager.transitions().last().map(|transition| transition.to),
        Some(ConnectionStatus::Satisfied)
    );
}

#[test]
fn a_new_interpretation_supersedes_the_same_connection_step() {
    let mut manager = ConnectionManager::default();
    let original = obligation(vec![CardId::new(5), CardId::new(7)]);
    manager.start(3, original.clone());
    let replacement = ConnectionObligation {
        cards: vec![CardId::new(8)],
        expected: Card::new(Suit::Blue, Rank::One),
        ..original
    };

    manager.start(3, replacement.clone());

    assert_eq!(manager.len(), 1);
    let active = manager.iter().next().expect("replacement remains active");
    assert_eq!(active.cards, replacement.cards);
    assert_eq!(active.expected, replacement.expected);
    assert_ne!(active.promise, PromiseId::UNASSIGNED);
    assert_eq!(
        manager
            .provenance(active.promise)
            .map(|origin| origin.created_turn),
        Some(3)
    );
    assert!(manager.validate().is_ok());
    assert!(manager.transitions().iter().any(|transition| {
        transition.reason == ConnectionTransitionReason::Superseded
            && transition.to == ConnectionStatus::Cancelled
    }));
}

#[test]
fn a_successful_layer_records_demonstration_without_completing_the_promise() {
    let mut manager = ConnectionManager::default();
    let focus = CardId::new(9);
    manager.start(3, obligation(vec![CardId::new(5), CardId::new(7)]));

    manager.advance_play(
        4,
        PlayerId::new(1),
        CardId::new(5),
        Card::new(Suit::Blue, Rank::One),
        true,
    );

    assert_eq!(manager.len(), 1);
    assert_eq!(
        manager.iter().next().expect("connection remains").cards,
        [CardId::new(7)]
    );
    assert_eq!(
        manager.demonstrated_focus_identity(focus),
        Some(Card::new(Suit::Red, Rank::Three))
    );
    assert!(manager.transitions().iter().any(|transition| {
        transition.reason == ConnectionTransitionReason::PlayedAlternative
            && transition.from == ConnectionStatus::Pending
            && transition.to == ConnectionStatus::Pending
    }));
}

#[test]
fn clue_matching_distinguishes_due_and_queued_layers() {
    let mut manager = ConnectionManager::default();
    let first = obligation(vec![CardId::new(5)]);
    manager.start(3, first.clone());
    manager.start(
        3,
        ConnectionObligation {
            cards: vec![CardId::new(7)],
            step: 1,
            ..first
        },
    );

    assert_eq!(
        manager.match_clue(PlayerId::new(1), Clue::Suit(Suit::Red), &[CardId::new(5)]),
        ConnectionClueMatch::ActiveRedundant
    );
    assert_eq!(
        manager.match_clue(PlayerId::new(1), Clue::Suit(Suit::Red), &[CardId::new(7)]),
        ConnectionClueMatch::LaterContinuation
    );
    assert_eq!(
        manager.match_clue(PlayerId::new(0), Clue::Suit(Suit::Red), &[CardId::new(5)]),
        ConnectionClueMatch::Unrelated
    );
}

#[test]
fn newly_active_layer_prioritizes_a_prompt_over_a_finesse_candidate() {
    let mut manager = ConnectionManager::default();
    let first = obligation(vec![CardId::new(5)]);
    manager.start(3, first.clone());
    manager.start(
        3,
        ConnectionObligation {
            cards: vec![CardId::new(7), CardId::new(9)],
            step: 1,
            ..first
        },
    );

    manager.advance_play(
        4,
        PlayerId::new(1),
        CardId::new(5),
        Card::new(Suit::Red, Rank::Two),
        true,
    );
    manager.prioritize_active_prompts(4, |_, card| card == CardId::new(9));
    let later = manager
        .iter()
        .find(|connection| connection.step == 1)
        .expect("later layer remains queued");
    assert_eq!(later.cards, [CardId::new(9), CardId::new(7)]);
    assert!(manager.is_active(later));
    assert!(manager.transitions().iter().any(|transition| {
        transition.promise == later.promise
            && transition.reason == ConnectionTransitionReason::PromptPrioritized
    }));
}

#[test]
fn historical_queue_state_survives_later_completion() {
    let mut manager = ConnectionManager::default();
    let red_two = Card::new(Suit::Red, Rank::Two);
    let red_three = Card::new(Suit::Red, Rank::Three);
    manager.start(3, obligation(vec![CardId::new(5)]));
    manager.advance_play(5, PlayerId::new(1), CardId::new(5), red_two, true);

    assert!(manager.identity_was_queued_at(red_two, 4));
    assert!(manager.identity_was_queued_at(red_three, 4));
    assert!(!manager.identity_was_queued_at(red_two, 5));
}
