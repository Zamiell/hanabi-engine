use hanabi_core::Suit;
use hanabi_protocol::HanabiLiveReplay;

use super::*;
use crate::test_fixtures::*;

/// Alice's hypothetical clue to Bob in the opening position of `fixture`, read
/// by `observer`: whether a player after Bob supplies `expected` as a Reverse
/// Finesse, and whether any connection to it exists.
fn opening_clue_to_bob(
    fixture: &HanabiLiveReplay,
    observer: PlayerId,
    expected: Card,
    layered: bool,
) -> (bool, bool) {
    let view = view_at(&position(fixture, 1), observer);
    let hands = view
        .hands
        .iter()
        .map(|hand| hand.iter().map(|card| card.id).collect::<Vec<_>>())
        .collect::<Vec<_>>();
    let cx = SnapshotContext {
        profile: HGroupProfile::Max,
        giver: ALICE,
        target: BOB,
        focus: hands[BOB.index()][0],
        view: &view,
        hands: &hands,
        facts: &[ClueFacts::default(); 50],
        gotten: &CardSet::default(),
        already_playing: &CardSet::default(),
        pending_connections: &ConnectionManager::default(),
        convention_facts: &ConventionFacts::default(),
        chop_moved: &CardSet::default(),
        stack_heights: [0; 5],
        allow_blind_reverse_empathy: false,
    };
    (
        snapshot_direct_reverse_finesse_exists(&cx, expected, BOB, 1, layered),
        snapshot_connection_exists(&cx, expected),
    )
}

#[test]
fn reverse_finesse_stops_at_an_unplayable_card() {
    // "As long as all of the cards leading to the card are playable."
    // https://hanabi.github.io/level-5/#the-layered-finesse
    let one = |suit| Card::new(suit, Rank::One);
    for (name, fixture, suit, ordinary, layered) in [
        // Donald's green 1 is on Finesse Position.
        ("p4v0s2 green 1", p4v0s2(), Suit::Green, true, true),
        // Cathy's red 1 is behind only her playable purple 1.
        ("p4v0s2 red 1", p4v0s2(), Suit::Red, false, true),
        // Cathy's purple 1 is behind her unplayable blue 5.
        ("p4v0s9 purple 1", p4v0s9(), Suit::Purple, false, false),
        // Cathy's red 1 is behind blue 5; Donald's is behind blue 2.
        ("p4v0s9 red 1", p4v0s9(), Suit::Red, false, false),
    ] {
        for (special_finesses, expected) in [(false, ordinary), (true, layered)] {
            assert_eq!(
                opening_clue_to_bob(fixture, ALICE, one(suit), special_finesses).0,
                expected,
                "{name}, Layered Finesses {special_finesses}"
            );
        }
    }
}

#[test]
fn unreachable_reverse_connector_does_not_implicate_the_observer() {
    // Donald sees Cathy's purple 1 behind her unplayable blue 5. That is no
    // Reverse Finesse, so it must not extend the search past Bob and make
    // Donald's own hidden hand look like the connection.
    let purple_one = Card::new(Suit::Purple, Rank::One);
    assert_eq!(
        opening_clue_to_bob(p4v0s9(), DONALD, purple_one, true),
        (false, false)
    );
}
