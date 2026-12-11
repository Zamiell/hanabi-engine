use core::fmt;

use hanabi_core::{
    Action, Card, CardId, Clue, FullState, GameStatus, PlayerId, Rank, RuleError, SetupError, Suit,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A game in Hanab Live's replay format: the JSON that the site exports and
/// imports, as in its `ReplayGame` type.
///
/// Parsing accepts the current format (`playerNames`, tagged actions such as
/// `{"type": "play", "order": 7}`, and `variantRecipe`) and the legacy one
/// (`players`, numeric actions such as `{"type": 0, "target": 7}`, and
/// `variant`). Serializing writes the current format, which Hanab Live can
/// import.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HanabiLiveReplay {
    pub seed: Option<String>,
    pub players: Vec<String>,
    pub deck: Vec<HanabiLiveCard>,
    pub actions: Vec<HanabiLiveAction>,
    pub options: Option<HanabiLiveOptions>,
    /// Each player's card notes, indexed by card order. Annotations only:
    /// they never change the game.
    pub notes: Vec<Vec<String>>,
}

impl<'de> Deserialize<'de> for HanabiLiveReplay {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct WireReplay {
            #[serde(alias = "playerNames")]
            players: Option<Vec<String>>,
            deck: Option<Vec<HanabiLiveCard>>,
            seed: Option<String>,
            #[serde(default)]
            actions: Vec<HanabiLiveAction>,
            options: Option<HanabiLiveOptions>,
            #[serde(default)]
            notes: Vec<Vec<String>>,
        }
        let wire = WireReplay::deserialize(deserializer)?;
        let players = if let Some(players) = wire.players {
            players
        } else {
            let seed = wire.seed.as_deref().ok_or_else(|| {
                serde::de::Error::custom("replay requires players when no seed is provided")
            })?;
            let count =
                crate::seed::player_count_from_seed(seed).map_err(serde::de::Error::custom)?;
            default_player_names(count)
        };
        // Explicit decks remain authoritative, including custom/edited deals
        // whose original seed is still present as descriptive metadata.
        let deck = if let Some(deck) = wire.deck {
            deck
        } else {
            if wire
                .options
                .as_ref()
                .is_some_and(|options| options.variant != NO_VARIANT)
            {
                return Err(serde::de::Error::custom(
                    "seed generation only supports No Variant",
                ));
            }
            let seed = wire
                .seed
                .as_deref()
                .ok_or_else(|| serde::de::Error::custom("replay requires a deck or seed"))?;
            crate::seed::deck_from_seed(seed, players.len()).map_err(serde::de::Error::custom)?
        };
        Ok(Self {
            seed: wire.seed,
            players,
            deck,
            actions: wire.actions,
            options: wire.options,
            notes: wire.notes,
        })
    }
}

/// Hanab Live's names for the players of an imported game without names.
const DEFAULT_PLAYER_NAMES: [&str; 5] = ["Alice", "Bob", "Cathy", "Donald", "Emily"];

fn default_player_names(count: usize) -> Vec<String> {
    DEFAULT_PLAYER_NAMES[..count.min(DEFAULT_PLAYER_NAMES.len())]
        .iter()
        .map(|name| (*name).to_owned())
        .collect()
}

impl Serialize for HanabiLiveReplay {
    /// Writes Hanab Live's current replay format. A seed stands in for the
    /// deck and for default player names whenever it determines them.
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;

        let standard = self
            .options
            .as_ref()
            .is_none_or(|options| options.variant == NO_VARIANT);
        let seed_players = self
            .seed
            .as_deref()
            .and_then(|seed| crate::seed::player_count_from_seed(seed).ok());
        let seed_deck = self
            .seed
            .as_deref()
            .filter(|_| standard)
            .and_then(|seed| crate::seed::deck_from_seed(seed, self.players.len()).ok());
        let implied_players = seed_players == Some(self.players.len())
            && self.players == default_player_names(self.players.len());
        let implied_deck = seed_deck.as_ref() == Some(&self.deck);
        let has_notes = self.notes.iter().flatten().any(|note| !note.is_empty());

