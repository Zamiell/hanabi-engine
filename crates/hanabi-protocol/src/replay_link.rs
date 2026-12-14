//! Hanab Live replay URL encoding shared by the CLI and replay diagnostics.
//! Source: Hanab Live's `packages/client-core/src/hypoCompress.ts` (format since
//! 2026-12-06): a two-character target per action and the variant recipe as the
//! third field. Links in the older format now open the lobby instead of a replay.
//! Since 2026-12-10, an optional fifth field holds the players' notes as
//! base64url-encoded JSON (Hanab Live commit 70f75ef1c).

use crate::HanabiLiveReplay;

const BASE62: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
/// The recipe of the standard five-suit variant ("No Variant").
const STANDARD_RECIPE: &str = "r-y-g-b-p";
/// Characters of an action's target, which hold an absent target and every card order.
const TARGET_LENGTH: usize = 2;
/// Every `HYPHEN_INTERVAL` characters, the codec inserts a hyphen so posted links wrap.
const HYPHEN_INTERVAL: usize = 20;
/// The URL-safe base64 alphabet that encodes the notes field, used without padding.
const BASE64URL: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn base64url_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let value = chunk
            .iter()
            .enumerate()
            .fold(0_u32, |value, (index, byte)| {
                value | (u32::from(*byte) << (16 - 8 * index))
            });
        for index in 0..=chunk.len() {
            let sextet = (value >> (18 - 6 * index)) & 0x3f;
            out.push(char::from(
                BASE64URL[usize::try_from(sextet).expect("six bits")],
            ));
        }
    }
    out
}

fn base64url_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    for chunk in text.as_bytes().chunks(4) {
        if chunk.len() == 1 {
            return None;
        }
        let mut value = 0_u32;
        for (index, byte) in chunk.iter().enumerate() {
            let sextet = BASE64URL.iter().position(|digit| digit == byte)?;
            value |= u32::try_from(sextet).expect("six bits") << (18 - 6 * index);
        }
        let bytes = chunk.len() - 1;
        // A short final group carries spare low bits. The encoder leaves them
        // zero; anything else is a mistyped last character that would
        // otherwise decode to the same bytes.
        if bytes < 3 && value & ((1 << (24 - 8 * bytes)) - 1) != 0 {
            return None;
        }
        for index in 0..bytes {
            out.push(u8::try_from((value >> (16 - 8 * index)) & 0xff).expect("eight bits"));
        }
    }
    Some(out)
}

/// Generates a validated solo standard-game replay URL at a one-based Hanab Live turn.
///
/// # Errors
/// Returns an explanation if the replay is invalid, the turn is out of range,
/// or an action cannot be represented by Hanab Live's URL codec.
pub fn replay_link(replay: &HanabiLiveReplay, turn: usize) -> Result<String, String> {
    replay.replay().map_err(|error| error.to_string())?;
    if turn == 0 || turn > replay.actions.len() + 1 {
        return Err(format!(
            "replay-link --turn must be between 1 and {} (Hanab Live numbering)",
            replay.actions.len() + 1
        ));
    }
    let payload = compress(replay)?;
    if !payload_matches_replay(&payload, replay) {
        return Err("replay-link encoding failed its round-trip verification".to_owned());
    }
    Ok(format!("https://hanab.live/replay-json/{payload}#{turn}"))
}

/// A compact action as Hanab Live's codec stores it.
#[derive(Debug, PartialEq, Eq)]
struct CompactAction {
    action_type: u8,
    target: Option<usize>,
    value: Option<usize>,
}

/// The compact form of a replay action. Plays and discards carry no value.
fn compact(action: &crate::hanabi_live::HanabiLiveAction) -> CompactAction {
    let action_type = action.action_type.code();
    CompactAction {
        action_type,
        target: Some(action.target),
        value: (action_type >= 2).then_some(usize::from(action.value)),
    }
}

fn encode_optional(value: Option<usize>) -> usize {
    value.map_or(0, |value| value + 1)
}

fn base62_index(byte: u8) -> Option<usize> {
    BASE62.iter().position(|digit| *digit == byte)
}

