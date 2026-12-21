use super::*;
use crate::{InformationSet, SupportedConvention};

fn expert_replays() -> [(&'static str, HanabiLiveReplay); 4] {
    [
        ("game-p4v0s415", reviewed_rank_three_branch_p4v0s415()),
        ("game-p4v0s9", expert_replay_p4v0s9()),
        ("game-p4v0s2", expert_replay_p4v0s2()),
        ("game-p4v0s3", expert_replay_p4v0s3()),
    ]
}

#[test]
fn every_semantic_move_links_to_its_documented_rule() {
    for (index, kind) in HGroupMoveKind::ALL.into_iter().enumerate() {
        assert_eq!(kind as usize, index, "ALL lists {kind:?} out of order");
        if kind == HGroupMoveKind::Retraction {
            assert_eq!(kind.documentation_url(), None);
            continue;
        }
        assert!(
            kind.documentation_url()
                .is_some_and(|url| url.starts_with("https://hanabi.github.io/")),
            "HGroupMoveKind::{kind:?} must link to its exact hanabi.github.io section"
        );
    }
    assert_eq!(
        HGroupMoveKind::ALL.len(),
        HGroupMoveKind::PermissionToDiscard as usize + 1,
        "ALL lists every move kind"
    );
}

#[test]
fn documentation_urls_match_the_variant_doc_links() {
    // The variant's doc comment is the readable source; `documentation_url`
    // must link the same section.
    let source = include_str!("../../h_group.rs");
    let enum_body = source
        .split_once("pub enum HGroupMoveKind {")
        .expect("move-kind enum exists")
        .1
        .split_once("\n}")
        .expect("move-kind enum closes")
        .0;
    let mut docs = String::new();
    let mut variants = HGroupMoveKind::ALL.into_iter();
    for line in enum_body.lines().map(str::trim) {
        if let Some(doc) = line.strip_prefix("///") {
            docs.push_str(doc);
            continue;
        }
        if line.is_empty() || line.starts_with("#[") {
            continue;
        }
        let kind = variants.next().expect("ALL lists every declared variant");
        assert_eq!(format!("{kind:?},"), line);
        if let Some(url) = kind.documentation_url() {
            assert!(
                docs.contains(&format!("({url})")),
                "HGroupMoveKind::{kind:?} documents a different link than {url}"
            );
        }
        docs.clear();
    }
    assert_eq!(variants.next(), None);
}

#[test]
fn knowledge_transition_partition_preserves_effect_multiplicity() {
    // Data-structure invariant: an ordered program can repeat an effect
    // after intervening changes. Partition occurrences, not unique values.
    let fixture = reviewed_rank_three_branch_p4v0s415();
    let state = fixture.state_at_turn(2).unwrap();
    let d = LogicalDeductions::new(state.view_for(PlayerId::new(0)).unwrap()).unwrap();
    let mut r = replay_h_group(&d, HGroupProfile::Max);
    let first = r.knowledge.effects()[0];
    let other = *r
        .knowledge
        .effects()
        .iter()
        .find(|effect| **effect != first)
        .unwrap();
    r.knowledge = ConventionKnowledge::new(vec![first, other, first]);
    for transition in &mut r.transitions {
        transition.delta.knowledge_changes.clear();
    }
    r.knowledge.attach_to_transitions(&mut r.transitions);
    assert_eq!(r.validate(), Ok(()));
    let index = r
        .transitions
        .iter()
        .position(|t| t.delta.knowledge_changes.contains(&first))
        .unwrap();
    r.transitions[index].delta.knowledge_changes.push(first);
    assert!(
        r.validate().is_err(),
        "an extra occurrence is not a partition"
    );
    r.transitions[index].delta.knowledge_changes.pop();
    r.transitions[index].delta.knowledge_changes.pop();
    assert!(
        r.validate().is_err(),
        "a missing occurrence is not a partition"
    );
}

#[test]
fn every_expert_replay_prefix_satisfies_state_and_knowledge_invariants() {
    for (fixture_name, fixture) in expert_replays() {
        for turn in 0..=u32::try_from(fixture.actions.len()).expect("replay fits in u32") {
            let state = fixture.state_at_turn(turn).expect("turn exists");
            for observer in 0..state.num_players() {
                let observer = PlayerId::new(observer);
                let deductions =
                    LogicalDeductions::new(state.view_for(observer).expect("observer exists"))
                        .expect("valid deductions");
                let replay = replay_h_group_inner(
                    &deductions,
                    HGroupProfile::Max,
                    PerspectiveDepth::ObserverOnly,
                    false,
                );
                assert_eq!(
                    replay.validate(),
                    Ok(()),
                    "invalid {fixture_name} replay at turn {turn} for {observer:?}"
                );
                assert_eq!(
                    replay.cards.facts,
                    ConventionFacts::from_signals(&replay.signals),
                    "incremental signal-derived facts differ from a complete signal reduction in {fixture_name} at turn {turn} for {observer:?}"
                );
                canonical_knowledge_program_is_stable(
                    fixture_name,
                    turn,
                    observer,
                    &deductions,
                    &replay,
                );
                owner_projection_cannot_resurrect_a_rejected_identity(
                    fixture_name,
                    turn,
                    observer,
                    &replay,
                );
            }
        }
    }
}

fn canonical_knowledge_program_is_stable(
    fixture_name: &str,
    turn: u32,
    observer: PlayerId,
    deductions: &LogicalDeductions,
    replay: &HGroupState,
) {
    let rebuilt = build_convention_knowledge(deductions, replay);
    assert_eq!(
        rebuilt.effects(),
        replay.knowledge.effects(),
        "incremental knowledge changed after rebuilding {fixture_name} at turn {turn} for {observer:?}"
    );
    assert_eq!(
        rebuilt.project(deductions),
        convention_card_inferences(deductions, replay),
        "pure owner projection diverged in {fixture_name} at turn {turn} for {observer:?}"
    );
    for transition in &replay.transitions {
        assert!(
            transition
                .delta
                .knowledge_changes
                .iter()
                .all(|effect| effect.source().turn() == transition.turn)
        );
    }
    for card in &deductions.view().hands[observer.index()] {
        assert_eq!(
            replay.knowledge.effects_for(card.id).collect::<Vec<_>>(),
            replay
                .knowledge
                .effects()
                .iter()
                .filter(|effect| effect.card() == card.id)
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn demonstrated_relational_claims_leave_a_nonempty_exact_belief() {
    // By this position an earlier Purple-2 OneOf claim has been demonstrated
    // by a card that left the hand. The surviving candidates must be excluded
    // from Purple 2, not incorrectly forced to become it.
    let state = reviewed_rank_three_branch_p4v0s415()
        .state_at_turn(42)
        .expect("fixture prefix is legal");
    let view = state
        .view_for(state.current_player())
        .expect("current player has a view");
    let deductions = LogicalDeductions::new(view.clone()).expect("logical position");
    let analysis = SupportedConvention::HGroup(HGroupProfile::Max).analyze(&deductions);
    let information = InformationSet::new(&view).expect("information set is valid");
    assert!(
        information
            .world_count_up_to(&analysis.belief_constraints, 1)
            .worlds()
            > 0,
        "resolved OneOf claims must not contradict the logical information set"
    );
}

fn owner_projection_cannot_resurrect_a_rejected_identity(
    fixture_name: &str,
    turn: u32,
    observer: PlayerId,
    replay: &HGroupState,
) {
    for effect in replay.knowledge.effects() {
        let CardKnowledgeEffect::RestrictDomain {
            card,
            allowed,
            source: KnowledgeSource::Clue(clue_turn) | KnowledgeSource::CurrentFocus(clue_turn),
        } = effect
        else {
            continue;
        };
        let Some(clue) = replay
            .clues
            .iter()
            .rev()
            .find(|clue| clue.turn == *clue_turn && clue.focus == *card)
        else {
            continue;
        };
        assert!(
            allowed.without(clue.focus_identities).is_empty(),
            "owner projection resurrected identities rejected by canonical focus in {fixture_name}, turn {turn}, observer {observer:?}: clue={clue:?}, effect={effect:?}"
        );
    }
}

#[test]
fn generated_legal_histories_preserve_knowledge_and_state_invariants() {
    for seed in 0..4_usize {
        let mut deck = standard_deck();
        let deck_len = deck.len();
        deck.rotate_left((seed * 7) % deck_len);
        let mut state = FullState::new_standard(4, deck).expect("generated deal is valid");
        let mut selector = u64::try_from(seed + 1).expect("small seed");
        for turn in 0..12_u32 {
            for observer_index in 0..state.num_players() {
                let observer = PlayerId::new(observer_index);
                let deductions =
                    LogicalDeductions::new(state.view_for(observer).expect("observer exists"))
                        .expect("generated logical state is valid");
                let replay = replay_h_group_inner(
                    &deductions,
                    HGroupProfile::Max,
                    PerspectiveDepth::ObserverOnly,
                    false,
                );
                assert_eq!(
                    replay.validate(),
                    Ok(()),
                    "generated seed {seed}, turn {turn}, observer {observer:?}"
                );
                let rebuilt = build_convention_knowledge(&deductions, &replay);
                assert_eq!(rebuilt.effects(), replay.knowledge.effects());
            }
            if state.is_terminal() {
                break;
            }
            let view = state
                .view_for(state.current_player())
                .expect("current player exists");
            let legal = view.legal_actions();
            selector = selector
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            let index =
                usize::try_from(selector % u64::try_from(legal.len()).expect("legal count"))
                    .expect("selected action index fits");
            state.apply(legal[index]).expect("selected action is legal");
        }
    }
}

#[test]
fn transition_proposals_are_a_unique_causal_partition_of_post_event_signals() {
    let fixture = reviewed_rank_three_branch_p4v0s415();
    for turn in 0..=u32::try_from(fixture.actions.len()).expect("replay fits in u32") {
        let state = fixture.state_at_turn(turn).expect("turn exists");
        let observer = state.current_player();
        let deductions = LogicalDeductions::new(state.view_for(observer).expect("observer exists"))
            .expect("valid deductions");
        let replay = replay_h_group_inner(
            &deductions,
            HGroupProfile::Max,
            PerspectiveDepth::ObserverOnly,
            false,
        );
        let mut proposed = Vec::new();
        for transition in &replay.transitions {
            for proposal in &transition.proposals {
                for signal in &replay.signals[proposal.signal_range.clone()] {
                    assert!(replay.signals.contains(signal));
                    assert!(
                        !proposed.contains(signal),
                        "signal proposed twice: {signal:?}"
                    );
                    proposed.push(signal.clone());
                }
            }
        }
    }
}

#[test]
fn every_legal_replay_clue_is_either_admitted_or_explained() {
    let fixture = reviewed_rank_three_branch_p4v0s415();
    for turn in 0..u32::try_from(fixture.actions.len()).expect("replay fits in u32") {
        let state = fixture.state_at_turn(turn).expect("turn exists");
        let actor = state.current_player();
        let deductions = LogicalDeductions::new(state.view_for(actor).expect("actor exists"))
            .expect("valid deductions");
        let analysis = SupportedConvention::HGroup(HGroupProfile::Max).analyze(&deductions);
        for action in deductions
            .view()
            .legal_actions()
            .into_iter()
            .filter(|action| matches!(action, Action::Clue { .. }))
        {
            let admitted = analysis
                .actions
                .iter()
                .any(|candidate| candidate.action == action);
            let rejection = analysis
                .rejected_actions
                .iter()
                .find(|rejected| rejected.action == action);
            assert_ne!(
                admitted,
                rejection.is_some(),
                "clue must have exactly one disposition at turn {turn}: {action:?}; analysis={analysis:#?}"
            );
        }
    }
}

#[test]
fn every_replay_clue_uses_the_same_hypothetical_and_recipient_interpretation() {
    let fixture = reviewed_rank_three_branch_p4v0s415();
    for turn in 0..u32::try_from(fixture.actions.len()).expect("replay fits in u32") {
        let action = replay_action_at_turn(&fixture, turn);
        let Action::Clue { target, clue } = action else {
            continue;
        };
        let before = fixture.state_at_turn(turn).expect("turn exists");
        let giver = before.current_player();
        let mut source = before.view_for(giver).expect("giver exists");
        // Resolve the giver's physical hand only inside this equivalence test.
        // Production projection instead quantifies over these possible worlds;
        // choosing the fixture's true world lets us compare one identical
        // world on both sides of the transition.
        for card in &mut source.hands[giver.index()] {
            card.identity = before.card(card.id);
        }
        let touched = source.hands[target.index()]
            .iter()
            .filter(|card| card.identity.is_some_and(|identity| clue.matches(identity)))
            .map(|card| card.id)
            .collect::<Vec<_>>();
        let hypothetical = ProspectiveTransition::clue_by(&source, giver, target, clue, &touched);
        let (hypothetical_deductions, hypothetical_replay) =
            PerspectiveProjector::project_resolved_owned(hypothetical, HGroupProfile::Max, target)
                .expect("hypothetical recipient projection succeeds");
        let hypothetical_inferences = infer_h_group_from_replay(
            &hypothetical_deductions,
            hypothetical_replay,
            HGroupProfile::Max,
        );

        let after = fixture.state_at_turn(turn + 1).expect("next turn exists");
        let actual_deductions =
            LogicalDeductions::new(after.view_for(target).expect("recipient exists"))
                .expect("actual recipient deductions are valid");
        let actual_replay = replay_h_group_inner(
            &actual_deductions,
            HGroupProfile::Max,
            PerspectiveDepth::ObserverOnly,
            false,
        );
        let actual_inferences =
            infer_h_group_from_replay(&actual_deductions, actual_replay, HGroupProfile::Max);

        assert_eq!(hypothetical_inferences.clues, actual_inferences.clues);
        assert_eq!(
            hypothetical_inferences.playable_now,
            actual_inferences.playable_now,
            "play obligations diverged after move {}",
            turn + 1
        );
        assert_eq!(
            hypothetical_inferences.saved_cards().collect::<Vec<_>>(),
            actual_inferences.saved_cards().collect::<Vec<_>>()
        );
        assert_eq!(
            hypothetical_inferences.connection,
            actual_inferences.connection
        );
        assert_eq!(hypothetical_inferences.signals, actual_inferences.signals);
        assert_eq!(
            hypothetical_inferences.cards.len(),
            actual_inferences.cards.len()
        );
        for (predicted, actual) in hypothetical_inferences
            .cards
            .iter()
            .zip(&actual_inferences.cards)
        {
            assert_eq!(predicted.card, actual.card);
            assert_eq!(predicted.focused, actual.focused);
            assert_eq!(predicted.saved, actual.saved);
            assert_eq!(predicted.finessed, actual.finessed);
            assert_eq!(predicted.play_obligation, actual.play_obligation);
            assert!(
                actual.identities.without(predicted.identities).is_empty(),
                "the recipient may eliminate identities by seeing the giver's physical hand, but may not gain convention meaning the giver failed to predict after move {}: predicted={predicted:?}, actual={actual:?}",
                turn + 1
            );
        }
    }
}

#[test]
fn observer_epistemic_state_is_invariant_to_leaked_own_hand_truth() {
    let fixture = reviewed_rank_three_branch_p4v0s415();
    for turn in 0..=u32::try_from(fixture.actions.len()).expect("replay fits in u32") {
        let state = fixture.state_at_turn(turn).expect("turn exists");
        for player in 0..state.num_players() {
            let observer = PlayerId::new(player);
            let source = state.view_for(observer).expect("observer exists");
            let mut leaked = source.clone();
            for card in &mut leaked.hands[observer.index()] {
                card.identity = state.card(card.id);
            }

            let project = |view: &PlayerView| {
                let (deductions, replay) = PerspectiveProjector::new(view, HGroupProfile::Max)
                    .project(observer, PerspectiveDepth::ObserverOnly)
                    .expect("observer projection succeeds");
                let inferred = infer_h_group_from_replay(&deductions, replay, HGroupProfile::Max);
                EpistemicState::from_analysis(&deductions, &inferred)
            };
            assert_eq!(
                project(&source),
                project(&leaked),
                "own hidden truth changed observer knowledge at turn {turn} for {observer:?}"
            );
        }
    }
}

#[test]
fn cancelling_a_promise_atomically_retracts_its_materialized_effects() {
    let mut pending = ConnectionManager::default();
    let card = CardId::new(5);
    let focus = CardId::new(9);
    let promise = pending.start(
        3,
        ConnectionObligation {
            promise: PromiseId::UNASSIGNED,
            actor: PlayerId::new(1),
            cards: vec![card],
            expected: Card::new(Suit::Red, Rank::Two),
            focus_identity: Card::new(Suit::Red, Rank::Three),
            kind: HGroupConnectionKind::Finesse,
            focus,
            step: 0,
        },
    );
    let source = EffectSource::Promise(promise);
    let mut invisible = ProvenancedCardSet::default();
    let mut playing = ProvenancedCardSet::default();
    let mut forced = ProvenancedCardSet::default();
    invisible.insert_from(source, card);
    playing.insert_from(source, focus);

    let transition_start = pending.transitions().len();
    pending.cancel_where(
        4,
        ConnectionTransitionReason::FocusInvalidated,
        |connection| connection.promise == promise,
    );
    reconcile_connection_fact_lifecycles(
        &pending,
        transition_start,
        &mut invisible,
        &mut playing,
        &mut forced,
    );

    assert!(!invisible.contains(&card));
    assert!(!playing.contains(&focus));
    assert_eq!(invisible.retractions().len(), 1);
    assert_eq!(playing.retractions().len(), 1);
}

#[test]
fn production_transition_delta_records_exact_clue_cards() {
    let fixture = reviewed_rank_three_branch_p4v0s415();
    let state = fixture.state_at_turn(1).expect("first move is legal");
    let observer = state.current_player();
    let deductions = LogicalDeductions::new(state.view_for(observer).expect("observer exists"))
        .expect("valid deductions");
    let expected = match &deductions.view().history[0].event {
        ObservedEvent::Clued { touched, .. } => touched.iter().copied().collect::<CardSet>(),
        event => panic!("first replay event should be a clue, got {event:?}"),
    };
    let replay = replay_h_group(&deductions, HGroupProfile::Max);
    let transition = replay
        .transitions
        .iter()
        .find(|transition| transition.turn == 0)
        .expect("first clue has a production transition");
    let explicitly_clued = transition
        .delta
        .card_changes
        .iter()
        .filter(|change| {
            change.fact == MaterializedCardFact::ExplicitlyClued
                && change.kind == FactChangeKind::Added
        })
        .map(|change| change.card)
        .collect::<CardSet>();

    assert_eq!(explicitly_clued, expected);
}

#[test]
fn a_bluff_with_an_unseen_blind_card_supersedes_the_focus_play_claim() {
    // p4v0s3 #10: Bob's purple clue to Donald is read by Cathy as a Bluff on
    // her own (unseen) finesse card, so Donald's focus is no longer claimed
    // as the purple 2 it would be for a direct Play Clue. Incremental facts
    // must match a complete reduction of the same signals.
    let (_, fixture) = expert_replays()
        .into_iter()
        .find(|(name, _)| *name == "game-p4v0s3")
        .expect("p4v0s3 is an expert replay");
    let state = fixture.state_at_turn(16).expect("turn exists");
    let deductions = LogicalDeductions::new(state.view_for(PlayerId::new(2)).expect("Cathy"))
        .expect("valid deductions");
    let replay = replay_h_group_inner(
        &deductions,
        HGroupProfile::Max,
        PerspectiveDepth::ObserverOnly,
        false,
    );
    assert!(replay.signals.iter().any(|signal| signal.turn == 9
        && signal.kind == HGroupMoveKind::Bluff
        && signal.cards == [CardId::new(11), CardId::new(12)]
        && signal.identity.is_none()));
    assert_eq!(
        replay.cards.facts,
        ConventionFacts::from_signals(&replay.signals)
    );
}

/// A teammate model must not depend on the modelled player's own hidden
/// cards. With the forecaster's own hand resolved (so its guesses about its
/// own cards do not vary), when it models teammate T, swap one of T's cards for
/// another identity T cannot rule out (it matches every clue the card has
/// received and has a copy unaccounted for). T's projected reading,
/// convention state and own-card deductions must not change. This catches
/// any recognition step that reads a card its owner cannot see (p4v0s1
/// leaks fixed in 1659cec, 949f520, 167dc74, ec47d83 and 2812a3e).
#[test]
fn a_teammate_model_ignores_the_teammates_own_hidden_cards() {
    let fixtures = [
        include_str!("../../../../hanabi-protocol/tests/fixtures/game-p4v0s1.json"),
        include_str!("../../../../hanabi-protocol/tests/fixtures/game-p4v0s415.json"),
    ];
    let mut failures = Vec::new();
    let mut checked = 0;
    for (fixture, json) in fixtures.iter().enumerate() {
        let replay = hanabi_protocol::HanabiLiveReplay::from_json(json).unwrap();
        for turn in (4..replay.actions.len()).step_by(6) {
            let state = replay.state_at_turn(u32::try_from(turn).unwrap()).unwrap();
            let forecaster = state.current_player();
            let mut view = state.view_for(forecaster).unwrap();
            // Resolve the forecaster's own hand: otherwise its guesses about
            // its own cards (lent to the teammate model as faces the teammate
            // sees) legitimately depend on the swapped card.
            for card in &mut view.hands[forecaster.index()] {
                card.identity = state.card(card.id);
            }
            for teammate in (0..view.hands.len()).filter(|p| *p != forecaster.index()) {
                let teammate = PlayerId::new(u8::try_from(teammate).unwrap());
                let Some(baseline) = teammate_model(&view, teammate) else {
                    continue;
                };
                for slot in 0..view.hands[teammate.index()].len() {
                    let Some(swapped) = swap_hidden_card(&view, teammate, slot) else {
                        continue;
                    };
                    checked += 1;
                    let Some(model) = teammate_model(&swapped, teammate) else {
                        failures.push(format!(
                            "fixture {fixture} #{} {teammate:?} slot {slot}: no model",
                            turn + 1
                        ));
                        continue;
                    };
                    if model != baseline {
                        let field = baseline
                            .iter()
                            .zip(&model)
                            .position(|(a, b)| a != b)
                            .unwrap_or(0);
                        failures.push(format!(
                            "fixture {fixture} #{} forecaster {forecaster:?} models {teammate:?}, swapped card index {slot}: field {field}\n  before: {}\n  after:  {}",
                            turn + 1,
                            baseline[field],
                            model[field]
                        ));
                    }
                }
            }
        }
    }
    assert!(checked > 20, "only {checked} swaps were checked");
    assert!(
        failures.is_empty(),
        "{} leaks:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// The forecaster's model of `teammate`, as comparable text.
fn teammate_model(view: &hanabi_core::PlayerView, teammate: PlayerId) -> Option<Vec<String>> {
    let (deductions, replay) =
        crate::h_group::prospective::projected_h_group_replay(view, HGroupProfile::Max, teammate)?;
    let own = view.hands[teammate.index()]
        .iter()
        .map(|card| deductions.possible_identities(card.id))
        .collect::<Vec<_>>();
    Some(vec![
        format!("{:?}", replay.signals.iter().collect::<Vec<_>>()),
        format!("{:?}", replay.pending_connections),
        format!("{:?}", replay.cards),
        format!("{own:?}"),
    ])
}

/// `view` with the teammate's card at `index` replaced by another identity
/// the teammate cannot distinguish from it, or `None` if there is none.
fn swap_hidden_card(
    view: &hanabi_core::PlayerView,
    teammate: PlayerId,
    index: usize,
) -> Option<hanabi_core::PlayerView> {
    let card = view.hands[teammate.index()][index];
    let actual = card.identity?;
    let visible = |identity: Card| {
        view.hands
            .iter()
            .flatten()
            .filter(|c| c.identity == Some(identity))
            .count()
            + view
                .play_stacks
                .iter()
                .flatten()
                .filter(|(_, c)| *c == identity)
                .count()
            + view
                .discard_pile
                .iter()
                .filter(|(_, c)| *c == identity)
                .count()
    };
    let replacement = IdentitySet::from_mask(card.clues.identity_mask())
        .iter()
        .find(|identity| {
            *identity != actual && visible(*identity) < usize::from(identity.rank.copies())
        })?;
    let mut swapped = view.clone();
    swapped.hands[teammate.index()][index].identity = Some(replacement);
    for entry in &mut swapped.history {
        if let hanabi_core::ObservedEvent::Drew {
            card: drawn,
            identity,
            ..
        } = &mut entry.event
            && *drawn == card.id
        {
            *identity = Some(replacement);
        }
    }
    Some(swapped)
}
