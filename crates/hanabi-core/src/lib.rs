//! Deterministic rules and player-safe observations for standard Hanabi.
//!
//! [`FullState`] is authoritative simulator truth. Code that chooses an action
//! should consume a [`PlayerView`] so hidden card identities cannot leak into a
//! policy or planning algorithm.

mod action;
mod card;
mod ids;
mod public_transition;
mod state;
mod view;

pub use action::{Action, Clue};
pub use card::{Card, Rank, Suit, standard_deck};
pub use ids::{CardId, PlayerId};
pub use public_transition::{finish_public_turn, refunded_clues, status_after_play};
pub use state::{
    EndReason, FullState, GameEvent, GameStatus, HistoryEntry, IDENTITY_COUNT, InvariantViolation,
    MAX_CLUE_TOKENS, MAX_PLAYERS, MAX_SCORE, MAX_STRIKES, MIN_PLAYERS, RuleError,
    STANDARD_DECK_SIZE, SetupError, TurnResult, WorldConstructionError, WorldTemplate, hand_size,
};
pub use view::{
    ClueFacts, ObservedCard, ObservedEvent, ObservedHistoryEntry, PlayerView, card_clue_facts,
    clue_facts_from, last_action, max_reachable_ranks, record_clue_facts,
};