        let mut map = serializer.serialize_map(None)?;
        if let Some(seed) = &self.seed {
            map.serialize_entry("seed", seed)?;
        }
        if !implied_players {
            map.serialize_entry("playerNames", &self.players)?;
        }
        if !implied_deck {
            map.serialize_entry("deck", &self.deck)?;
        }
        if let Some(options) = self.options.as_ref().filter(|_| !standard) {
            map.serialize_entry("options", options)?;
        }
        map.serialize_entry("actions", &self.actions)?;
        if has_notes {
            map.serialize_entry("notes", &self.notes)?;
        }
        map.end()
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HanabiLiveCard {
    pub suit_index: u8,
    pub rank: u8,
}

/// A replay action, kept in the numeric form of Hanab Live's legacy format:
/// a play or discard targets a card order, a clue targets a player and its
/// value is a suit index or rank, and a game over targets the player who
/// ended the game and its value is the legacy end-condition code.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HanabiLiveAction {
    pub action_type: HanabiLiveActionType,
    pub target: usize,
    pub value: u8,
}

impl From<Action> for HanabiLiveAction {
    fn from(action: Action) -> Self {
        let (action_type, target, value) = match action {
            Action::Play(card) => (HanabiLiveActionType::Play, card.index(), 0),
            Action::Discard(card) => (HanabiLiveActionType::Discard, card.index(), 0),
            Action::Clue {
                target,
                clue: Clue::Suit(suit),
            } => (
                HanabiLiveActionType::SuitClue,
                target.index(),
                u8::try_from(suit.index()).expect("standard suit indexes fit in u8"),
            ),
            Action::Clue {
                target,
                clue: Clue::Rank(rank),
            } => (
                HanabiLiveActionType::RankClue,
                target.index(),
                rank.number(),
            ),
        };
        Self {
            action_type,
            target,
            value,
        }
    }
}

/// Hanab Live's end conditions, by their legacy numeric codes.
const END_CONDITIONS: [(u8, &str); 8] = [
    (1, "normal"),
    (2, "strikeout"),
    (3, "timeout"),
    (4, "terminatedByPlayer"),
    (6, "idleTimeout"),
    (8, "allOrNothingFail"),
    (9, "allOrNothingSoftlock"),
    (10, "terminatedByVote"),
];