/// Independently decode the payload the way Hanab Live's `expand` does and
/// compare the game data and notes. Player names and other metadata are not encoded.
/// Keep this check in production so the script fails before printing a bad URL.
fn payload_matches_replay(payload: &str, replay: &HanabiLiveReplay) -> bool {
    let fields = payload.split(',').collect::<Vec<_>>();
    let (deck, actions, recipe, seed, notes) = match fields.as_slice() {
        [deck, actions, recipe, seed] => (deck, actions, recipe, seed, None),
        [deck, actions, recipe, seed, notes] => (deck, actions, recipe, seed, Some(*notes)),
        _ => return false,
    };
    let decoded_notes = match notes {
        None => Vec::new(),
        Some(notes) => {
            let Some(json) = base64url_decode(notes) else {
                return false;
            };
            let Ok(notes) = serde_json::from_slice::<Vec<Vec<String>>>(&json) else {
                return false;
            };
            if notes.is_empty() {
                return false;
            }
            notes
        }
    };
    if decoded_notes != replay.notes {
        return false;
    }
    if *seed != replay.seed.as_deref().unwrap_or_default() || *recipe != STANDARD_RECIPE {
        return false;
    }
    let deck = deck.replace('-', "");
    let bytes = deck.as_bytes();
    if bytes.len() != replay.deck.len() + 3
        || bytes
            .first()
            .and_then(|byte| char::from(*byte).to_digit(10))
            != u32::try_from(replay.players.len()).ok()
        || bytes.get(1..3) != Some(b"15")
    {
        return false;
    }
    if !bytes[3..].iter().zip(&replay.deck).all(|(byte, card)| {
        base62_index(*byte).is_some_and(|code| {
            code / 5 == usize::from(card.suit_index) && code % 5 + 1 == usize::from(card.rank)
        })
    }) {
        return false;
    }
    let actions = actions.replace('-', "");
    let bytes = actions.as_bytes();
    if bytes.len() != replay.actions.len() * (1 + TARGET_LENGTH) + 2 {
        return false;
    }
    let (Some(min), Some(max)) = (
        char::from(bytes[0]).to_digit(10),
        char::from(bytes[1]).to_digit(10),
    ) else {
        return false;
    };
    if min > max || max > 3 {
        return false;
    }
    let min = usize::try_from(min).expect("digit fits usize");
    let range = usize::try_from(max).expect("digit fits usize") - min + 1;
    bytes[2..]
        .as_chunks::<{ 1 + TARGET_LENGTH }>()
        .0
        .iter()
        .zip(&replay.actions)
        .all(|(chunk, action)| {
            let Some(code) = base62_index(chunk[0]) else {
                return false;
            };
            let Some(target) = chunk[1..].iter().try_fold(0, |target, byte| {
                base62_index(*byte).map(|digit| target * BASE62.len() + digit)
            }) else {
                return false;
            };
            let decoded = CompactAction {
                action_type: u8::try_from(code % range + min).unwrap_or(u8::MAX),
                target: target.checked_sub(1),
                value: (code / range).checked_sub(1),
            };
            decoded == compact(action)
        })
}

fn digit(index: usize) -> Result<char, String> {
    BASE62
        .get(index)
        .copied()
        .map(char::from)
        .ok_or_else(|| format!("replay value {index} cannot fit Hanab Live's URL format"))
}

