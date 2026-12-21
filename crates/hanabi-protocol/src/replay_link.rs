//! Hanab Live replay URL encoding shared by the CLI and replay diagnostics.
//! Source: Hanab Live's `packages/client-core/src/hypoCompress.ts` (format since
//! 2026-12-06): a two-character target per action and the variant recipe as the
//! third field. Links in the older format now open the lobby instead of a replay.
//! Since 2026-12-10, an optional fifth field holds the players' notes as
//! base64url-encoded JSON (Hanab Live commit 70f75ef1c).
//! Since 2026-12-15, an optional sixth field holds the number of actions before
//! a hypothetical, in decimal; the actions after them open as a hypothetical
//! (Hanab Live commit 80096c923). Without notes the fifth field is then empty.

use core::fmt;

use crate::{
    HanabiLiveActionType, HanabiLiveReplay, ReplayError,
    hanabi_live::{HanabiLiveAction, NO_VARIANT_RECIPE},
};

const BASE62: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
/// The deck field's header after the player count: the deck's minimum and
/// maximum ranks, which are 1 and 5 in every standard deck.
const DECK_HEADER: &str = "15";
/// The highest action-type code the codec accepts: game actions only.
const MAX_GAME_ACTION_CODE: u32 = 3;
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

/// Why a replay link could not be generated.
#[derive(Debug)]
pub enum ReplayLinkError {
    /// The replay does not replay legally.
    Replay(ReplayError),
    /// The one-based Hanab Live turn the link opens at is not in `1..=last`.
    TurnOutOfRange { turn: usize, last: usize },
    /// The one-based position where the hypothetical starts is not in
    /// `1..=last`.
    HypotheticalTurnOutOfRange { turn: usize, last: usize },
    /// The seed has a character the codec cannot carry.
    InvalidSeed,
    /// A game-over or other control marker is among the actions.
    NonGameAction,
    /// The notes do not have one row for each player.
    NotesRowsMismatch,
    /// A value or target is too large for the codec.
    ValueTooLarge(usize),
    /// The encoded payload did not decode back to the replay.
    RoundTripFailed,
}

impl fmt::Display for ReplayLinkError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Replay(error) => error.fmt(formatter),
            Self::TurnOutOfRange { turn, last } => write!(
                formatter,
                "turn {turn} must be between 1 and {last} (Hanab Live numbering)"
            ),
            Self::HypotheticalTurnOutOfRange { turn, last } => write!(
                formatter,
                "hypothetical turn {turn} must be between 1 and {last} (Hanab Live numbering)"
            ),
            Self::InvalidSeed => {
                formatter.write_str("the seed must contain only ASCII letters, digits, and hyphens")
            }
            Self::NonGameAction => formatter.write_str(
                "replay links accept game actions only; remove game-over/control markers",
            ),
            Self::NotesRowsMismatch => formatter.write_str("notes need one row for each player"),
            Self::ValueTooLarge(value) => write!(
                formatter,
                "replay value {value} cannot fit Hanab Live's URL format"
            ),
            Self::RoundTripFailed => {
                formatter.write_str("the link encoding failed its round-trip verification")
            }
        }
    }
}

impl std::error::Error for ReplayLinkError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Replay(error) => Some(error),
            _ => None,
        }
    }
}

/// Generates a validated solo standard-game replay URL at a one-based Hanab Live turn.
///
/// # Errors
/// Returns [`ReplayLinkError`] if the replay is invalid, the turn is out of
/// range, or an action cannot be represented by Hanab Live's URL codec.
pub fn replay_link(replay: &HanabiLiveReplay, turn: usize) -> Result<String, ReplayLinkError> {
    link(replay, turn, None)
}

/// Generates a validated replay URL whose actions from the one-based Hanab Live
/// position `hypothetical_turn` onward open as a hypothetical. The link opens
/// at `turn`.
///
/// # Errors
/// As [`replay_link`], and if `hypothetical_turn` is out of range.
pub fn hypothetical_replay_link(
    replay: &HanabiLiveReplay,
    turn: usize,
    hypothetical_turn: usize,
) -> Result<String, ReplayLinkError> {
    let last = replay.actions.len() + 1;
    if !(1..=last).contains(&hypothetical_turn) {
        return Err(ReplayLinkError::HypotheticalTurnOutOfRange {
            turn: hypothetical_turn,
            last,
        });
    }
    link(replay, turn, Some(hypothetical_turn - 1))
}

