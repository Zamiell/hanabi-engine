use super::*;
use hanabi_core::{Clue, Rank, Suit};
use hanabi_protocol::HanabiLiveReplay;
use hanabi_search::HGroupSignal;

fn signal(kind: HGroupMoveKind, target: u8, cards: &[usize], identity: Card) -> HGroupSignal {
    HGroupSignal {
        turn: 18,
        actor: PlayerId::new(2),
        target: Some(PlayerId::new(target)),
        kind,
        cards: cards.iter().map(|card| CardId::new(*card)).collect(),
        identity: Some(identity),
    }
}

/// p4v0s1 #19, Cathy's view: an unclued card is blind-played (Donald's
/// red 1 for a Bluff); a clued card is simply played (his 3-clued purple
/// 3); a card a projected clue touches is no longer blind.
#[test]
fn a_play_of_an_unclued_card_reads_as_a_blind_play() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-search/src/h_group/tests/fixtures/game-p4v0s1-before-turn8-revision.json"
    ))
    .unwrap();
    let view = replay
        .state_at_turn(18)
        .unwrap()
        .view_for(PlayerId::new(2))
        .unwrap();
    let mut table = Table::new(&view);
    let players = ["Alice", "Bob", "Cathy", "Donald"].map(str::to_owned);
    let step = |turn, actor, action| PlanStep {
        interpreted_identities: None,
        turn,
        projected: hanabi_search::ProjectedAction {
            actor: PlayerId::new(actor),
            action,
        },
        depends_on: None,
        consequences: hanabi_search::ProjectedConsequences::default(),
    };
    let donald = |turn, card| step(turn, 3, Action::Play(CardId::new(card)));
    assert!(
        table
            .step(&donald(19, 23), &players, None)
            .starts_with("#21: Donald blind-plays red 1 from slot 1.")
    );
    assert!(
        table
            .step(&donald(23, 14), &players, None)
            .starts_with("#25: Donald plays purple 3 from slot 2.")
    );
    let red = Action::Clue {
        target: PlayerId::new(0),
        clue: Clue::Suit(Suit::Red),
    };
    table.step(&step(24, 2, red), &players, None);
    assert!(
        table
            .step(&step(25, 0, Action::Play(CardId::new(21))), &players, None)
            .starts_with("#27: Alice plays red 1 from slot 2.")
    );
}

/// Rendering only: the signals copy the shape the giver's inference
/// records for this clue, so the wording names connections, not focus.
#[test]
fn a_clue_names_its_connection_and_any_open_bluff_reading() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-search/src/h_group/tests/fixtures/game-p4v0s1-before-turn8-revision.json"
    ))
    .unwrap();
    let view = replay
        .state_at_turn(18)
        .unwrap()
        .view_for(PlayerId::new(2))
        .unwrap();
    let table = Table::new(&view);
    let players = ["Alice", "Bob", "Cathy", "Donald"].map(str::to_owned);
    let purple = |rank| Card::new(Suit::Purple, rank);
    let red_one = Card::new(Suit::Red, Rank::One);
    let record = ClueMeaningRecord {
        source_turn: 18,
        duplication: None,
        actions: vec![(
            PlayerId::new(2),
            Action::Clue {
                target: PlayerId::new(1),
                clue: Clue::Suit(Suit::Purple),
            },
        )],
        kind: Some(HGroupMoveKind::PlayClue),
        response: None,
        signals: vec![
            signal(HGroupMoveKind::PlayClue, 1, &[5], purple(Rank::Four)),
            signal(HGroupMoveKind::Finesse, 0, &[24], purple(Rank::Two)),
            signal(HGroupMoveKind::ReverseFinesse, 1, &[5], purple(Rank::Four)),
            signal(HGroupMoveKind::Bluff, 3, &[23, 5], red_one),
            signal(HGroupMoveKind::Context, 1, &[5], purple(Rank::Four)),
        ],
    };
    assert_eq!(
        table.clue_meaning(&record, &players),
        " as a Reverse Finesse on Alice's purple 2 (until ruled out, it could also read as \
         a Bluff on Donald's red 1)"
    );
    // The same connector recorded for two later cards is named once.
    let mut repeated = record.clone();
    let finesse = repeated.signals[1].clone();
    repeated.signals.push(finesse);
    assert_eq!(
        table.clue_meaning(&repeated, &players),
        table.clue_meaning(&record, &players)
    );
    assert_eq!(
        HGroupMoveKind::ReverseFinesse.display_name(),
        "Reverse Finesse"
    );

    // A Bluff names the card its target blind-plays. A reading that needs
    // one of the forecaster's own (unseen) cards is only a hypothesis.
    let bob_slot_one = view.hands[1].last().unwrap().id;
    let cathy_slot_one = view.hands[2].last().unwrap().id;
    let bluff = ClueMeaningRecord {
        source_turn: 18,
        duplication: None,
        actions: vec![(
            PlayerId::new(0),
            Action::Clue {
                target: PlayerId::new(3),
                clue: Clue::Suit(Suit::Purple),
            },
        )],
        kind: Some(HGroupMoveKind::Bluff),
        response: Some((PlayerId::new(1), bob_slot_one)),
        signals: vec![HGroupSignal {
            cards: vec![cathy_slot_one],
            ..signal(HGroupMoveKind::Finesse, 2, &[], purple(Rank::Two))
        }],
    };
    let face = view.hands[1].last().unwrap().identity.unwrap();
    assert_eq!(
        table.clue_meaning(&bluff, &players),
        format!(" as a Bluff on Bob's {face}")
    );
    let duplicated = ClueMeaningRecord {
        duplication: Some((HGroupMoveKind::DuplicitousBlindPlay, face)),
        ..bluff
    };
    assert_eq!(
        table.clue_meaning(&duplicated, &players),
        format!(" as a Bluff on Bob's {face} (a Duplicitous Blind-Play: {face} is already gotten)")
    );
}

