//! The `replay-link` command. The Hanab Live URL codec itself lives in
//! `hanabi-protocol` and supports standard five-suit games only.

use std::path::PathBuf;

use hanabi_protocol::{ReplayLinkError, hypothetical_replay_link, replay_link};

use crate::{CliError, next_value, parse_value, read_replay};

pub(super) struct Arguments {
    replay: PathBuf,
    turn: usize,
    /// The one-based Hanab Live position from which the actions are a hypothetical.
    hypothetical_turn: Option<usize>,
    markdown: bool,
}

pub(super) fn parse(
    arguments: &mut impl Iterator<Item = String>,
) -> Result<Option<Arguments>, CliError> {
    let path = next_value(arguments, "replay-link replay JSON path")?;
    if path == "--help" || path == "-h" {
        return Ok(None);
    }
    let mut turn = None;
    let mut hypothetical_turn = None;
    let mut markdown = false;
    while let Some(flag) = arguments.next() {
        match flag.as_str() {
            "--turn" => turn = Some(parse_value(&flag, &next_value(arguments, &flag)?)?),
            "--hypothetical-turn" => {
                hypothetical_turn = Some(parse_value(&flag, &next_value(arguments, &flag)?)?);
            }
            "--markdown" => markdown = true,
            "--help" | "-h" => return Ok(None),
            _ => return Err(CliError::Usage(format!("unknown option {flag:?}"))),
        }
    }
    Ok(Some(Arguments {
        replay: path.into(),
        // A hypothetical link opens where the hypothetical starts.
        turn: turn.or(hypothetical_turn).unwrap_or(1),
        hypothetical_turn,
        markdown,
    }))
}

pub(super) fn run(arguments: &Arguments) -> Result<(), CliError> {
    let replay = read_replay(&arguments.replay)?;
    let url = match arguments.hypothetical_turn {
        Some(hypothetical_turn) => {
            hypothetical_replay_link(&replay, arguments.turn, hypothetical_turn)
        }
        None => replay_link(&replay, arguments.turn),
    }
    .map_err(|error| match error {
        ReplayLinkError::TurnOutOfRange { last, .. } => CliError::Usage(format!(
            "replay-link --turn must be between 1 and {last} (Hanab Live numbering)"
        )),
        ReplayLinkError::HypotheticalTurnOutOfRange { last, .. } => CliError::Usage(format!(
            "replay-link --hypothetical-turn must be between 1 and {last} (Hanab Live numbering)"
        )),
        error => CliError::ReplayLink(error),
    })?;
    if arguments.markdown {
        let label = replay
            .seed
            .as_deref()
            .filter(|seed| !seed.is_empty())
            .unwrap_or("Replay");
        println!("[{label}, turn {}]({url})", arguments.turn);
    } else {
        println!("{url}");
    }
    Ok(())
}