fn compress(replay: &HanabiLiveReplay) -> Result<String, String> {
    let seed = replay.seed.as_deref().unwrap_or_default();
    if !seed
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err(
            "replay-link seed must contain only ASCII letters, digits, and hyphens".to_owned(),
        );
    }
    // Validation above guarantees a full standard deck, hence ranks 1..5.
    let mut encoded = format!("{}15", replay.players.len());
    for card in &replay.deck {
        encoded.push(digit(
            usize::from(card.suit_index) * 5 + usize::from(card.rank - 1),
        )?);
    }
    encoded.push(',');
    let compact_actions = replay.actions.iter().map(compact).collect::<Vec<_>>();
    if compact_actions.iter().any(|action| action.action_type > 3) {
        return Err(
            "replay-link accepts game actions only; remove game-over/control markers".to_owned(),
        );
    }
    let min = compact_actions
        .iter()
        .map(|action| action.action_type)
        .min()
        .unwrap_or(0);
    let max = compact_actions
        .iter()
        .map(|action| action.action_type)
        .max()
        .unwrap_or(0);
    encoded.push(char::from(b'0' + min));
    encoded.push(char::from(b'0' + max));
    let range = usize::from(max - min + 1);
    let target_capacity = BASE62
        .len()
        .pow(u32::try_from(TARGET_LENGTH).expect("small"));
    for action in &compact_actions {
        encoded.push(digit(
            encode_optional(action.value) * range + usize::from(action.action_type - min),
        )?);
        let target = encode_optional(action.target);
        if target >= target_capacity {
            return Err(format!(
                "replay target {target} cannot fit Hanab Live's URL format"
            ));
        }
        encoded.push(digit(target / BASE62.len())?);
        encoded.push(digit(target % BASE62.len())?);
    }
    // The upstream codec wraps the deck and actions (including the comma
    // between them) with a hyphen every 20 characters. The recipe and seed
    // follow verbatim because their hyphens are meaningful.
    let wrapped = encoded
        .as_bytes()
        .chunks(HYPHEN_INTERVAL)
        .map(|chunk| std::str::from_utf8(chunk).expect("the codec emits ASCII"))
        .collect::<Vec<_>>()
        .join("-");
    if replay.notes.is_empty() {
        return Ok(format!("{wrapped},{STANDARD_RECIPE},{seed}"));
    }
    if replay.notes.len() != replay.players.len() {
        return Err("replay-link notes need one row for each player".to_owned());
    }
    let notes = serde_json::to_vec(&replay.notes).expect("strings serialize");
    Ok(format!(
        "{wrapped},{STANDARD_RECIPE},{seed},{}",
        base64url_encode(&notes)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_detects_transcription_and_field_corruption() {
        let replay =
            HanabiLiveReplay::from_json(include_str!("../tests/fixtures/game-p4v0s1.json"))
                .unwrap();
        let payload = compress(&replay).unwrap();
        assert!(payload_matches_replay(&payload, &replay));
        // The reported missing-character mistake must fail even if the
        // remaining characters still belong to the codec alphabet.
        let mut missing_character = payload.clone();
        missing_character.remove(payload.find(',').unwrap() + 3);
        assert!(!payload_matches_replay(&missing_character, &replay));
        for index in [0, 3, payload.find(',').unwrap() + 3, payload.len() - 1] {
            let mut damaged = payload.clone();
            let replacement = if &damaged[index..=index] == "a" {
                "b"
            } else {
                "a"
            };
            damaged.replace_range(index..=index, replacement);
            assert!(!payload_matches_replay(&damaged, &replay));
        }
        assert!(!payload_matches_replay("", &replay));
    }

    #[test]
    fn round_trip_preserves_seed_hyphens_and_empty_action_lists() {
        let mut replay =
            HanabiLiveReplay::from_json(include_str!("../tests/fixtures/game-p4v0s1.json"))
                .unwrap();
        replay.seed = Some("custom-seed-1".to_owned());
        replay.actions.clear();
        assert!(payload_matches_replay(&compress(&replay).unwrap(), &replay));
        replay.seed = None;
        assert!(payload_matches_replay(&compress(&replay).unwrap(), &replay));
    }

    #[test]
    fn notes_round_trip_as_a_fifth_base64url_field() {
        let replay =
            HanabiLiveReplay::from_json(include_str!("../tests/fixtures/game-p4v0s2.json"))
                .unwrap();
        assert_eq!(replay.notes[0][34], "#37 r5");
        let payload = compress(&replay).unwrap();
        let notes = payload.rsplit(',').next().unwrap();
        assert!(notes.bytes().all(|byte| BASE64URL.contains(&byte)));
        assert!(payload_matches_replay(&payload, &replay));
        // The notes are verified like the game data.
        let mut changed = replay.clone();
        changed.notes[0][34] = "#37 r4".to_owned();
        assert!(!payload_matches_replay(&payload, &changed));
        // Without notes, links keep the four-field format.
        changed.notes.clear();
        assert_eq!(compress(&changed).unwrap().split(',').count(), 4);
        for length in 0..=7 {
            let bytes = (0..length)
                .map(|byte: u8| byte.wrapping_mul(37).wrapping_add(200))
                .collect::<Vec<u8>>();
            assert_eq!(base64url_decode(&base64url_encode(&bytes)), Some(bytes));
        }
    }
}