/// Rendering only, in the signal shape the engine records for Cathy's
/// red to Donald in the p4v0s1 #20 branch (user ruling: a non-valuable
/// Tempo Clue whose Chop Move spills over to Alice). The admitted generic
/// Play Clue must not hide the Tempo Clue and its Chop Move.
#[test]
fn a_tempo_clue_names_its_spillover_chop_move() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-search/src/h_group/tests/fixtures/game-p4v0s1-before-turn19-blue-five-revision.json"
    ))
    .unwrap();
    let view = replay
        .state_at_turn(18)
        .unwrap()
        .view_for(PlayerId::new(1))
        .unwrap();
    let table = Table::new(&view);
    let players = ["Alice", "Bob", "Cathy", "Donald"].map(str::to_owned);
    let red_three = Card::new(Suit::Red, Rank::Three);
    let unnamed = |kind, target, card| HGroupSignal {
        identity: None,
        ..signal(kind, target, &[card], red_three)
    };
    let record = ClueMeaningRecord {
        source_turn: 18,
        duplication: None,
        actions: vec![(
            PlayerId::new(2),
            Action::Clue {
                target: PlayerId::new(3),
                clue: Clue::Suit(Suit::Red),
            },
        )],
        kind: Some(HGroupMoveKind::PlayClue),
        response: None,
        signals: vec![
            unnamed(HGroupMoveKind::PlayClue, 3, 13),
            unnamed(HGroupMoveKind::TempoClue, 3, 13),
            unnamed(HGroupMoveKind::ChopMove, 0, 1),
            unnamed(HGroupMoveKind::SpilloverChopMove, 0, 1),
        ],
    };
    assert_eq!(
        table.clue_meaning(&record, &players),
        " as a Tempo Clue on Donald's red 3 and a Spillover Chop Move on Alice's yellow 1"
    );
}

/// Rendering only, in the signal shape the engine records for Cathy's
/// 2 to Bob in a p4v0s3 #7 forecast: with 8 clue tokens she saves his
/// purple 2, which is not on chop. The admitted generic Save Clue must
/// not hide that it is an 8 Clue Save (the user asked why an off-chop
/// card was called a Save Clue, 2026-12-13).
#[test]
fn an_eight_clue_save_is_not_labelled_a_plain_save_clue() {
    let replay = HanabiLiveReplay::from_json(include_str!(
        "../../../hanabi-protocol/tests/fixtures/game-p4v0s3.json"
    ))
    .unwrap();
    let view = replay
        .state_at_turn(8)
        .unwrap()
        .view_for(PlayerId::new(2))
        .unwrap();
    let table = Table::new(&view);
    let players = ["Alice", "Bob", "Cathy", "Donald"].map(str::to_owned);
    let purple_two = Card::new(Suit::Purple, Rank::Two);
    let card = view.hands[1]
        .iter()
        .find(|card| card.identity == Some(purple_two))
        .unwrap()
        .id;
    let on_card = |kind| signal(kind, 1, &[card.index()], purple_two);
    let record = ClueMeaningRecord {
        source_turn: 8,
        duplication: None,
        actions: vec![(
            PlayerId::new(2),
            Action::Clue {
                target: PlayerId::new(1),
                clue: Clue::Rank(Rank::Two),
            },
        )],
        kind: Some(HGroupMoveKind::SaveClue),
        response: None,
        signals: vec![
            on_card(HGroupMoveKind::SaveClue),
            on_card(HGroupMoveKind::EightClueSave),
        ],
    };
    assert_eq!(
        table.clue_meaning(&record, &players),
        " as an 8 Clue Save on Bob's purple 2"
    );
}
