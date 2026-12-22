mod common;

use std::{path::PathBuf, process::Output};

use common::{TempFile, assert_fails_silently, assert_success, crate_path, engine, expert_fixture};
use hanabi_protocol::{HanabiLiveReplay, replay_link};

fn fixture() -> PathBuf {
    crate_path("../hanabi-search/tests/fixtures/self-play-p4v0s10-fix.json")
}

fn run(turn: &str) -> Output {
    engine()
        .arg("replay-link")
        .arg(fixture())
        .args(["--turn", turn])
        .output()
        .unwrap()
}

#[test]
fn seed_replay_link_matches_hanab_live_codec_and_turn_number() {
    let output = run("23");
    assert_success(&output);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "https://hanab.live/replay-json/415howrnrhjibpqadkaq-glbsvtsfvpnulfyxumcc-kxeiwkagpufdm,02fadl-abaalaaqoaclaeaaraap-ladbagaatoacaaeaavba-kaauiaeiadaazaasaaxr-ad,r-y-g-b-p,p4v0s10#23"
    );
}

/// The codec itself is checked against every expert replay in
/// `hanabi-protocol`'s `replay_link` tests; the CLI must print exactly that link.
#[test]
fn link_matches_the_protocol_codec_for_every_expert_replay() {
    for seed in ["p4v0s415", "p4v0s9", "p4v0s2", "p4v0s3", "p4v0s1"] {
        let path = expert_fixture(seed);
        let replay = HanabiLiveReplay::from_json(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let output = engine().arg("replay-link").arg(path).output().unwrap();
        assert!(
            output.status.success(),
            "{seed}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            replay_link(&replay, 1).unwrap(),
            "{seed}"
        );
    }
}

#[test]
fn invalid_turns_fail_without_printing_a_link() {
    for turn in ["0", "24", "-1", "not-a-turn"] {
        let output = run(turn);
        assert_fails_silently(&output);
    }
}

#[test]
fn markdown_link_contains_the_unmodified_verified_url() {
    let plain = String::from_utf8(run("23").stdout).unwrap();
    let output = engine()
        .arg("replay-link")
        .arg(fixture())
        .args(["--turn", "23", "--markdown"])
        .output()
        .unwrap();
    assert_success(&output);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("[p4v0s10, turn 23]({})\n", plain.trim())
    );
}

#[test]
fn missing_replay_fails_without_printing_a_link() {
    let output = engine()
        .args(["replay-link", "nonexistent-replay.json"])
        .output()
        .unwrap();
    assert_fails_silently(&output);
}

#[test]
fn supports_empty_and_single_action_prefixes_but_rejects_illegal_actions() {
    let file = TempFile::new("hanabi-replay-link");
    let path = &file.0;
    let mut json = serde_json::json!({
        "seed": "p4v0s10", "players": ["Alice", "Bob", "Cathy", "Donald"], "actions": []
    });
    for (actions, expected) in [
        (serde_json::json!([]), Some(",00,rygbp,p4v0s10#1")),
        (
            serde_json::json!([{"type":2,"target":2,"value":0}]),
            Some(",22bad,rygbp,p4v0s10#1"),
        ),
        // #10 belongs to Cathy, not Alice, who acts first.
        (serde_json::json!([{"type":0,"target":10}]), None),
    ] {
        json["actions"] = actions;
        std::fs::write(path, json.to_string()).unwrap();
        let output = engine().arg("replay-link").arg(path).output().unwrap();
        if let Some(suffix) = expected {
            assert_success(&output);
            assert!(
                String::from_utf8(output.stdout)
                    .unwrap()
                    .trim()
                    .replace('-', "")
                    .ends_with(suffix)
            );
        } else {
            assert_fails_silently(&output);
        }
    }
}

#[test]
fn hypothetical_turn_appends_the_real_action_count_and_opens_there() {
    let plain = String::from_utf8(run("5").stdout).unwrap();
    let output = engine()
        .arg("replay-link")
        .arg(fixture())
        .args(["--hypothetical-turn", "5"])
        .output()
        .unwrap();
    assert_success(&output);
    // The fixture has no notes, so the notes field is empty.
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        plain.trim().replace("#5", ",,4#5")
    );
    for turn in ["0", "25"] {
        let output = engine()
            .arg("replay-link")
            .arg(fixture())
            .args(["--hypothetical-turn", turn])
            .output()
            .unwrap();
        assert_fails_silently(&output);
    }
}
