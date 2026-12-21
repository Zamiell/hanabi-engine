// Unit tests for the page's helpers: `node --test web/tests/`.

import assert from "node:assert/strict";
import { test } from "node:test";
import { gzipSync } from "node:zlib";

import {
  actionName,
  decodeLinkedReplay,
  lineSections,
  parseGame,
} from "../replay.js";

test("parseGame reads IDs and replay links", () => {
  assert.deepEqual(parseGame(" 1234567 "), { id: "1234567" });
  assert.deepEqual(parseGame("https://hanab.live/replay/1234567#12"), {
    id: "1234567",
    turn: "12",
  });
  assert.deepEqual(parseGame("https://hanab.live/shared-replay/55/9"), {
    id: "55",
    turn: "9",
  });
  assert.deepEqual(parseGame("https://hanab.live/replay/55"), {
    id: "55",
    turn: undefined,
  });
  assert.throws(
    () => parseGame("https://hanab.live/replay-json/abc"),
    /replay-json/u,
  );
  assert.throws(() => parseGame("nonsense"), /game ID/u);
});

test("decodeLinkedReplay inflates base64url gzip after #game=", async () => {
  const game = '{"players":["Alice","Bob"],"note":"?>~"}';
  const encoded = gzipSync(game)
    .toString("base64")
    .replaceAll("+", "-")
    .replaceAll("/", "_");
  assert.equal(await decodeLinkedReplay(`#game=${encoded}`), game);
  assert.equal(await decodeLinkedReplay("#other=1"), undefined);
  assert.equal(await decodeLinkedReplay(""), undefined);
});

test("actionName drops the player suffix", () => {
  assert.equal(actionName("Clue red to Bob (P1)"), "Clue red to Bob");
  assert.equal(
    actionName("Play slot 1 (newest, #3)"),
    "Play slot 1 (newest, #3)",
  );
});

test("lineSections keeps the selected and fixture lines", () => {
  const line = (label, selected, fixtureAction, narrative) => ({
    label,
    selected,
    fixtureAction,
    narrative,
  });
  const report = {
    lines: [
      line("Clue red to Bob (P1)", true, false, [
        "  #2: Bob plays red 1 from slot 1.",
        "    After 1 action, 1 secured identity.",
        "  The forecast stops before #3.",
        "    (frontier: details)",
      ]),
      line("Discard slot 4 (oldest, #0)", false, false, ["  #2: other"]),
      line("Clue 1 to Bob (P1)", false, true, []),
    ],
  };
  assert.deepEqual(lineSections(report), [
    {
      heading: "The engine's line: Clue red to Bob",
      moves: ["#2: Bob plays red 1 from slot 1."],
      end: "The forecast stops before #3.",
    },
    { heading: "The game's line: Clue 1 to Bob", moves: [], end: "" },
  ]);
  report.lines[0].fixtureAction = true;
  assert.match(lineSections(report)[0].heading, /also played in the game/u);
});
