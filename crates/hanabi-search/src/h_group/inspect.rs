//! One player's convention reading of a position, as plain text.
//!
//! This is a diagnostic view of the reducer's state. It exists so that a
//! question such as "why does Cathy not read a Finesse here?" can be answered
//! from the command line (`hanabi-engine inspect`) instead of with a temporary
//! test that prints internal state.

use std::fmt::Write as _;

use hanabi_core::{Card, CardId, PlayerId, PlayerView};

use super::{
    decision::infer_h_group_from_replay,
    model::{HGroupInferences, HGroupState, PerspectiveDepth},
    perspective::PerspectiveProjector,
    replay_h_group,
};
use crate::{HGroupProfile, IdentitySet, LogicalDeductions};

fn short(card: Card) -> String {
    let suit = card.suit.to_string();
    format!(
        "{}{}",
        suit.chars().next().unwrap_or('?'),
        card.rank.number()
    )
}

fn identities(set: IdentitySet) -> String {
    if set.len() > 12 {
        return format!("{} identities", set.len());
    }
    set.iter().map(short).collect::<Vec<_>>().join(" ")
}

fn cards(ids: &[CardId]) -> String {
    ids.iter()
        .map(|card| card.index().to_string())
        .collect::<Vec<_>>()
        .join(",")
}

/// Describes how `view`'s observer reads the position.
///
/// With `modelled`, describes instead how the observer believes that player
/// reads it. The observer's own cards are hidden in that model, as they are
/// in every forecast made from the observer's seat.
///
/// Card numbers are deck orders, as in tests and other tool output. Returns
/// `None` when the view is inconsistent or the model cannot be built.
#[must_use]
pub fn describe_reading(
    view: &PlayerView,
    profile: HGroupProfile,
    modelled: Option<PlayerId>,
) -> Option<String> {
    let (deductions, replay) = match modelled {
        Some(player) if player != view.observer => PerspectiveProjector::new(view, profile)
            .project(player, PerspectiveDepth::NestedRecipients)?,
        _ => {
            let deductions = LogicalDeductions::new(view.clone()).ok()?;
            let replay = replay_h_group(&deductions, profile);
            (deductions, replay)
        }
    };
    let seen = deductions.view();
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Reader: player {}{}; turn {}; to move: player {}; clue tokens {}",
        seen.observer.index(),
        if seen.observer == view.observer {
            String::new()
        } else {
            format!(" as modelled by player {}", view.observer.index())
        },
        seen.turn,
        seen.current_player.index(),
        seen.clue_tokens,
    );
    let _ = writeln!(
        out,
        "Stacks [r,y,g,b,p]: {:?}",
        seen.play_stacks.iter().map(Vec::len).collect::<Vec<_>>()
    );
    write_hands(&mut out, seen);
    write_clues(&mut out, &replay);
    write_signals_and_connections(&mut out, &replay);
    let inferred = infer_h_group_from_replay(&deductions, replay, profile);
    write_notes(&mut out, &inferred);
    Some(out)
}

fn write_hands(out: &mut String, seen: &PlayerView) {
    let _ = writeln!(out, "Hands (slot 1 first; ? = hidden from this reader):");
    for (player, hand) in seen.hands.iter().enumerate() {
        let row = hand
            .iter()
            .rev()
            .map(|card| {
                format!(
                    "[{}] {}",
                    card.id.index(),
                    card.identity.map_or_else(|| "?".to_owned(), short)
                )
            })
            .collect::<Vec<_>>()
            .join("  ");
        let _ = writeln!(out, "  player {player}: {row}");
    }
}

fn write_clues(out: &mut String, replay: &HGroupState) {
    let _ = writeln!(out, "Clues as read:");
    for clue in &replay.clues {
        let _ = writeln!(
            out,
            "  turn {}: player {} -> player {} {:?}; kind {:?}; focus [{}]; play as {}; save as {}",
            clue.turn,
            clue.giver.index(),
            clue.target.index(),
            clue.clue,
            clue.kind,
            clue.focus.index(),
            identities(clue.play_identities),
            identities(clue.save_identities),
        );
        for hypothesis in &clue.hypotheses {
            let steps = hypothesis
                .connection_steps
                .iter()
                .map(|step| {
                    format!(
                        "{:?} player {} [{}] as {}",
                        step.kind,
                        step.actor.index(),
                        cards(&step.cards),
                        short(step.expected)
                    )
                })
                .collect::<Vec<_>>();
            let _ = writeln!(
                out,
                "    if focus is {}: {}{}{}",
                short(hypothesis.focus_identity),
                if steps.is_empty() {
                    "no connectors".to_owned()
                } else {
                    steps.join(", then ")
                },
                if hypothesis.loaded { "; loaded" } else { "" },
                if hypothesis.required_fix.is_some() {
                    "; needs a Fix"
                } else {
                    ""
                },
            );
        }
    }
}

fn write_signals_and_connections(out: &mut String, replay: &HGroupState) {
    let _ = writeln!(out, "Signals:");
    for signal in replay.signals.iter() {
        let _ = writeln!(
            out,
            "  turn {}: {:?} by player {}{} cards [{}]{}",
            signal.turn,
            signal.kind,
            signal.actor.index(),
            signal.target.map_or_else(String::new, |target| format!(
                " to player {}",
                target.index()
            )),
            cards(&signal.cards),
            signal
                .identity
                .map_or_else(String::new, |identity| format!(" as {}", short(identity))),
        );
    }

    let _ = writeln!(out, "Pending connections:");
    for connection in replay.pending_connections.iter() {
        let _ = writeln!(
            out,
            "  {:?} player {} [{}] as {} for focus [{}] ({}); {}",
            connection.kind,
            connection.actor.index(),
            cards(&connection.cards),
            short(connection.expected),
            connection.focus.index(),
            short(connection.focus_identity),
            if replay.pending_connections.is_active(connection) {
                "due"
            } else {
                "queued"
            },
        );
    }
    let forced = replay
        .cards
        .forced_playable
        .iter()
        .copied()
        .collect::<Vec<_>>();
    let _ = writeln!(out, "Forced plays: [{}]", cards(&forced));
}

fn write_notes(out: &mut String, inferred: &HGroupInferences) {
    let _ = writeln!(out, "Reader's own cards:");
    for note in &inferred.cards {
        let _ = writeln!(
            out,
            "  [{}] {}{}{}{}{}",
            note.card.index(),
            identities(note.identities),
            note.promised_identity
                .map_or_else(String::new, |identity| format!(
                    "; promised {}",
                    short(identity)
                )),
            if note.finessed { "; finessed" } else { "" },
            if note.saved { "; saved" } else { "" },
            note.play_obligation
                .map_or_else(String::new, |obligation| format!(
                    "; must play ({obligation:?})"
                )),
        );
    }
    let _ = writeln!(out, "Playable now: [{}]", cards(&inferred.playable_now));
    let _ = writeln!(out, "Discard now: [{}]", cards(&inferred.discard_now));
    let _ = writeln!(
        out,
        "Chops by player: {:?}",
        inferred
            .chops
            .iter()
            .map(|chop| chop.map(CardId::index))
            .collect::<Vec<_>>()
    );
    let _ = writeln!(out, "Chop-moved: [{}]", cards(&inferred.chop_moved));
    let _ = writeln!(
        out,
        "Gotten without a clue: [{}]",
        cards(&inferred.invisibly_clued)
    );
}
