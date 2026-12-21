// Runs one analysis through the page's WASI host with the engine built by
// scripts/build-web.sh. An invariant-only smoke test: it checks that the
// engine runs and that its report has what the page renders, not which move
// it chooses. Skipped when the WebAssembly build is missing.

import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { test } from "node:test";

import { analysisArguments, lineSections } from "../replay.js";
import { runWasi } from "../wasi.js";

const root = new URL("../../", import.meta.url);
const wasm = new URL("target/web/hanabi-engine.wasm", root);
const fixture = new URL(
  "crates/hanabi-protocol/tests/fixtures/game-p4v0s3.json",
  root,
);

test(
  "the WebAssembly engine analyzes a replay from standard input",
  { skip: !existsSync(wasm) && "run scripts/build-web.sh first" },
  async () => {
    const module = await WebAssembly.compile(readFileSync(wasm));
    const output = { 1: "", 2: "" };
    const code = await runWasi(
      module,
      analysisArguments(8),
      readFileSync(fixture, "utf8"),
      (fd, text) => {
        output[fd] += text;
      },
    );
    assert.equal(code, 0, output[2]);
    const report = JSON.parse(output[1]);
    assert.equal(report.hanabLiveTurn, 8);
    assert.ok(report.bestLabel);
    assert.ok(report.fixtureLabel);
    assert.match(report.replayLink, /^https:\/\/hanab\.live\//u);
    const sections = lineSections(report);
    assert.ok(sections.length >= 1);
    for (const section of sections) {
      assert.ok(section.moves.every((move) => /^#\d+: /u.test(move)));
    }
  },
);
