use core::fmt;
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::ExitCode,
    str::FromStr,
    time::Instant,
};

use hanabi_core::{Action, CardId, FullState, PlayerId, PlayerView};
use hanabi_protocol::{HanabiLiveReplay, ReplayError, ReplayLinkError};
use hanabi_search::{
    AnalyzePositionError, HGroupProfile, PlannerConfig, PlanningObjective, SupportedConvention,
    WorldCount, analyze_position,
};

mod explain;
mod json;
mod live_action;
mod narrative;
mod replay_link;

const DEFAULT_EXACT_WORLD_LIMIT: u64 = 4_096;
const DEFAULT_EXACT_NODE_LIMIT: u64 = 50_000;
/// The engine's per-move ceiling, also the default. The browser build cannot
/// stop at a deadline (see `MAX_MOVE_TIME` in `hanabi-search`), so there an
/// analysis may run to completion.
const MAX_MOVE_TIME_MS: u64 = if cfg!(target_family = "wasm") {
    1_800_000
} else {
    120_000
};

/// The Hanab Live position `#N` that shows the board after `turn` completed
/// actions (`#1` is the initial deal).
const fn live_position(turn: u32) -> u32 {
    turn + 1
}

/// The Hanab Live label of the move made from the position after `turn`
/// completed actions: a move is labelled by the position that first shows its
/// result.
const fn live_move(turn: u32) -> u32 {
    turn + 2
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            if matches!(error, CliError::Usage(_)) {
                eprintln!();
                print_usage_to_stderr();
            }
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), CliError> {
    let Some(command) = parse_arguments()? else {
        print_usage();
        return Ok(());
    };

    match command {
        Command::Analyze(arguments) => run_analyze(&arguments),
        Command::Inspect(arguments) => run_inspect(&arguments),
        Command::LiveAction(arguments) => live_action::run(&arguments),
        Command::LiveSession(arguments) => live_action::run_session(&arguments),
        Command::ReplayLink(arguments) => replay_link::run(&arguments),
        Command::ProtocolInfo => {
            println!(
                "{}",
                serde_json::json!({
                    "protocol": "hanabi-live-session", "version": 1,
                    "capabilities": ["planning-details", "exact-budgets"],
                })
            );
            Ok(())
        }
    }
}

fn run_analyze(arguments: &AnalyzeArguments) -> Result<(), CliError> {
    let replay = read_replay(&arguments.replay)?;
    let state = replay
        .state_at_turn(arguments.turn)
        .map_err(CliError::Replay)?;
    if state.is_terminal() {
        return Err(CliError::TerminalPosition(arguments.turn));
    }

    let actor = state.current_player();
    let view = state
        .view_for(actor)
        .ok_or(CliError::InvalidCurrentPlayer)?;
    if arguments.explain {
        return explain::run(arguments, &replay, &view);
    }
    print_position(&replay, &state, &view);
    println!("Convention: {}", arguments.planning.convention);
    println!("Objective: {}", arguments.planning.objective);
    if let Some(revision) = arguments.planning.convention.ruleset_revision() {
        println!("Convention ruleset revision: {revision}");
    }
    analyze_planner(arguments, &view, &replay.players)
}

/// Prints one player's H-Group reading of a replay position. With
/// `--modelled-by`, prints that player's model of the reader instead, which is
/// what a forecast from the modelling player's seat uses.
fn run_inspect(arguments: &InspectArguments) -> Result<(), CliError> {
    let replay = read_replay(&arguments.replay)?;
    let state = replay
        .state_at_turn(arguments.turn)
        .map_err(CliError::Replay)?;
    let seat = |name: &str| {
        replay
            .players
            .iter()
            .position(|player| player.eq_ignore_ascii_case(name))
            .or_else(|| {
                name.parse()
                    .ok()
                    .filter(|index| *index < replay.players.len())
            })
            .map(PlayerId::from_index)
            .ok_or_else(|| CliError::Usage(format!("unknown player {name:?}")))
    };
    let reader = seat(&arguments.reader)?;
    let (viewer, modelled) = match &arguments.modelled_by {
        Some(name) => (seat(name)?, Some(reader)),
        None => (reader, None),
    };
    let view = state
        .view_for(viewer)
        .ok_or(CliError::InvalidCurrentPlayer)?;
    for (index, name) in replay.players.iter().enumerate() {
        println!("player {index} = {name}");
    }
    let report = hanabi_search::describe_reading(&view, HGroupProfile::Max, modelled)
        .ok_or(CliError::Reading)?;
    print!("{report}");
    Ok(())
}

