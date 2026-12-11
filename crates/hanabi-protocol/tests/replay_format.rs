//! Replay fixtures are in Hanab Live's current replay format, so they can be
//! pasted into its JSON import as they are.

use std::path::{Path, PathBuf};

use hanabi_protocol::HanabiLiveReplay;

fn replay_files(directory: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            replay_files(&path, files);
        } else if path
            .extension()
            .is_some_and(|extension| extension == "json")
        {
            let json: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            if json.get("actions").is_some() {
                files.push(path);
            }
        }
    }
}

#[test]
fn replay_fixtures_are_in_the_current_format() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    replay_files(crates, &mut files);
    assert!(
        files.len() > 30,
        "found only {} replay fixtures",
        files.len()
    );

    for path in files {
        let text = std::fs::read_to_string(&path).unwrap();
        let replay = HanabiLiveReplay::from_json(&text)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let written: serde_json::Value = serde_json::from_str(&replay.to_json().unwrap()).unwrap();
        let fixture: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            fixture,
            written,
            "{} is not in Hanab Live's current replay format",
            path.display()
        );
    }
}