/// An action in Hanab Live's current replay format.
#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum CurrentAction {
    Play {
        order: usize,
    },
    Discard {
        order: usize,
    },
    #[serde(rename_all = "camelCase")]
    Clue {
        receiver_index: usize,
        clue: CurrentClue,
    },
    #[serde(rename_all = "camelCase")]
    GameOver {
        end_condition: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        player_index: Option<usize>,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum CurrentClue {
    Color { color: u8 },
    Rank { rank: u8 },
}

impl Serialize for HanabiLiveAction {
    /// Writes the action in Hanab Live's current replay format.
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let action = match self.action_type {
            HanabiLiveActionType::Play => CurrentAction::Play { order: self.target },
            HanabiLiveActionType::Discard => CurrentAction::Discard { order: self.target },
            HanabiLiveActionType::SuitClue => CurrentAction::Clue {
                receiver_index: self.target,
                clue: CurrentClue::Color { color: self.value },
            },
            HanabiLiveActionType::RankClue => CurrentAction::Clue {
                receiver_index: self.target,
                clue: CurrentClue::Rank { rank: self.value },
            },
            HanabiLiveActionType::GameOver => {
                let end_condition = END_CONDITIONS
                    .iter()
                    .find(|(code, _)| *code == self.value)
                    .map_or("normal", |(_, name)| name);
                // Hanab Live names no player for a game that ends by a vote
                // or for being idle.
                let named = !matches!(end_condition, "terminatedByVote" | "idleTimeout");
                CurrentAction::GameOver {
                    end_condition: end_condition.to_owned(),
                    player_index: named.then_some(self.target),
                }
            }
            HanabiLiveActionType::Unknown(code) => {
                return Err(serde::ser::Error::custom(format!(
                    "unknown Hanabi Live action type: {code}"
                )));
            }
        };
        action.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for HanabiLiveAction {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct LegacyAction {
            #[serde(rename = "type")]
            action_type: HanabiLiveActionType,
            target: usize,
            #[serde(default)]
            value: u8,
        }

        #[derive(Deserialize)]
        #[serde(untagged)]
        enum WireAction {
            Legacy(LegacyAction),
            Current(CurrentAction),
        }

        let action = match WireAction::deserialize(deserializer).map_err(|_| {
            serde::de::Error::custom(
                "expected a Hanab Live action, such as {\"type\": \"play\", \"order\": 0} \
                 or the legacy {\"type\": 0, \"target\": 0}",
            )
        })? {
            WireAction::Legacy(action) => Self {
                action_type: action.action_type,
                target: action.target,
                value: action.value,
            },
            WireAction::Current(CurrentAction::Play { order }) => Self {
                action_type: HanabiLiveActionType::Play,
                target: order,
                value: 0,
            },
            WireAction::Current(CurrentAction::Discard { order }) => Self {
                action_type: HanabiLiveActionType::Discard,
                target: order,
                value: 0,
            },
            WireAction::Current(CurrentAction::Clue {
                receiver_index,
                clue,
            }) => {
                let (action_type, value) = match clue {
                    CurrentClue::Color { color } => (HanabiLiveActionType::SuitClue, color),
                    CurrentClue::Rank { rank } => (HanabiLiveActionType::RankClue, rank),
                };
                Self {
                    action_type,
                    target: receiver_index,
                    value,
                }
            }
            WireAction::Current(CurrentAction::GameOver {
                end_condition,
                player_index,
            }) => {
                let value = END_CONDITIONS
                    .iter()
                    .find(|(_, name)| *name == end_condition)
                    .map(|(code, _)| *code)
                    .ok_or_else(|| {
                        serde::de::Error::custom(format!(
                            "unknown Hanab Live end condition: {end_condition}"
                        ))
                    })?;
                Self {
                    action_type: HanabiLiveActionType::GameOver,
                    target: player_index.unwrap_or(0),
                    value,
                }
            }
        };
        Ok(action)
    }
}

/// Numeric action discriminant used by Hanabi Live replay and action payloads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HanabiLiveActionType {
    Play,
    Discard,
    SuitClue,
    RankClue,
    GameOver,
    /// Retained until semantic validation so callers receive a precise
    /// unsupported-action error rather than a generic JSON error.
    Unknown(u8),
}

impl HanabiLiveActionType {
    #[must_use]
    pub const fn from_code(code: u8) -> Self {
        match code {
            0 => Self::Play,
            1 => Self::Discard,
            2 => Self::SuitClue,
            3 => Self::RankClue,
            4 => Self::GameOver,
            other => Self::Unknown(other),
        }
    }

    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::Play => 0,
            Self::Discard => 1,
            Self::SuitClue => 2,
            Self::RankClue => 3,
            Self::GameOver => 4,
            Self::Unknown(code) => code,
        }
    }
}

impl Serialize for HanabiLiveActionType {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u8(self.code())
    }
}

impl<'de> Deserialize<'de> for HanabiLiveActionType {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        u8::deserialize(deserializer).map(Self::from_code)
    }
}

const NO_VARIANT: &str = "No Variant";
/// Hanab Live's recipe for No Variant, the only variant that the engine plays.
const NO_VARIANT_RECIPE: &str = "r-y-g-b-p";

/// A replay's game options. Hanab Live now names a variant by its recipe
/// (`variantRecipe`); legacy replays name it (`variant`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HanabiLiveOptions {
    /// The variant's name, or its recipe when the engine does not know the
    /// name.
    pub variant: String,
}

impl Serialize for HanabiLiveOptions {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;

        let recipe = if self.variant == NO_VARIANT {
            NO_VARIANT_RECIPE
        } else {
            &self.variant
        };
        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry("variantRecipe", recipe)?;
        map.end()
    }
}

impl<'de> Deserialize<'de> for HanabiLiveOptions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct WireOptions {
            variant: Option<String>,
            variant_recipe: Option<String>,
        }

        let wire = WireOptions::deserialize(deserializer)?;
        let variant = match (wire.variant, wire.variant_recipe) {
            (Some(variant), _) => variant,
            (None, Some(recipe)) if recipe == NO_VARIANT_RECIPE => NO_VARIANT.to_owned(),
            (None, Some(recipe)) => recipe,
            (None, None) => NO_VARIANT.to_owned(),
        };
        Ok(Self { variant })
    }
}