fn analyze_planner(
    arguments: &AnalyzeArguments,
    view: &PlayerView,
    players: &[String],
) -> Result<(), CliError> {
    let started = Instant::now();
    let planning = &arguments.planning;
    let analysis = analyze_position(view, planning.convention, planning.planner_config())
        .map_err(CliError::AnalyzePosition)?;
    let result = analysis.planner;
    let (world_prefix, worlds) = match result.world_count {
        WorldCount::Exact(worlds) => ("", worlds),
        WorldCount::LowerBound(worlds) => (">=", worlds),
    };
    println!(
        "Planning: {} {:?} planner, {}{} consistent worlds",
        if result.budget_exhausted {
            "budgeted"
        } else {
            "deterministic"
        },
        result.phase,
        world_prefix,
        worlds,
    );
    println!(
        "Elapsed: {:.3}s; exact nodes: {}",
        started.elapsed().as_secs_f64(),
        result.exact_nodes
    );
    if result.budget_exhausted {
        println!("Move time budget exhausted: best-so-far move; optimality not established.");
    }
    println!();
    for evaluation in result.root_actions {
        let marker = if evaluation.action == result.best_action {
            '*'
        } else {
            ' '
        };
        if let Some(exact) = evaluation.exact {
            println!(
                "{marker}  {:<42} perfect {:>6.2}%  score {:>6.3}  strikeout {:>6.2}%",
                action_label(view, players, evaluation.action),
                exact.perfect_rate() * 100.0,
                exact.expected_score(),
                exact.strikeout_rate() * 100.0,
            );
        } else if !evaluation.projection_evaluated {
            println!(
                "{marker}  {:<42} projection not evaluated",
                action_label(view, players, evaluation.action)
            );
        } else {
            println!(
                "{marker}  {:<42} priority {:>6.2}  playable {}  critical {}  new {}  line {}/+{}",
                action_label(view, players, evaluation.action),
                evaluation.preference.within_category(),
                evaluation.immediately_playable_touched,
                evaluation.critical_touched,
                evaluation.newly_touched,
                evaluation.symbolic_line.actions,
                evaluation.symbolic_line.score_gain,
            );
        }
    }
    Ok(())
}

/// Reads a replay file, or standard input when the path is `-` (as the
/// browser build does, which has no file system).
fn read_replay(path: &Path) -> Result<HanabiLiveReplay, CliError> {
    let read = if path == Path::new("-") {
        io::read_to_string(io::stdin())
    } else {
        fs::read_to_string(path)
    };
    let json = read.map_err(|source| CliError::ReadReplay {
        path: path.to_path_buf(),
        source,
    })?;
    HanabiLiveReplay::from_json(&json).map_err(CliError::Replay)
}

fn print_position(replay: &HanabiLiveReplay, state: &FullState, view: &PlayerView) {
    let actor = state.current_player();
    let actor_name = replay
        .players
        .get(actor.index())
        .map_or("<unknown>", String::as_str);
    println!("Hanabi Live position");
    println!(
        "Turn: {}  Actor: {} ({})  Score: {}  Clues: {}  Strikes: {}  Deck: {}",
        state.turn(),
        actor_name,
        actor,
        state.score(),
        state.clue_tokens(),
        state.strikes(),
        state.deck_size()
    );
    println!(
        "Own hand: {} cards; slot 1 is newest",
        view.hands[view.observer.index()].len()
    );
    println!();
}

fn action_label(view: &PlayerView, players: &[String], action: Action) -> String {
    match action {
        Action::Play(card) => format_card_action("Play", view, card),
        Action::Discard(card) => format_card_action("Discard", view, card),
        Action::Clue { target, clue } => {
            let name = players
                .get(target.index())
                .map_or("<unknown>", String::as_str);
            format!("Clue {clue} to {name} ({target})")
        }
    }
}

fn format_card_action(verb: &str, view: &PlayerView, card: CardId) -> String {
    let hand = &view.hands[view.observer.index()];
    let Some(index) = hand.iter().position(|observed| observed.id == card) else {
        return format!("{verb} {card}");
    };
    let slot = hand.len() - index;
    let age = if hand.len() == 1 {
        "only card".to_owned()
    } else if index == 0 {
        "oldest".to_owned()
    } else if index + 1 == hand.len() {
        "newest".to_owned()
    } else {
        format!("age {}/{}", index + 1, hand.len())
    };
    format!("{verb} slot {slot} ({age}, {card})")
}

