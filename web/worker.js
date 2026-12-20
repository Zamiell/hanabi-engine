// Runs one engine analysis off the page's main thread. The page ends a run
// that it no longer wants by terminating this worker.

import { runWasi } from "./wasi.js";

let module;

self.onmessage = async ({ data: { replay, turn } }) => {
  try {
    module ??= await compile(new URL("hanabi-engine.wasm", import.meta.url));
    let stdout = "";
    let stderr = "";
    const code = await runWasi(
      module,
      [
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
        "--explain",
        "--lines",
        "2",
      ],
      replay,
      (fd, text) => {
        if (fd === 1) {
          stdout += text;
        } else {
          stderr += text;
        }
      },
    );
    self.postMessage({ code, stdout, stderr });
  } catch (error) {
    // A WebAssembly panic aborts the engine.
    self.postMessage({ code: -1, stdout: "", stderr: String(error) });
  }
};

async function compile(url) {
  const response = await fetch(url);
  if (!response.ok) {
    throw new Error(`The engine could not be downloaded (${response.status}).`);
  }
  return WebAssembly.compileStreaming === undefined ||
    response.headers.get("Content-Type") !== "application/wasm"
    ? WebAssembly.compile(await response.arrayBuffer())
    : WebAssembly.compileStreaming(response);
}
