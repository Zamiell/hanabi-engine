//! Replay fixtures shared by the crate's unit tests, each parsed once.
//!
//! One loader per fixture file, named after the file: `game-p4v0s1.json` is
//! [`p4v0s1`], `game-p4v0s1-before-turn19-revision.json` is
//! [`p4v0s1_before_turn19`]. The active `game-{seed}.json` fixtures are the
//! human-reviewed replays the expert manifest describes. The archived
//! `-before-turnN-revision` fixtures keep the line a test was reviewed on after
//! the user revised the active fixture from `#N`; tests written against that
//! line must keep reading it rather than silently checking the revised game.
//! `-branch` fixtures are hypothetical continuations of a reviewed position.
//! docs/testing.md lists the archived versions and the provenance policy.

use std::sync::LazyLock;

use hanabi_core::{FullState, PlayerId, PlayerView};
use hanabi_protocol::HanabiLiveReplay;

use crate::{
    AnalyzePositionError, HGroupProfile, LogicalDeductions, PlannerConfig, PlanningObjective,
    PositionAnalysis, SupportedConvention,
};

macro_rules! fixtures {
    ($($(#[$doc:meta])* $name:ident => $path:literal;)*) => {$(
        $(#[$doc])*
        pub(crate) fn $name() -> &'static HanabiLiveReplay {
            static REPLAY: LazyLock<HanabiLiveReplay> = LazyLock::new(|| {
                HanabiLiveReplay::from_json(include_str!($path))
                    .unwrap_or_else(|error| panic!("{} is a valid replay: {error}", $path))
            });
            &REPLAY
        }
    )*};
}

fixtures! {
    /// The active p4v0s1 fixture.
    p4v0s1 => "../../hanabi-protocol/tests/fixtures/game-p4v0s1.json";
    /// p4v0s1 at `b0a4fc5` (the purple-to-Bob continuation), before the user's
    /// yellow to Donald on #8 (2026-12-11).
    p4v0s1_before_turn8 =>
        "h_group/tests/fixtures/game-p4v0s1-before-turn8-revision.json";
    /// p4v0s1 before the user revised the #11 five stall on 2026-09-18
    /// (e91764f).
    p4v0s1_before_turn11 =>
        "h_group/tests/fixtures/game-p4v0s1-before-turn11-revision.json";
    /// p4v0s1 before the user replaced the continuation from #18 on
    /// 2026-09-23.
    p4v0s1_before_turn18 =>
        "h_group/tests/fixtures/game-p4v0s1-before-turn18-revision.json";
    /// p4v0s1 at `1f6ecb8` (the 4s-to-Alice continuation), before the user's
    /// purple to Bob on #19 (2026-12-11).
    p4v0s1_before_turn19 =>
        "h_group/tests/fixtures/game-p4v0s1-before-turn19-revision.json";
    /// p4v0s1 before the user revised its #19 blue five line.
    p4v0s1_before_turn19_blue_five =>
        "h_group/tests/fixtures/game-p4v0s1-before-turn19-blue-five-revision.json";
    /// p4v0s1 before the user revised the #26 purple line.
    p4v0s1_before_turn26_purple =>
        "h_group/tests/fixtures/game-p4v0s1-before-turn26-purple-revision.json";
    /// p4v0s1 before the user revised it from #27 (see docs/testing.md).
    p4v0s1_before_turn27 =>
        "h_group/tests/fixtures/game-p4v0s1-before-turn27-revision.json";
    /// The 2026-09-19 green continuation (20134e7), before the user revised
    /// p4v0s1 from #34 (f4d8fb8).
    p4v0s1_before_turn34 =>
        "h_group/tests/fixtures/game-p4v0s1-before-turn34-revision.json";
    /// A hypothetical Chop Move ignition branch of a reviewed p4v0s1 position.
    p4v0s1_chop_move_ignition_branch =>
        "h_group/tests/fixtures/game-p4v0s1-chop-move-ignition-branch.json";
    /// A hypothetical purple Double Finesse branch from p4v0s1 #18.
    p4v0s1_turn18_purple_double_finesse_branch =>
        "h_group/tests/fixtures/game-p4v0s1-turn18-purple-double-finesse-branch.json";
    /// The active p4v0s2 fixture.
    p4v0s2 => "../../hanabi-protocol/tests/fixtures/game-p4v0s2.json";
    /// p4v0s2 before the user revised the ending to clue 4s to Alice on #39
    /// (4ccf766, 2026-09-18).
    p4v0s2_before_turn39 =>
        "h_group/tests/fixtures/game-p4v0s2-before-turn39-revision.json";
    /// The active p4v0s3 fixture.
    p4v0s3 => "../../hanabi-protocol/tests/fixtures/game-p4v0s3.json";
    /// p4v0s3 at `faaa333` (the yellow-to-Donald game), before the user's
    /// purple to Cathy on #2 (2026-12-13). Many p4v0s3 position tests were
    /// reviewed on this line.
    p4v0s3_before_turn1_purple =>
        "h_group/tests/fixtures/game-p4v0s3-before-turn1-purple-revision.json";
    /// p4v0s3 at `2ece7a4^`, before the turn-10 Self-Bluff line.
    p4v0s3_before_turn10 =>
        "h_group/tests/fixtures/game-p4v0s3-before-turn10-revision.json";
    /// p4v0s3 before the user revised its #10 play.
    p4v0s3_before_turn10_play =>
        "h_group/tests/fixtures/game-p4v0s3-before-turn10-play-revision.json";
    /// The active p4v0s415 fixture.
    p4v0s415 => "../../hanabi-protocol/tests/fixtures/game-p4v0s415.json";
    /// p4v0s415 before the user revised it from #27.
    p4v0s415_before_turn27 =>
        "h_group/tests/fixtures/game-p4v0s415-before-turn27-revision.json";
    /// The reviewed rank-3 branch of p4v0s415, preserved for position-specific
    /// convention tests after the active fixture gained an unreviewed engine
    /// continuation.
    p4v0s415_reviewed_branch =>
        "h_group/tests/fixtures/game-p4v0s415-reviewed-branch.json";
    /// The active p4v0s9 fixture.
    p4v0s9 => "../../hanabi-protocol/tests/fixtures/game-p4v0s9.json";
}

/// The active fixture for `seed`, as the expert manifest names it
/// (`game-{seed}.json`).
pub(crate) fn active(seed: &str) -> &'static HanabiLiveReplay {
    match seed {
        "p4v0s1" => p4v0s1(),
        "p4v0s2" => p4v0s2(),
        "p4v0s3" => p4v0s3(),
        "p4v0s415" => p4v0s415(),
        "p4v0s9" => p4v0s9(),
        _ => panic!("no active fixture loader for {seed}"),
    }
}

