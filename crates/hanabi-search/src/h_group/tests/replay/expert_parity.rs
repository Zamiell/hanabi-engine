use super::*;
use crate::{
    LogicalDeductions,
    h_group::{decision::infer_h_group, interpretation::h_group_clue_candidates},
};

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Review {
    seed: String,
    reviewed_through: Option<usize>,
    continuation: String,
    profile: String,
    objective: String,
    checks: Vec<String>,
}

fn expert_reviews() -> Vec<Review> {
    serde_json::from_str(include_str!(
        "../../../../../hanabi-protocol/tests/fixtures/expert-manifest.json"
    ))
    .unwrap()
}

#[test]
fn every_expert_fixture_has_one_explicit_review_contract() {
    let manifest = expert_reviews();
    let mut registered = manifest
        .iter()
        .map(|review| format!("game-{}.json", review.seed))
        .collect::<Vec<_>>();
    registered.sort();
    assert!(
        registered.windows(2).all(|pair| pair[0] != pair[1]),
        "duplicate review contract"
    );
    let directory =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../hanabi-protocol/tests/fixtures");
    let mut fixtures = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| {
            name.starts_with("game-")
                && std::path::Path::new(name)
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
        })
        .collect::<Vec<_>>();
    fixtures.sort();
    assert_eq!(
        registered, fixtures,
        "new fixtures must declare their review boundary"
    );
}

const LEGALITY: &str = "legality";

const REVIEWED_ACTION_PARITY: &str = "reviewed-action-parity";

/// The seeds that have a whole-replay parity test below. The manifest's
/// `reviewed-action-parity` checks must name exactly these.
const PARITY_TESTS: [&str; 4] = ["p4v0s415", "p4v0s9", "p4v0s2", "p4v0s3"];

/// Runs every manifest `checks` entry that is cheap enough for the standard
/// tier, and routes the rest to their slow-tier tests: `legality` replays the
/// whole active fixture here, and `reviewed-action-parity` must have a test in
/// [`PARITY_TESTS`].
#[test]
fn every_manifest_check_is_executed() {
    let mut parity = Vec::new();
    for review in expert_reviews() {
        assert_eq!(
            review.continuation,
            if review.reviewed_through.is_some() {
                "engine-generated"
            } else {
                "human-reviewed"
            },
            "{}",
            review.seed
        );
        assert!(
            !review.checks.is_empty(),
            "{} declares no checks",
            review.seed
        );
        for check in &review.checks {
            match check.as_str() {
                LEGALITY => {
                    active(&review.seed).replay().unwrap_or_else(|error| {
                        panic!("game-{}.json is legal: {error}", review.seed)
                    });
                }
                REVIEWED_ACTION_PARITY => parity.push(review.seed.clone()),
                other => panic!("{}: unknown manifest check {other:?}", review.seed),
            }
        }
    }
    parity.sort();
    let mut tests = PARITY_TESTS.map(str::to_owned).to_vec();
    tests.sort();
    assert_eq!(
        parity, tests,
        "every parity contract has exactly one parity test"
    );
}

/// Checks the engine's choice at every reviewed position of the active
/// `game-{seed}.json` against the fixture's move, as the manifest contract for
/// `seed` declares.
fn assert_expert_replay_matches_engine(seed: &str) {
    let manifest = expert_reviews();
    assert_eq!(
        manifest.iter().filter(|review| review.seed == seed).count(),
        1
    );
    let review = manifest.iter().find(|review| review.seed == seed).unwrap();
    assert!(
        review
            .checks
            .iter()
            .any(|check| check == REVIEWED_ACTION_PARITY),
        "the manifest declares no {REVIEWED_ACTION_PARITY} for {seed}"
    );
    let profile = review.profile.parse().unwrap();
    let replay = active(seed);
    let through = review.reviewed_through.unwrap_or(replay.actions.len());
    assert!(through > 0 && through <= replay.actions.len());
    eprintln!(
        "{seed}: reviewed action parity {through}/{} moves; suffix provenance: {}",
        replay.actions.len(),
        review.continuation
    );
    for turn in 0..u32::try_from(through).expect("replay fits in u32") {
        let ((actor, view, analysis, expected), _) =
            crate::test_profile::profiled(seed, turn + 1, || {
                let state = replay.state_at_turn(turn).expect("fixture prefix is legal");
                let actor = state.current_player();
                let view = state.view_for(actor).expect("current player has a view");
                let analysis = crate::analyze_position(
                    &view,
                    crate::SupportedConvention::HGroup(profile),
                    crate::PlannerConfig {
                        objective: review.objective.parse().unwrap(),
                        ..crate::PlannerConfig::default()
                    },
                )
                .unwrap_or_else(|error| {
                    panic!(
                        "fixture position at move {} is analyzable: {error}",
                        turn + 1
                    )
                });
                let expected = replay_action_at_turn(replay, turn);
                (actor, view, analysis, expected)
            });
        if analysis.planner.best_action == expected {
            continue;
        }
        let link = hanabi_protocol::replay_link(replay, usize::try_from(turn).unwrap() + 1)
            .unwrap_or_else(|error| format!("Replay link generation failed: {error}"));
        let review = format!(
            "{seed}, Hanab Live turn {} ({}):\nFixture: {expected:?}\nEngine: {:?}\nReplay: {link}",
            turn + 1,
            replay.players[actor.index()],
            analysis.planner.best_action,
        );
        // Print before the large diagnostics so the review link is easy to find.
        eprintln!("{review}");
        let deductions = LogicalDeductions::new(view).expect("fixture position is logical");
        let clue_candidates = h_group_clue_candidates(&deductions, profile);
        let replay = replay_h_group(&deductions, profile);
        let admitted = clue_candidates
            .iter()
            .map(|candidate| candidate.action)
            .collect::<Vec<_>>();
        let rejected = h_group_rejected_clues_from_replay(&deductions, &replay, &admitted);
        let inferences = infer_h_group(&deductions, profile);
        assert_eq!(
            analysis.planner.best_action,
            expected,
            "{review}\nengine disagrees at move {}; planner comparisons: {:#?}; planner candidates: {:#?}; convention candidates: {clue_candidates:#?}; rejected clues: {rejected:#?}; inferences: {inferences:#?}",
            turn + 1,
            analysis.planner.comparisons,
            analysis.planner.root_actions,
        );
    }
}

/// The active fixture contains the user-reviewed continuation through turn 46.
#[test]
fn p4v0s415_matches_engine() {
    assert_expert_replay_matches_engine("p4v0s415");
}

#[test]
fn p4v0s9_matches_engine() {
    assert_expert_replay_matches_engine("p4v0s9");
}

#[test]
fn p4v0s2_matches_engine() {
    assert_expert_replay_matches_engine("p4v0s2");
}

#[test]
fn p4v0s3_matches_engine() {
    assert_expert_replay_matches_engine("p4v0s3");
}