impl HanabiLiveReplay {
    /// Parses a Hanab Live replay in its current or legacy format.
    ///
    /// # Errors
    ///
    /// Returns [`ReplayError::Json`] if the JSON does not match the export
    /// schema.
    pub fn from_json(json: &str) -> Result<Self, ReplayError> {
        serde_json::from_str(json).map_err(ReplayError::Json)
    }

    /// Writes the replay in Hanab Live's current format, which its JSON
    /// import accepts.
    ///
    /// # Errors
    ///
    /// Returns [`ReplayError::Json`] if an action has an unknown type.
    pub fn to_json(&self) -> Result<String, ReplayError> {
        serde_json::to_string(self).map_err(ReplayError::Json)
    }

    /// Replays standard five-color actions through `hanabi-core`.
    ///
    /// Both current exports and legacy fixtures without an `options` object
    /// are accepted. A missing variant is interpreted as `No Variant`.
    ///
    /// # Errors
    ///
    /// Returns [`ReplayError`] for unsupported variants or values, malformed
    /// decks, illegal actions, or an external game-over action that occurs
    /// before the rules engine reaches a terminal state.
    pub fn replay(&self) -> Result<FullState, ReplayError> {
        let mut state = self.initial_state()?;

        for (turn, action) in self.actions.iter().enumerate() {
            if action.action_type == HanabiLiveActionType::GameOver {
                if state.status() == GameStatus::InProgress {
                    return Err(ReplayError::ExternalGameOver { turn });
                }
                break;
            }

            let engine_action = action_from_live(action)?;
            state
                .apply(engine_action)
                .map_err(|source| ReplayError::IllegalAction { turn, source })?;
        }
        Ok(state)
    }

    /// Replays exactly `turn` game actions and returns the position before the
    /// next action. Turn zero is the initial deal.
    ///
    /// Unlike [`Self::replay`], this intentionally does not validate actions
    /// after the requested prefix. This allows analysis of an otherwise
    /// incomplete or subsequently malformed replay.
    ///
    /// # Errors
    ///
    /// Returns [`ReplayError`] for invalid setup or prefix actions, or
    /// [`ReplayError::TurnOutOfRange`] if the replay ends before `turn`.
    pub fn state_at_turn(&self, turn: u32) -> Result<FullState, ReplayError> {
        let mut state = self.initial_state()?;
        if turn == 0 {
            return Ok(state);
        }

        for (action_index, action) in self.actions.iter().enumerate() {
            if action.action_type == HanabiLiveActionType::GameOver {
                if state.status() == GameStatus::InProgress {
                    return Err(ReplayError::ExternalGameOver { turn: action_index });
                }
                break;
            }

            let engine_action = action_from_live(action)?;
            state
                .apply(engine_action)
                .map_err(|source| ReplayError::IllegalAction {
                    turn: action_index,
                    source,
                })?;
            if state.turn() == turn {
                return Ok(state);
            }
        }

        Err(ReplayError::TurnOutOfRange {
            requested: turn,
            available: state.turn(),
        })
    }

    fn initial_state(&self) -> Result<FullState, ReplayError> {
        if let Some(options) = &self.options {
            if options.variant != NO_VARIANT {
                return Err(ReplayError::UnsupportedVariant(options.variant.clone()));
            }
        }

        let player_count = u8::try_from(self.players.len())
            .map_err(|_| ReplayError::InvalidPlayerCount(self.players.len()))?;
        let deck = self
            .deck
            .iter()
            .copied()
            .map(card_from_live)
            .collect::<Result<Vec<_>, _>>()?;
        FullState::new_standard(player_count, deck).map_err(ReplayError::Setup)
    }
}

fn card_from_live(card: HanabiLiveCard) -> Result<Card, ReplayError> {
    Ok(Card::new(
        suit_from_index(card.suit_index)?,
        rank_from_number(card.rank)?,
    ))
}

