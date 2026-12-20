// The page: reads a game, runs the engine in a worker, and shows its move and
// the projected lines from its explanation.

const SITE = "https://hanab.live";
const LINE_HEADER =
  /^(\S.*?) \(selected=(true|false), fixture=(true|false), forced root=(true|false)\)$/u;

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

let worker;
let timer;

/** The game ID in a game ID or a Hanab Live replay link, and the turn after its "#", if any. */
function parseGame(text) {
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
 * The game that a Hanab Live replay sent in the link: gzipped JSON in base64url after "#game=".
 * The link holds the game itself, so it works for any replay, including a hypothetical.
 */
async function linkedReplay() {
  const encoded = new URLSearchParams(location.hash.slice(1)).get("game");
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

async function readReplay() {
  const linked = await linkedReplay();
  if (linked !== undefined) {
    return linked;
  }
  const file = fileInput.files?.[0];
  if (file !== undefined) {
    return file.text();
  }
  if (jsonInput.value.trim() !== "") {
    return jsonInput.value;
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
  return response.text();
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

function stop() {
  worker?.terminate();
  worker = undefined;
  finish("Stopped.");
}

async function analyze(event) {
  event?.preventDefault();
  result.hidden = true;
  analyzeButton.disabled = true;
  status.textContent = "Loading the game…";
  let replay;
  try {
    replay = await readReplay();
  } catch (error) {
    finish(error.message);
    return;
  }
  const turn = Number(turnInput.value);
  if (!Number.isInteger(turn) || turn < 1) {
    finish("Enter the turn to analyze. Turn 1 is the first move of the game.");
    return;
  }
  if (
    !gameInput.disabled &&
    gameInput.value.trim() !== "" &&
    fileInput.files?.length === 0 &&
    jsonInput.value.trim() === ""
  ) {
    const url = new URL(location.href);
    url.searchParams.set("game", parseGame(gameInput.value).id);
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
      worker.terminate();
      worker = undefined;
      return;
    }
    finish("");
    show(data.stdout);
  };
  worker.postMessage({ replay, turn });
}

function actionName(label) {
  return label.replace(/ \(P\d\)$/u, "");
}

/** Splits the explanation into its projected lines. */
function parseLines(lines) {
  const start = lines.findIndex((line) => line.startsWith("Line order:"));
  const blocks = [];
  let current;
  for (const line of lines.slice(start + 1)) {
    const header = LINE_HEADER.exec(line);
    if (header !== null) {
      current = {
        action: actionName(header[1]),
        selected: header[2] === "true",
        fixture: header[3] === "true",
        moves: [],
        end: "",
      };
      blocks.push(current);
    } else if (current !== undefined && /^ {2}#\d+: /u.test(line)) {
      current.moves.push(line.trim());
    } else if (
      current !== undefined &&
      line.startsWith("  The forecast stops")
    ) {
      current.end = line.trim();
    }
  }
  return blocks;
}

function show(text) {
  const lines = text.split("\n");
  const value = (prefix) =>
    actionName(
      lines.find((line) => line.startsWith(prefix))?.slice(prefix.length) ?? "",
    );
  element("best").textContent = value("Best: ");
  element("played").textContent =
    value("Fixture: ") || "No move (the game ended)";
  element("explanation").textContent = text;

  const position = element("position");
  position.replaceChildren();
  const link = lines.find((line) => line.startsWith(`${SITE}/`));
  if (link !== undefined) {
    const anchor = document.createElement("a");
    anchor.href = link;
    anchor.target = "_blank";
    anchor.rel = "noopener";
    anchor.textContent = "Open this position on Hanab Live";
    position.append(anchor);
  }

  const container = element("lines");
  container.replaceChildren();
  for (const block of parseLines(lines).filter(
    (line) => line.selected || line.fixture,
  )) {
    const section = document.createElement("section");
    section.className = "line";
    const heading = document.createElement("h2");
    heading.textContent =
      block.selected && block.fixture
        ? `The engine's line, also played in the game: ${block.action}`
        : block.selected
          ? `The engine's line: ${block.action}`
          : `The game's line: ${block.action}`;
    const list = document.createElement("ol");
    for (const move of block.moves) {
      const item = document.createElement("li");
      item.textContent = move;
      list.append(item);
    }
    const end = document.createElement("p");
    end.className = "end";
    end.textContent = block.end;
    section.append(heading, list, end);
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