#[derive(Clone, Copy, Default)]
enum ConventionChoice {
    #[default]
    None,
    HGroup,
}

impl FromStr for ConventionChoice {
    type Err = CliError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "none" => Ok(Self::None),
            "h-group" => Ok(Self::HGroup),
            _ => Err(CliError::Usage(format!(
                "unknown convention {value:?}; expected none or h-group"
            ))),
        }
    }
}

/// Resolves `--convention` and `--h-group-level`. H-Group uses
/// `default_profile` when no level is given, or requires a level when there is
/// no default.
fn select_convention(
    choice: ConventionChoice,
    h_group_profile: Option<HGroupProfile>,
    default_profile: Option<HGroupProfile>,
) -> Result<SupportedConvention, CliError> {
    match (choice, h_group_profile) {
        (ConventionChoice::None, None) => Ok(SupportedConvention::None),
        (ConventionChoice::None, Some(_)) => Err(CliError::Usage(
            "--h-group-level requires --convention h-group".to_owned(),
        )),
        (ConventionChoice::HGroup, profile) => profile
            .or(default_profile)
            .map(SupportedConvention::HGroup)
            .ok_or_else(|| {
                CliError::Usage("--h-group-level is required when --convention h-group".to_owned())
            }),
    }
}

/// Search budgets, convention, and objective shared by `analyze` and the live
/// commands.
struct PlanningOptions {
    exact_world_limit: u64,
    exact_node_limit: u64,
    move_time_ms: u64,
    convention: SupportedConvention,
    objective: PlanningObjective,
}

impl PlanningOptions {
    fn planner_config(&self) -> PlannerConfig {
        PlannerConfig {
            objective: self.objective,
            exact_world_limit: self.exact_world_limit,
            exact_node_limit: self.exact_node_limit,
            move_time_limit: std::time::Duration::from_millis(self.move_time_ms),
        }
    }
}

/// [`PlanningOptions`] while their flags are parsed, before the convention
/// flags are resolved together.
struct PlanningFlags {
    exact_world_limit: u64,
    exact_node_limit: u64,
    move_time_ms: u64,
    convention: ConventionChoice,
    h_group_profile: Option<HGroupProfile>,
    objective: PlanningObjective,
}

impl PlanningFlags {
    const fn new(convention: ConventionChoice, objective: PlanningObjective) -> Self {
        Self {
            exact_world_limit: DEFAULT_EXACT_WORLD_LIMIT,
            exact_node_limit: DEFAULT_EXACT_NODE_LIMIT,
            move_time_ms: MAX_MOVE_TIME_MS,
            convention,
            h_group_profile: None,
            objective,
        }
    }