fn action_from_live(action: &HanabiLiveAction) -> Result<Action, ReplayError> {
    match action.action_type {
        HanabiLiveActionType::Play => Ok(Action::Play(CardId::new(action.target))),
        HanabiLiveActionType::Discard => Ok(Action::Discard(CardId::new(action.target))),
        HanabiLiveActionType::SuitClue => Ok(Action::Clue {
            target: player_from_target(action.target)?,
            clue: Clue::Suit(suit_from_index(action.value)?),
        }),
        HanabiLiveActionType::RankClue => Ok(Action::Clue {
            target: player_from_target(action.target)?,
            clue: Clue::Rank(rank_from_number(action.value)?),
        }),
        HanabiLiveActionType::GameOver => unreachable!("game-over actions are handled by replay"),
        HanabiLiveActionType::Unknown(other) => Err(ReplayError::UnknownActionType(other)),
    }
}

fn player_from_target(target: usize) -> Result<PlayerId, ReplayError> {
    u8::try_from(target)
        .map(PlayerId::new)
        .map_err(|_| ReplayError::InvalidPlayerTarget(target))
}

fn suit_from_index(index: u8) -> Result<Suit, ReplayError> {
    match index {
        0 => Ok(Suit::Red),
        1 => Ok(Suit::Yellow),
        2 => Ok(Suit::Green),
        3 => Ok(Suit::Blue),
        4 => Ok(Suit::Purple),
        _ => Err(ReplayError::InvalidSuit(index)),
    }
}

fn rank_from_number(rank: u8) -> Result<Rank, ReplayError> {
    match rank {
        1 => Ok(Rank::One),
        2 => Ok(Rank::Two),
        3 => Ok(Rank::Three),
        4 => Ok(Rank::Four),
        5 => Ok(Rank::Five),
        _ => Err(ReplayError::InvalidRank(rank)),
    }
}

#[derive(Debug)]
pub enum ReplayError {
    Json(serde_json::Error),
    UnsupportedVariant(String),
    InvalidPlayerCount(usize),
    InvalidPlayerTarget(usize),
    InvalidSuit(u8),
    InvalidRank(u8),
    UnknownActionType(u8),
    Setup(SetupError),
    IllegalAction { turn: usize, source: RuleError },
    ExternalGameOver { turn: usize },
    TurnOutOfRange { requested: u32, available: u32 },
}

impl fmt::Display for ReplayError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(error) => write!(formatter, "invalid Hanabi Live JSON: {error}"),
            Self::UnsupportedVariant(variant) => {
                write!(formatter, "unsupported Hanabi Live variant: {variant}")
            }
            Self::InvalidPlayerCount(count) => write!(formatter, "invalid player count: {count}"),
            Self::InvalidPlayerTarget(target) => {
                write!(formatter, "invalid player target: {target}")
            }
            Self::InvalidSuit(suit) => write!(formatter, "invalid standard suit index: {suit}"),
            Self::InvalidRank(rank) => write!(formatter, "invalid standard rank: {rank}"),
            Self::UnknownActionType(action) => {
                write!(formatter, "unknown Hanabi Live action type: {action}")
            }
            Self::Setup(error) => write!(formatter, "could not set up replay: {error}"),
            Self::IllegalAction { turn, source } => {
                write!(formatter, "illegal replay action at turn {turn}: {source}")
            }
            Self::ExternalGameOver { turn } => write!(
                formatter,
                "external game-over action at turn {turn} is not a standard rules ending"
            ),
            Self::TurnOutOfRange {
                requested,
                available,
            } => write!(
                formatter,
                "requested turn {requested}, but the replay contains only {available} game turns"
            ),
        }
    }
}

