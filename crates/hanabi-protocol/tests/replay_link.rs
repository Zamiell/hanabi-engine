use hanabi_protocol::{HanabiLiveReplay, replay_link};

#[test]
fn replay_link_preserves_seed_hyphens_and_empty_seed_field() {
    let mut replay = HanabiLiveReplay::from_json(r#"{"seed":"p4v0s3","actions":[]}"#).unwrap();
    assert_eq!(replay.seed.as_deref(), Some("p4v0s3"));
    assert!(
        replay_link(&replay, 1)
            .unwrap()
            .starts_with("https://hanab.live/replay-json/")
    );
    // Codec-only metadata checks; a named custom seed is not regenerated here.
    for seed in [
        "legacy-1-p4v0s3",
        "a-long-seed-with-more-than-twenty-characters",
        "",
    ] {
        replay.seed = Some(seed.to_owned());
        assert!(
            replay_link(&replay, 1)
                .unwrap()
                .ends_with(&format!(",{seed}#1"))
        );
    }
    replay.seed = None;
    assert!(replay_link(&replay, 1).unwrap().ends_with(",r-y-g-b-p,#1"));
}

#[test]
fn replay_link_rejects_seed_url_delimiters() {
    let mut replay = HanabiLiveReplay::from_json(r#"{"seed":"p4v0s3","actions":[]}"#).unwrap();
    for seed in ["bad,seed", "bad#seed", "bad?seed", "bad/seed", "bad seed"] {
        replay.seed = Some(seed.to_owned());
        assert!(replay_link(&replay, 1).is_err());
    }
}

#[test]
fn link_round_trips_every_expert_replay_deck_and_action() {
    const BASE62: &str = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    for seed in ["p4v0s415", "p4v0s9", "p4v0s2", "p4v0s3", "p4v0s1"] {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!("tests/fixtures/game-{seed}.json"));
        let replay = HanabiLiveReplay::from_json(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let url = replay_link(&replay, 1).unwrap();
        let payload = url
            .trim()
            .strip_prefix("https://hanab.live/replay-json/")
            .unwrap()
            .strip_suffix("#1")
            .unwrap();
        // Wrapping hyphens belong to the deck and actions; the recipe's are meaningful.
        let parts = payload.split(',').collect::<Vec<_>>();
        // A fifth field holds the players' notes when the fixture has any.
        assert_eq!(parts.len(), if replay.notes.is_empty() { 4 } else { 5 });
        assert_eq!(parts[3], seed);
        assert_eq!(parts[2], "r-y-g-b-p");
        let parts = [parts[0].replace('-', ""), parts[1].replace('-', "")];
        assert_eq!(
            parts[0][..1].parse::<usize>().unwrap(),
            replay.players.len()
        );
        assert_eq!(&parts[0][1..3], "15");
        let cards = parts[0][3..]
            .chars()
            .map(|c| BASE62.find(c).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(cards.len(), replay.deck.len());
        for (encoded, card) in cards.iter().zip(&replay.deck) {
            assert_eq!(*encoded / 5, usize::from(card.suit_index));
            assert_eq!(*encoded % 5 + 1, usize::from(card.rank));
        }
        let min = parts[1][..1].parse::<usize>().unwrap();
        let range = parts[1][1..2].parse::<usize>().unwrap() - min + 1;
        // Each action is a type/value character and a two-character target,
        // both stored as "absent = 0, otherwise value + 1".
        let actions = parts[1].as_bytes()[2..]
            .as_chunks::<3>()
            .0
            .iter()
            .collect::<Vec<_>>();
        assert_eq!(actions.len(), replay.actions.len());
        for (encoded, action) in actions.iter().zip(&replay.actions) {
            let code = BASE62.find(char::from(encoded[0])).unwrap();
            let action_type = action.action_type.code();
            assert_eq!(code % range + min, usize::from(action_type));
            let value = if action_type >= 2 {
                usize::from(action.value) + 1
            } else {
                0
            };
            assert_eq!(code / range, value);
            let target = BASE62.find(char::from(encoded[1])).unwrap() * BASE62.len()
                + BASE62.find(char::from(encoded[2])).unwrap();
            assert_eq!(target, action.target + 1);
        }
    }
}
