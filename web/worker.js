// Runs one engine analysis off the page's main thread. The page ends a run
// that it no longer wants by terminating this worker.

import { analysisArguments } from "./replay.js";
import { runWasi } from "./wasi.js";

let module;

self.onmessage = async ({ data: { replay, turn } }) => {
  try {
    module ??= await compile(new URL("hanabi-engine.wasm", import.meta.url));
    const output = { 1: "", 2: "" };
    const code = await runWasi(
      module,
      analysisArguments(turn),
      replay,
      (fd, text) => {
        output[fd] += text;
      },
    );
    self.postMessage({ code, stdout: output[1], stderr: output[2] });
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