impl std::error::Error for ReplayError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(error) => Some(error),
            Self::Setup(error) => Some(error),
            Self::IllegalAction { source, .. } => Some(source),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_types_round_trip_as_numeric_wire_values() {
        assert_eq!(
            serde_json::to_string(&HanabiLiveActionType::SuitClue).unwrap(),
            "2"
        );
        assert_eq!(
            serde_json::from_str::<HanabiLiveActionType>("9").unwrap(),
            HanabiLiveActionType::Unknown(9)
        );
        let action = HanabiLiveAction {
            action_type: HanabiLiveActionType::Unknown(9),
            target: 0,
            value: 0,
        };
        assert!(matches!(
            action_from_live(&action),
            Err(ReplayError::UnknownActionType(9))
        ));
    }

    #[test]
    fn current_and_legacy_formats_parse_alike() {
        let current = HanabiLiveReplay::from_json(
            r#"{"seed": "p3v0s1", "playerNames": ["A", "B", "C"],
                "options": {"variantRecipe": "r-y-g-b-p"},
                "actions": [
                    {"type": "clue", "receiverIndex": 1, "clue": {"type": "color", "color": 4}},
                    {"type": "clue", "receiverIndex": 2, "clue": {"type": "rank", "rank": 5}},
                    {"type": "play", "order": 3},
                    {"type": "discard", "order": 9},
                    {"type": "gameOver", "endCondition": "strikeout", "playerIndex": 1}
                ]}"#,
        )
        .unwrap();
        let legacy = HanabiLiveReplay::from_json(
            r#"{"seed": "p3v0s1", "players": ["A", "B", "C"],
                "options": {"variant": "No Variant"},
                "actions": [
                    {"type": 2, "target": 1, "value": 4},
                    {"type": 3, "target": 2, "value": 5},
                    {"type": 0, "target": 3},
                    {"type": 1, "target": 9},
                    {"type": 4, "target": 1, "value": 2}
                ]}"#,
        )
        .unwrap();
        assert_eq!(current, legacy);
    }

    #[test]
    fn writes_the_current_format_and_leaves_out_what_the_seed_implies() {
        let legacy = HanabiLiveReplay::from_json(
            r#"{"seed": "p2v0s1", "players": ["Alice", "Bob"],
                "options": {"variant": "No Variant"}, "notes": [[""], []],
                "actions": [{"type": 3, "target": 1, "value": 1},
                            {"type": 4, "target": 0, "value": 10}]}"#,
        )
        .unwrap();
        let written: serde_json::Value = serde_json::from_str(&legacy.to_json().unwrap()).unwrap();
        assert_eq!(
            written,
            serde_json::json!({
                "seed": "p2v0s1",
                "actions": [
                    {"type": "clue", "receiverIndex": 1, "clue": {"type": "rank", "rank": 1}},
                    {"type": "gameOver", "endCondition": "terminatedByVote"}
                ]
            })
        );
        let reread = HanabiLiveReplay::from_json(&legacy.to_json().unwrap()).unwrap();
        assert_eq!(
            (&reread.players, &reread.deck, &reread.actions),
            (&legacy.players, &legacy.deck, &legacy.actions)
        );
        assert_eq!(reread.to_json().unwrap(), legacy.to_json().unwrap());
    }

    #[test]
    fn writes_names_and_a_deck_that_the_seed_does_not_imply() {
        let named = HanabiLiveReplay::from_json(
            r#"{"seed": "p2v0s1", "playerNames": ["James", "Guest"], "actions": []}"#,
        )
        .unwrap();
        let mut edited = named.clone();
        edited.deck.swap(0, 1);
        for replay in [named, edited] {
            let written: serde_json::Value =
                serde_json::from_str(&replay.to_json().unwrap()).unwrap();
            assert_eq!(
                written["playerNames"],
                serde_json::json!(["James", "Guest"])
            );
            assert_eq!(
                written.get("deck").is_some(),
                replay.deck != crate::seed::deck_from_seed("p2v0s1", 2).unwrap()
            );
            assert_eq!(
                HanabiLiveReplay::from_json(&replay.to_json().unwrap()).unwrap(),
                replay
            );
        }
    }

    #[test]
    fn other_variant_recipes_are_kept_and_rejected_when_replayed() {
        let replay = HanabiLiveReplay::from_json(
            r#"{"playerNames": ["A", "B"], "deck": [], "options": {"variantRecipe": "r-y-g-b-p-k"}, "actions": []}"#,
        )
        .unwrap();
        assert!(matches!(
            replay.replay(),
            Err(ReplayError::UnsupportedVariant(recipe)) if recipe == "r-y-g-b-p-k"
        ));
        let written: serde_json::Value = serde_json::from_str(&replay.to_json().unwrap()).unwrap();
        assert_eq!(
            written["options"],
            serde_json::json!({"variantRecipe": "r-y-g-b-p-k"})
        );
    }
}