    /// Consumes `flag` (and its value) if it is a planning option.
    fn parse_flag(
        &mut self,
        flag: &str,
        arguments: &mut impl Iterator<Item = String>,
    ) -> Result<bool, CliError> {
        match flag {
            "--move-time-ms" => {
                self.move_time_ms = parse_value(flag, &next_value(arguments, flag)?)?;
                if !(1..=MAX_MOVE_TIME_MS).contains(&self.move_time_ms) {
                    return Err(CliError::Usage(format!(
                        "--move-time-ms must be between 1 and {MAX_MOVE_TIME_MS}"
                    )));
                }
            }
            "--exact-world-limit" => {
                self.exact_world_limit = parse_value(flag, &next_value(arguments, flag)?)?;
            }
            "--exact-node-limit" => {
                self.exact_node_limit = parse_value(flag, &next_value(arguments, flag)?)?;
            }
            "--convention" => {
                self.convention = parse_value(flag, &next_value(arguments, flag)?)?;
            }
            "--h-group-level" => {
                self.h_group_profile = Some(parse_value(flag, &next_value(arguments, flag)?)?);
            }
            "--objective" => {
                self.objective = parse_value(flag, &next_value(arguments, flag)?)?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn finish(self, default_profile: Option<HGroupProfile>) -> Result<PlanningOptions, CliError> {
        Ok(PlanningOptions {
            exact_world_limit: self.exact_world_limit,
            exact_node_limit: self.exact_node_limit,
            move_time_ms: self.move_time_ms,
            convention: select_convention(self.convention, self.h_group_profile, default_profile)?,
            objective: self.objective,
        })
    }
}

struct AnalyzeArguments {
    candidates: Vec<String>,
    explain: bool,
    lines: usize,
    format: explain::OutputFormat,
    replay: PathBuf,
    turn: u32,
    planning: PlanningOptions,
}

struct InspectArguments {
    replay: PathBuf,
    turn: u32,
    reader: String,
    modelled_by: Option<String>,
}

struct LiveActionArguments {
    planning: PlanningOptions,
    include_planning_details: bool,
}

enum Command {
    ProtocolInfo,
    ReplayLink(replay_link::Arguments),
    Analyze(AnalyzeArguments),
    Inspect(InspectArguments),
    LiveAction(LiveActionArguments),
    LiveSession(LiveActionArguments),
}

fn parse_arguments() -> Result<Option<Command>, CliError> {
    let mut arguments = env::args().skip(1);
    let Some(command) = arguments.next() else {
        return Ok(None);
    };
    if command == "help" || command == "--help" || command == "-h" {
        return Ok(None);
    }
    match command.as_str() {
        "protocol-info" if arguments.next().is_none() => Ok(Some(Command::ProtocolInfo)),
        "replay-link" => {
            replay_link::parse(&mut arguments).map(|value| value.map(Command::ReplayLink))
        }
        "analyze" => {
            parse_analyze_arguments(&mut arguments).map(|value| value.map(Command::Analyze))
        }
        "inspect" => {
            parse_inspect_arguments(&mut arguments).map(|value| value.map(Command::Inspect))
        }
        "live-action" => {
            parse_live_action_arguments(&mut arguments).map(|value| value.map(Command::LiveAction))
        }
        "live-session" => {
            parse_live_action_arguments(&mut arguments).map(|value| value.map(Command::LiveSession))
        }
        _ => Err(CliError::Usage(format!("unknown command {command:?}"))),
    }
}

/// Parses `--turn N` (completed actions) or `--live-turn N` (one-based Hanab
/// Live turn) into completed actions. Returns `None` for any other flag.
fn parse_turn_flag(
    flag: &str,
    arguments: &mut impl Iterator<Item = String>,
) -> Result<Option<u32>, CliError> {
    match flag {
        "--turn" => parse_value(flag, &next_value(arguments, flag)?).map(Some),
        "--live-turn" => {
            let value: u32 = parse_value(flag, &next_value(arguments, flag)?)?;
            value
                .checked_sub(1)
                .map(Some)
                .ok_or_else(|| CliError::Usage("--live-turn must be positive".to_owned()))
        }
        _ => Ok(None),
    }
}

fn missing_turn() -> CliError {
    CliError::Usage("missing required --turn or --live-turn".to_owned())
}

fn parse_inspect_arguments(
    arguments: &mut impl Iterator<Item = String>,
) -> Result<Option<InspectArguments>, CliError> {
    let Some(replay) = arguments.next() else {
        return Err(CliError::Usage("missing replay JSON path".to_owned()));
    };
    if replay == "--help" || replay == "-h" {
        return Ok(None);
    }
    let mut turn = None;
    let mut reader = None;
    let mut modelled_by = None;
    while let Some(flag) = arguments.next() {
        if let Some(value) = parse_turn_flag(&flag, arguments)? {
            turn = Some(value);
            continue;
        }
        match flag.as_str() {
            "--reader" => reader = Some(next_value(arguments, "--reader")?),
            "--modelled-by" => modelled_by = Some(next_value(arguments, "--modelled-by")?),
            "--help" | "-h" => return Ok(None),
            _ => return Err(CliError::Usage(format!("unknown option {flag:?}"))),
        }
    }
    Ok(Some(InspectArguments {
        replay: replay.into(),
        turn: turn.ok_or_else(missing_turn)?,
        reader: reader.ok_or_else(|| CliError::Usage("missing required --reader".to_owned()))?,
        modelled_by,
    }))
}

fn parse_analyze_arguments(
    arguments: &mut impl Iterator<Item = String>,
) -> Result<Option<AnalyzeArguments>, CliError> {
    let Some(replay) = arguments.next() else {
        return Err(CliError::Usage("missing replay JSON path".to_owned()));
    };
    if replay == "--help" || replay == "-h" {
        return Ok(None);
    }

    let mut turn = None;
    let mut planning = PlanningFlags::new(
        ConventionChoice::default(),
        PlanningObjective::ExpectedScore,
    );
    let mut explain = false;
    let mut lines = 2_usize;
    let mut format = explain::OutputFormat::Text;
    let mut candidates = Vec::new();

    while let Some(flag) = arguments.next() {
        if planning.parse_flag(&flag, arguments)? {
            continue;
        }
        if let Some(value) = parse_turn_flag(&flag, arguments)? {
            turn = Some(value);
            continue;
        }
        match flag.as_str() {
            "--explain" => explain = true,
            "--lines" => {
                let value = next_value(arguments, "--lines")?;
                lines = if value == "all" {
                    usize::MAX
                } else {
                    parse_value("--lines", &value)?
                };
                if lines == 0 {
                    return Err(CliError::Usage("--lines must be positive".to_owned()));
                }
                explain = true;
            }
            "--candidate" => {
                candidates.push(next_value(arguments, "--candidate")?);
                explain = true;
            }
            "--format" => {
                format = match next_value(arguments, "--format")?.as_str() {
                    "text" => explain::OutputFormat::Text,
                    "json" => explain::OutputFormat::Json,
                    _ => return Err(CliError::Usage("--format must be text or json".to_owned())),
                };
                explain = true;
            }
            "--help" | "-h" => return Ok(None),
            _ => return Err(CliError::Usage(format!("unknown option {flag:?}"))),
        }
    }

    let planning = planning.finish(None)?;
    Ok(Some(AnalyzeArguments {
        candidates,
        explain,
        lines,
        format,
        replay: replay.into(),
        turn: turn.ok_or_else(missing_turn)?,
        planning,
    }))
}

fn parse_live_action_arguments(
    arguments: &mut impl Iterator<Item = String>,
) -> Result<Option<LiveActionArguments>, CliError> {
    let mut planning =
        PlanningFlags::new(ConventionChoice::HGroup, PlanningObjective::PerfectScore);
    let mut include_planning_details = false;

    while let Some(flag) = arguments.next() {
        if planning.parse_flag(&flag, arguments)? {
            continue;
        }
        match flag.as_str() {
            "--include-planning-details" => include_planning_details = true,
            "--help" | "-h" => return Ok(None),
            _ => return Err(CliError::Usage(format!("unknown option {flag:?}"))),
        }
    }

    Ok(Some(LiveActionArguments {
        planning: planning.finish(Some(HGroupProfile::Max))?,
        include_planning_details,
    }))
}

fn next_value(
    arguments: &mut impl Iterator<Item = String>,
    flag: &str,
) -> Result<String, CliError> {
    arguments
        .next()
        .ok_or_else(|| CliError::Usage(format!("missing value for {flag}")))
}

fn parse_value<T>(flag: &str, value: &str) -> Result<T, CliError>
where
    T: FromStr,
    T::Err: fmt::Display,
{
    value
        .parse()
        .map_err(|error| CliError::Usage(format!("invalid value for {flag}: {error}")))
}

fn print_usage() {
    println!("{}", usage());
}

fn print_usage_to_stderr() {
    eprintln!("{}", usage());
}

fn usage() -> String {
    let planning_options = |objective: &str, convention: &str, level: &str| {
        format!(
            "  --exact-world-limit <N>  Worlds allowed in exact endgame (default: \
             {DEFAULT_EXACT_WORLD_LIMIT})\n  \
             --exact-node-limit <N>   Nodes allowed in exact endgame (default: \
             {DEFAULT_EXACT_NODE_LIMIT})\n  \
             --move-time-ms <N>       Move time budget in milliseconds (1–{MAX_MOVE_TIME_MS}; \
             default: {MAX_MOVE_TIME_MS})\n  \
             --objective <expected-score|perfect-score>  Exact-planning objective (default: \
             {objective})\n  \
             --convention <none|h-group>  Convention framework (default: {convention})\n  \
             --h-group-level <1-25|max>   {level}\n"
        )
    };
    format!(
        "Usage:\n  \
         hanabi-engine analyze <replay.json> --turn <N> [options]\n  \
         hanabi-engine inspect <replay.json> --live-turn <N> --reader <PLAYER> \
         [--modelled-by <PLAYER>]\n  \
         hanabi-engine replay-link <replay.json> [--turn <N>] [--hypothetical-turn <N>] \
         [--markdown]\n  \
         hanabi-engine protocol-info\n  \
         hanabi-engine live-action [options] < live-snapshot.json\n  \
         hanabi-engine live-session [options] < session-requests.ndjson\n\n\
         Turn N is the position after N completed game actions; turn 0 is the initial deal.\n\
         Exception: replay-link uses Hanab Live turns (1 = initial deal; default: 1).\n\
         --hypothetical-turn N makes the actions from position N onward a hypothetical.\n\n\
         Inspect prints one player's H-Group (max) reading: clues, signals, connections, card \
         notes.\n\n\
         Analyze options:\n\
         {}  \
         --explain                Show candidates, comparisons, and projected lines\n  \
         --lines <N|all>          Lines to show (default: 2), plus fixture/requested actions\n  \
         --candidate <ACTION>     Include purple:Donald, 3:Alice, play:17, discard:12 \
         (repeatable)\n  \
         --live-turn <N>          One-based Hanab Live turn, instead of --turn\n  \
         --format <text|json>     Explanation format (implies --explain)\n\n\
         Live-action options:\n\
         {}  \
         --include-planning-details  Emit an action envelope with diagnostic evidence\n\n\
         Live-session accepts one initialize request followed by append requests as NDJSON.\n\
         It emits one action or error JSON object per input line.",
        planning_options(
            "expected-score",
            "none",
            "Required H-Group cumulative profile"
        ),
        planning_options("perfect-score", "h-group", "H-Group profile (default: max)"),
    )
}

#[derive(Debug)]
enum CliError {
    Usage(String),
    ReadReplay {
        path: PathBuf,
        source: io::Error,
    },
    ReplayLink(ReplayLinkError),
    /// `inspect` could not build the requested reading.
    Reading,
    Replay(ReplayError),
    TerminalPosition(u32),
    InvalidCurrentPlayer,
    ReadLiveSnapshot(io::Error),
    WriteLiveSession(io::Error),
    LiveSnapshot(hanabi_protocol::LiveSnapshotError),
    AnalyzePosition(AnalyzePositionError),
    SerializeReport(serde_json::Error),
}

impl fmt::Display for CliError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(message) => formatter.write_str(message),
            Self::ReadReplay { path, source } => {
                write!(formatter, "could not read {}: {source}", path.display())
            }
            Self::Replay(error) => write!(formatter, "could not reconstruct replay: {error}"),
            Self::ReplayLink(error) => write!(formatter, "could not build replay link: {error}"),
            Self::Reading => formatter.write_str("this reading cannot be built"),
            Self::TerminalPosition(turn) => {
                write!(
                    formatter,
                    "turn {turn} is terminal and has no action to analyze"
                )
            }
            Self::InvalidCurrentPlayer => formatter.write_str("current player is invalid"),
            Self::ReadLiveSnapshot(error) => {
                write!(
                    formatter,
                    "could not read live snapshot from standard input: {error}"
                )
            }
            Self::WriteLiveSession(error) => {
                write!(formatter, "could not write live session response: {error}")
            }
            Self::LiveSnapshot(error) => write!(formatter, "invalid live snapshot: {error}"),
            Self::AnalyzePosition(error) => write!(formatter, "analysis failed: {error}"),
            Self::SerializeReport(error) => {
                write!(formatter, "could not serialize report: {error}")
            }
        }
    }
}