/// Hanab Live seats in the reviewed four-player fixtures.
pub(crate) const ALICE: PlayerId = PlayerId::new(0);
pub(crate) const BOB: PlayerId = PlayerId::new(1);
pub(crate) const CATHY: PlayerId = PlayerId::new(2);
pub(crate) const DONALD: PlayerId = PlayerId::new(3);

/// The board at Hanab Live position `#live_turn`, after `live_turn - 1` moves.
pub(crate) fn position(fixture: &HanabiLiveReplay, live_turn: u32) -> FullState {
    let moves = live_turn
        .checked_sub(1)
        .expect("Hanab Live positions start at #1");
    fixture
        .state_at_turn(moves)
        .unwrap_or_else(|error| panic!("fixture position #{live_turn} is legal: {error}"))
}

/// `player`'s logical deductions from their view of `state`.
pub(crate) fn deductions_for(state: &FullState, player: PlayerId) -> LogicalDeductions {
    let view = state
        .view_for(player)
        .unwrap_or_else(|| panic!("{player:?} has a view"));
    LogicalDeductions::new(view)
        .unwrap_or_else(|error| panic!("{player:?}'s view is logical: {error}"))
}

/// `player`'s view of `state`.
pub(crate) fn view_at(state: &FullState, player: PlayerId) -> PlayerView {
    state
        .view_for(player)
        .unwrap_or_else(|| panic!("{player:?} has a view"))
}

/// The view of the player to move in `state`.
pub(crate) fn actor_view(state: &FullState) -> PlayerView {
    view_at(state, state.current_player())
}

/// Max-level H-Group analysis of `view` under `objective`, with the default
/// planner limits.
pub(crate) fn analyze_max(
    view: &PlayerView,
    objective: PlanningObjective,
) -> Result<PositionAnalysis, AnalyzePositionError> {
    crate::analyze_position(
        view,
        SupportedConvention::HGroup(HGroupProfile::Max),
        PlannerConfig {
            objective,
            ..PlannerConfig::default()
        },
    )
}

/// The deductions of the player to move in `state`.
pub(crate) fn actor_deductions(state: &FullState) -> LogicalDeductions {
    deductions_for(state, state.current_player())
}

/// A two-player game on the unshuffled standard deck, played until the deck
/// is empty: each turn plays a playable card, else discards, else clues. A
/// legal-history generator for invariant tests, not a strategy.
pub(crate) fn standard_deck_played_until_empty() -> FullState {
    let mut state = FullState::new_standard(2, hanabi_core::standard_deck()).unwrap();
    while state.deck_size() > 0 && !state.is_terminal() {
        let playable = state
            .hand(state.current_player())
            .unwrap()
            .iter()
            .find(|card| {
                let identity = state.card(**card).unwrap();
                identity.rank.number()
                    == u8::try_from(state.play_stacks()[identity.suit.index()].len()).unwrap() + 1
            });
        let action = playable.map_or_else(
            || {
                state
                    .legal_actions()
                    .into_iter()
                    .find(|action| matches!(action, hanabi_core::Action::Discard(_)))
                    .unwrap_or_else(|| {
                        state
                            .legal_actions()
                            .into_iter()
                            .find(|action| matches!(action, hanabi_core::Action::Clue { .. }))
                            .unwrap()
                    })
            },
            |card| hanabi_core::Action::Play(*card),
        );
        state.apply(action).unwrap();
    }
    state
}
