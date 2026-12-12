//! `hanabi-engine inspect` prints one player's reading of a replay position.

use std::{path::PathBuf, process::Command};

fn inspect(arguments: &[&str]) -> String {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../hanabi-protocol/tests/fixtures/game-p4v0s1.json");
    let output = Command::new(env!("CARGO_BIN_EXE_hanabi-engine"))
        .arg("inspect")
        .arg(fixture)
        .args(arguments)
        .output()
        .expect("the engine binary runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("the report is UTF-8")
}

/// p4v0s1 #32: after Bob's red to Alice, Cathy's own reading holds the Finesse
/// on her red 4 queued behind Donald's Prompted red 3.
#[test]
fn inspect_shows_the_readers_connections_and_card_notes() {
    let report = inspect(&["--live-turn", "32", "--reader", "Cathy"]);
    assert!(report.contains("Reader: player 2;"), "{report}");
    assert!(
        report.contains("Prompt player 3 [13] as r3 for focus [33] (r5); due"),
        "{report}"
    );
    assert!(
        report.contains("Finesse player 2 [28,23] as r4 for focus [33] (r5); queued"),
        "{report}"
    );
    assert!(report.contains("promised r4; finessed"), "{report}");
}

/// A model hides the modelling player's own cards from the reader.
#[test]
fn inspect_can_show_one_players_model_of_another() {
    let report = inspect(&[
        "--live-turn",
        "7",
        "--reader",
        "Alice",
        "--modelled-by",
        "Bob",
    ]);
    assert!(
        report.contains("Reader: player 0 as modelled by player 1;"),
        "{report}"
    );
    let bob = report
        .lines()
        .find(|line| line.trim_start().starts_with("player 1:"))
        .expect("Bob's hand is listed");
    assert!(
        bob.matches('?').count() >= 3,
        "Bob's unknown cards stay hidden in his model of Alice: {bob}"
    );
}
