// Helpers without page state, shared by the page, its worker and the tests
// in web/tests/.

/** The engine's arguments for analyzing the replay on standard input at a Hanab Live turn. */
export function analysisArguments(turn) {
  return [
    "hanabi-engine",
    "analyze",
    "-",
    "--live-turn",
    String(turn),
    "--convention",
    "h-group",
    "--h-group-level",
    "max",
    "--objective",
    "perfect-score",
    "--format",
    "json",
    "--lines",
    "2",
  ];
}

/** The game ID in a game ID or a Hanab Live replay link, and the turn after its "#", if any. */
export function parseGame(text) {
  const trimmed = text.trim();
  if (/^\d+$/u.test(trimmed)) {
    return { id: trimmed };
  }
  const match = /\/(?:shared-)?replay\/(\d+)(?:\/(\d+))?(?:#(\d+))?/u.exec(
    trimmed,
  );
  if (match !== null) {
    return { id: match[1], turn: match[3] ?? match[2] };
  }
  if (trimmed.includes("replay-json")) {
    throw new Error(
      "A replay-json link holds the game itself. Paste its game's JSON instead, or use the game's ID.",
    );
  }
  throw new Error(
    "Enter a game ID, such as 1234567, or a Hanab Live replay link.",
  );
}

/**
 * The game that a Hanab Live replay sent in a page link's hash: gzipped JSON
 * in base64url after "#game=". The link holds the game itself, so it works for
 * any replay, including a hypothetical. Undefined when the hash has no game.
 */
export async function decodeLinkedReplay(hash) {
  const encoded = new URLSearchParams(hash.replace(/^#/u, "")).get("game");
  if (encoded === null) {
    return undefined;
  }
  const base64 = encoded.replaceAll("-", "+").replaceAll("_", "/");
  const bytes = Uint8Array.from(atob(base64), (character) =>
    character.charCodeAt(0),
  );
  const stream = new Blob([bytes])
    .stream()
    .pipeThrough(new DecompressionStream("gzip"));
  return new Response(stream).text();
}

/** An action label without its player suffix, such as " (P2)". */
export function actionName(label) {
  return label.replace(/ \(P\d\)$/u, "");
}

/**
 * The selected and fixture lines of an `analyze --format json` report, each
 * with its heading, its projected moves, and the sentence saying where the
 * forecast stops. A line's narrative indents its sentences by two spaces and
 * their details further; moves are the sentences numbered "#N:".
 */
export function lineSections(report) {
  return report.lines
    .filter((line) => line.selected || line.fixtureAction)
    .map((line) => {
      const action = actionName(line.label);
      const sentences = line.narrative
        .filter((entry) => /^ {2}\S/u.test(entry))
        .map((entry) => entry.trim());
      return {
        heading:
          line.selected && line.fixtureAction
            ? `The engine's line, also played in the game: ${action}`
            : line.selected
              ? `The engine's line: ${action}`
              : `The game's line: ${action}`,
        moves: sentences.filter((sentence) => /^#\d+: /u.test(sentence)),
        end: sentences
          .filter((sentence) => !/^#\d+: /u.test(sentence))
          .join(" "),
      };
    });
}
