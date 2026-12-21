// The page: reads a game, runs the engine in a worker, and shows its move and
// the projected lines from its JSON report.

import {
  actionName,
  decodeLinkedReplay,
  lineSections,
  parseGame,
} from "./replay.js";

const element = (id) => document.getElementById(id);
const form = element("form");
const gameInput = element("game");
const turnInput = element("turn");
const fileInput = element("file");
const jsonInput = element("json");
const analyzeButton = element("analyze");
const stopButton = element("stop");
const status = element("status");
const result = element("result");

const SITE = "https://hanab.live";

let worker;
let timer;

/** The replay to analyze, and the Hanab Live game ID when it was fetched by ID. */
async function readReplay() {
  const linked = await decodeLinkedReplay(location.hash);
  if (linked !== undefined) {
    return { replay: linked };
  }
  const file = fileInput.files?.[0];
  if (file !== undefined) {
    return { replay: await file.text() };
  }
  if (jsonInput.value.trim() !== "") {
    return { replay: jsonInput.value };
  }
  const game = parseGame(gameInput.value);
  if (game.turn !== undefined && turnInput.value === "") {
    turnInput.value = game.turn;
  }
  const response = await fetch(`${SITE}/export/${game.id}`);
  if (!response.ok) {
    throw new Error(
      `Hanab Live could not send game ${game.id} (${response.status}).`,
    );
  }
  return { replay: await response.text(), gameId: game.id };
}

function startTimer() {
  const started = performance.now();
  const show = () => {
    const seconds = Math.floor((performance.now() - started) / 1000);
    const minutes = Math.floor(seconds / 60);
    status.textContent = `Analyzing… ${minutes}:${String(seconds % 60).padStart(2, "0")}`;
  };
  show();
  timer = setInterval(show, 1000);
}

function finish(message) {
  clearInterval(timer);
  status.textContent = message;
  analyzeButton.disabled = false;
  stopButton.hidden = true;
}

function discardWorker() {
  worker?.terminate();
  worker = undefined;
}

function stop() {
  discardWorker();
  finish("Stopped.");
}

async function analyze(event) {
  event?.preventDefault();
  result.hidden = true;
  analyzeButton.disabled = true;
  status.textContent = "Loading the game…";
  let replay;
  let gameId;
  try {
    ({ replay, gameId } = await readReplay());
  } catch (error) {
    finish(error.message);
    return;
  }
  const turn = Number(turnInput.value);
  if (!Number.isInteger(turn) || turn < 1) {
    finish("Enter the turn to analyze. Turn 1 is the first move of the game.");
    return;
  }
  if (gameId !== undefined) {
    const url = new URL(location.href);
    url.searchParams.set("game", gameId);
    url.searchParams.set("turn", String(turn));
    history.replaceState(null, "", url);
  }
  stopButton.hidden = false;
  startTimer();
  worker ??= new Worker(new URL("worker.js", import.meta.url), {
    type: "module",
  });
  worker.onmessage = ({ data }) => {
    if (data.code !== 0) {
      const message = data.stderr.trim().split("\n")[0] ?? "";
      finish(
        data.code === -1
          ? "The engine stopped because of an internal error. Please report this game and turn."
          : message.replace(/^error: /u, "") ||
              "The engine could not analyze this position.",
      );
      discardWorker();
      return;
    }
    finish("");
    show(JSON.parse(data.stdout));
  };
  worker.postMessage({ replay, turn });
}

function show(report) {
  element("best").textContent = actionName(report.bestLabel);
  element("played").textContent =
    report.fixtureLabel === null
      ? "No move (the game ended)"
      : actionName(report.fixtureLabel);
  element("explanation").textContent = JSON.stringify(report, null, 2);

  const position = element("position");
  position.replaceChildren();
  if (report.replayLink !== null) {
    const anchor = document.createElement("a");
    anchor.href = report.replayLink;
    anchor.target = "_blank";
    anchor.rel = "noopener";
    anchor.textContent = "Open this position on Hanab Live";
    position.append(anchor);
  }

  const container = element("lines");
  container.replaceChildren();
  for (const { heading, moves, end } of lineSections(report)) {
    const section = document.createElement("section");
    section.className = "line";
    const title = document.createElement("h2");
    title.textContent = heading;
    const list = document.createElement("ol");
    for (const move of moves) {
      const item = document.createElement("li");
      item.textContent = move;
      list.append(item);
    }
    const ending = document.createElement("p");
    ending.className = "end";
    ending.textContent = end;
    section.append(title, list, ending);
    container.append(section);
  }
  result.hidden = false;
}

form.addEventListener("submit", analyze);
stopButton.addEventListener("click", stop);

const parameters = new URLSearchParams(location.search);
if (parameters.has("game")) {
  gameInput.value = parameters.get("game");
}
if (parameters.has("turn")) {
  turnInput.value = parameters.get("turn");
}
if (location.hash.startsWith("#game=")) {
  gameInput.value = "";
  gameInput.placeholder = "The game from Hanab Live";
  gameInput.disabled = true;
}
if (
  (parameters.has("game") || location.hash.startsWith("#game=")) &&
  parameters.has("turn")
) {
  analyze();
}