/// `hypothetical_start` is the number of actions before the hypothetical.
fn link(
    replay: &HanabiLiveReplay,
    turn: usize,
    hypothetical_start: Option<usize>,
) -> Result<String, ReplayLinkError> {
    replay.replay().map_err(ReplayLinkError::Replay)?;
    let last = replay.actions.len() + 1;
    if !(1..=last).contains(&turn) {
        return Err(ReplayLinkError::TurnOutOfRange { turn, last });
    }
    let payload = compress(replay, hypothetical_start)?;
    if !payload_matches_replay(&payload, replay, hypothetical_start) {
        return Err(ReplayLinkError::RoundTripFailed);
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
fn compact(action: &HanabiLiveAction) -> CompactAction {
    let is_clue = matches!(
        action.action_type,
        HanabiLiveActionType::SuitClue | HanabiLiveActionType::RankClue
    );
    CompactAction {
        action_type: action.action_type.code(),
        target: Some(action.target),
        value: is_clue.then_some(usize::from(action.value)),
    }
}

fn encode_optional(value: Option<usize>) -> usize {
    value.map_or(0, |value| value + 1)
}

fn base62_index(byte: u8) -> Option<usize> {
    BASE62.iter().position(|digit| *digit == byte)
}

/// Reads the optional sixth field as Hanab Live's `decodeHypotheticalStart`
/// does: decimal digits, at most the number of actions.
fn decode_hypothetical_start(field: Option<&str>, actions: usize) -> Result<Option<usize>, ()> {
    let Some(field) = field else {
        return Ok(None);
    };
    if field.is_empty() || !field.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(());
    }
    match field.parse::<usize>() {
        Ok(start) if start <= actions => Ok(Some(start)),
        _ => Err(()),
    }
}

/// Independently decode the payload the way Hanab Live's `expand` does and
/// compare the game data and notes. Player names and other metadata are not encoded.
/// Keep this check in production so the script fails before printing a bad URL.
fn payload_matches_replay(
    payload: &str,
    replay: &HanabiLiveReplay,
    hypothetical_start: Option<usize>,
) -> bool {
    let fields = payload.split(',').collect::<Vec<_>>();
    let (deck, actions, recipe, seed, notes, start) = match fields.as_slice() {
        [deck, actions, recipe, seed] => (deck, actions, recipe, seed, None, None),
        [deck, actions, recipe, seed, notes] => (deck, actions, recipe, seed, Some(*notes), None),
        // Only a link with a hypothetical has an empty notes field.
        [deck, actions, recipe, seed, notes, start] => (
            deck,
            actions,
            recipe,
            seed,
            (!notes.is_empty()).then_some(*notes),
            Some(*start),
        ),
        _ => return false,
    };
    let Ok(decoded_start) = decode_hypothetical_start(start, replay.actions.len()) else {
        return false;
    };
    if decoded_start != hypothetical_start {
        return false;
    }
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
    if *seed != replay.seed.as_deref().unwrap_or_default() || *recipe != NO_VARIANT_RECIPE {
        return false;
    }
    let deck = deck.replace('-', "");
    let bytes = deck.as_bytes();
    if bytes.len() != replay.deck.len() + 3
        || bytes
            .first()
            .and_then(|byte| char::from(*byte).to_digit(10))
            != u32::try_from(replay.players.len()).ok()
        || bytes.get(1..3) != Some(DECK_HEADER.as_bytes())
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
    if min > max || max > MAX_GAME_ACTION_CODE {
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

fn digit(index: usize) -> Result<char, ReplayLinkError> {
    BASE62
        .get(index)
        .copied()
        .map(char::from)
        .ok_or(ReplayLinkError::ValueTooLarge(index))
}

fn compress(
    replay: &HanabiLiveReplay,
    hypothetical_start: Option<usize>,
) -> Result<String, ReplayLinkError> {
    let seed = replay.seed.as_deref().unwrap_or_default();
    if !seed
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err(ReplayLinkError::InvalidSeed);
    }
    // Validation above guarantees a full standard deck, hence ranks 1..5.
    let mut encoded = format!("{}{DECK_HEADER}", replay.players.len());
    for card in &replay.deck {
        encoded.push(digit(
            usize::from(card.suit_index) * 5 + usize::from(card.rank - 1),
        )?);
    }
    encoded.push(',');
    if replay.actions.iter().any(|action| {
        matches!(
            action.action_type,
            HanabiLiveActionType::GameOver | HanabiLiveActionType::Unknown(_)
        )
    }) {
        return Err(ReplayLinkError::NonGameAction);
    }
    let compact_actions = replay.actions.iter().map(compact).collect::<Vec<_>>();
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
            return Err(ReplayLinkError::ValueTooLarge(target));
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
    let notes = if replay.notes.is_empty() {
        String::new()
    } else {
        if replay.notes.len() != replay.players.len() {
            return Err(ReplayLinkError::NotesRowsMismatch);
        }
        base64url_encode(&serde_json::to_vec(&replay.notes).expect("strings serialize"))
    };
    let optional = match hypothetical_start {
        Some(start) => format!(",{notes},{start}"),
        None if notes.is_empty() => String::new(),
        None => format!(",{notes}"),
    };
    Ok(format!("{wrapped},{NO_VARIANT_RECIPE},{seed}{optional}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_detects_transcription_and_field_corruption() {
        let replay =
            HanabiLiveReplay::from_json(include_str!("../tests/fixtures/game-p4v0s1.json"))
                .unwrap();
        let payload = compress(&replay, None).unwrap();
        assert!(payload_matches_replay(&payload, &replay, None));
        // The reported missing-character mistake must fail even if the
        // remaining characters still belong to the codec alphabet.
        let mut missing_character = payload.clone();
        missing_character.remove(payload.find(',').unwrap() + 3);
        assert!(!payload_matches_replay(&missing_character, &replay, None));
        for index in [0, 3, payload.find(',').unwrap() + 3, payload.len() - 1] {
            let mut damaged = payload.clone();
            let replacement = if &damaged[index..=index] == "a" {
                "b"
            } else {
                "a"
            };
            damaged.replace_range(index..=index, replacement);
            assert!(!payload_matches_replay(&damaged, &replay, None));
        }
        assert!(!payload_matches_replay("", &replay, None));
    }

    #[test]
    fn round_trip_preserves_seed_hyphens_and_empty_action_lists() {
        let mut replay =
            HanabiLiveReplay::from_json(include_str!("../tests/fixtures/game-p4v0s1.json"))
                .unwrap();
        replay.seed = Some("custom-seed-1".to_owned());
        replay.actions.clear();
        assert!(payload_matches_replay(
            &compress(&replay, None).unwrap(),
            &replay,
            None
        ));
        replay.seed = None;
        assert!(payload_matches_replay(
            &compress(&replay, None).unwrap(),
            &replay,
            None
        ));
    }

    #[test]
    fn notes_round_trip_as_a_fifth_base64url_field() {
        let replay =
            HanabiLiveReplay::from_json(include_str!("../tests/fixtures/game-p4v0s2.json"))
                .unwrap();
        assert_eq!(replay.notes[0][34], "#37 r5");
        let payload = compress(&replay, None).unwrap();
        let notes = payload.rsplit(',').next().unwrap();
        assert!(notes.bytes().all(|byte| BASE64URL.contains(&byte)));
        assert!(payload_matches_replay(&payload, &replay, None));
        // The notes are verified like the game data.
        let mut changed = replay.clone();
        changed.notes[0][34] = "#37 r4".to_owned();
        assert!(!payload_matches_replay(&payload, &changed, None));
        // Without notes, links keep the four-field format.
        changed.notes.clear();
        assert_eq!(compress(&changed, None).unwrap().split(',').count(), 4);
        for length in 0..=7 {
            let bytes = (0..length)
                .map(|byte: u8| byte.wrapping_mul(37).wrapping_add(200))
                .collect::<Vec<u8>>();
            assert_eq!(base64url_decode(&base64url_encode(&bytes)), Some(bytes));
        }
    }

    #[test]
    fn hypothetical_start_is_a_sixth_field_after_possibly_empty_notes() {
        let mut replay =
            HanabiLiveReplay::from_json(include_str!("../tests/fixtures/game-p4v0s1.json"))
                .unwrap();
        // With notes: the same payload plus the count of real actions.
        let plain = compress(&replay, None).unwrap();
        let with_notes = compress(&replay, Some(17)).unwrap();
        assert_eq!(with_notes, format!("{plain},17"));
        assert!(payload_matches_replay(&with_notes, &replay, Some(17)));
        // The count is part of what the check protects.
        assert!(!payload_matches_replay(&with_notes, &replay, Some(16)));
        assert!(!payload_matches_replay(&with_notes, &replay, None));
        assert!(!payload_matches_replay(&plain, &replay, Some(17)));
        // Without notes the notes field stays, empty.
        replay.notes.clear();
        let plain = compress(&replay, None).unwrap();
        let without_notes = compress(&replay, Some(0)).unwrap();
        assert_eq!(without_notes, format!("{plain},,0"));
        assert!(payload_matches_replay(&without_notes, &replay, Some(0)));
        // Hanab Live rejects a count that is not decimal or exceeds the actions.
        let actions = replay.actions.len();
        for bad in [
            String::new(),
            "1a".to_owned(),
            "+1".to_owned(),
            (actions + 1).to_string(),
        ] {
            assert!(!payload_matches_replay(
                &format!("{plain},,{bad}"),
                &replay,
                None
            ));
        }
        assert!(hypothetical_replay_link(&replay, 1, 0).is_err());
        assert!(hypothetical_replay_link(&replay, 1, actions + 2).is_err());
        assert!(
            hypothetical_replay_link(&replay, 18, 18)
                .unwrap()
                .ends_with(",p4v0s1,,17#18")
        );
    }
}