impl std::error::Error for CliError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ReadReplay { source, .. } => Some(source),
            Self::Replay(error) => Some(error),
            Self::ReplayLink(error) => Some(error),
            Self::ReadLiveSnapshot(error) | Self::WriteLiveSession(error) => Some(error),
            Self::LiveSnapshot(error) => Some(error),
            Self::AnalyzePosition(error) => Some(error),
            Self::SerializeReport(error) => Some(error),
            Self::Usage(_)
            | Self::Reading
            | Self::TerminalPosition(_)
            | Self::InvalidCurrentPlayer => None,
        }
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    #[test]
    fn cli_move_budget_is_defaulted_and_capped_for_both_entrypoints() {
        assert_eq!(
            parse_live_action_arguments(&mut std::iter::empty())
                .unwrap()
                .unwrap()
                .planning
                .move_time_ms,
            120_000
        );
        for value in ["0", "120001", "-1"] {
            assert!(
                parse_live_action_arguments(
                    &mut ["--move-time-ms", value].map(str::to_owned).into_iter()
                )
                .is_err()
            );
            assert!(
                parse_analyze_arguments(
                    &mut ["game.json", "--turn", "0", "--move-time-ms", value]
                        .map(str::to_owned)
                        .into_iter()
                )
                .is_err()
            );
        }
        let args = parse_analyze_arguments(
            &mut ["game.json", "--turn", "0", "--move-time-ms", "100"]
                .map(str::to_owned)
                .into_iter(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(args.planning.move_time_ms, 100);
    }
}
