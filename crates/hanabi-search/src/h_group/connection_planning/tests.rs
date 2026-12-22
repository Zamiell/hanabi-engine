use hanabi_protocol::HanabiLiveReplay;

use super::*;
use crate::test_fixtures::*;

/// Donald's part in Alice's hypothetical clue on Cathy's slot 1 in the opening
/// position of `fixture`, as Cathy reads it if the focus is `identity`.
fn donalds_reverse_steps(fixture: &HanabiLiveReplay, identity: Card) -> Vec<ClueConnectionStep> {
    let view = view_at(&position(fixture, 1), CATHY);
    let hands = view
        .hands
        .iter()
        .map(|hand| hand.iter().map(|card| card.id).collect::<Vec<_>>())
        .collect::<Vec<_>>();
    let focus = *hands[CATHY.index()].last().unwrap();
    let none = CardSet::default();
    ConnectionPlanningContext {
        profile: HGroupProfile::Max,
        view: &view,
        turn: 0,
        giver: ALICE,
        target: CATHY,
        focus,
        clue: Clue::Suit(identity.suit),
        touches: CurrentClueTouches(&[focus]),
        hands: &hands,
        facts: &[ClueFacts::default(); 50],
        facts_before: &[ClueFacts::default(); 50],
        clues: &[],
        promptable_before: PromptableBeforeClue(&none),
        protected_before: &none,
        already_playing: &none,
        declined_direct_plays: &none,
        convention_facts: &ConventionFacts::default(),
        chop_moved: &none,
        stack_heights: [0; 5],
        allow_blind_reverse_empathy: false,
    }
    .simulate(
        identity,
        &ConnectionManager::default(),
        &ProvenancedCardSet::default(),
    )
    .connection_steps
    .into_iter()
    .filter(|step| step.actor == DONALD)
    .collect()
}

#[test]
fn layered_reverse_finesse_counts_layers_that_play_on_each_other() {
    // p4v0s415: Donald holds blue 1, blue 2, yellow 1 from Finesse Position.
    // Blue 2 plays on his own blue 1, so all the cards leading to yellow 1 are
    // playable and it connects to a yellow 2.
    // https://hanabi.github.io/level-5/#the-layered-finesse
    let steps = donalds_reverse_steps(p4v0s415(), Card::new(Suit::Yellow, Rank::Two));
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].kind, HGroupConnectionKind::Finesse);
    assert_eq!(steps[0].expected, Card::new(Suit::Yellow, Rank::One));
    assert_eq!(
        steps[0].cards,
        [CardId::new(15), CardId::new(14), CardId::new(13)]
    );

    // p4v0s9: Donald's red 1 is behind blue 2 and red 3, which cannot play.
    assert_eq!(
        donalds_reverse_steps(p4v0s9(), Card::new(Suit::Red, Rank::Two)),
        []
    );
}
