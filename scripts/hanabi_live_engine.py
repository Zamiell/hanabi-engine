from __future__ import annotations

import json
import os
import queue
import subprocess
import threading
from collections import deque
from pathlib import Path
from typing import Any, NoReturn, Protocol, TextIO


class EngineSession(Protocol):
    """Interface shared by the Rust subprocess wrapper and test engines."""

    def request(self, payload: dict[str, Any]) -> dict[str, Any]: ...

    def close(self) -> None: ...


def engine_environment() -> dict[str, str]:
    return {
        key: value
        for key, value in os.environ.items()
        if key not in {"HANABI_USERNAME", "HANABI_PASSWORD"}
    }


def validate_engine_binary(engine: Path) -> None:
    try:
        result = subprocess.run(
            [str(engine), "protocol-info"],
            text=True,
            capture_output=True,
            timeout=10,
            check=False,
            env=engine_environment(),
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        raise EngineProcessError(f"could not inspect engine binary: {error}") from error
    output = result.stdout + result.stderr
    if result.returncode != 0:
        detail = output.strip() or f"exit status {result.returncode}"
        raise EngineProcessError(f"engine self-check failed: {detail}")
    try:
        handshake = json.loads(result.stdout)
    except json.JSONDecodeError:
        handshake = None
    if not (
        isinstance(handshake, dict)
        and handshake.get("protocol") == "hanabi-live-session"
        and type(handshake.get("version")) is int
        and handshake.get("version") == 1
        and isinstance(handshake.get("capabilities"), list)
        and "planning-details" in handshake["capabilities"]
        and "exact-budgets" in handshake["capabilities"]
    ):
        raise EngineProcessError(
            "engine binary is incompatible with live-session protocol version 1; rebuild it with "
            "'cargo build --release --locked'"
        )


class EngineProcessError(RuntimeError):
    pass


class PersistentEngine:
    """One newline-delimited Rust engine session for one live table."""

    def __init__(self, command: list[str], timeout: float) -> None:
        self.command = command
        self.timeout = timeout
        self.process: subprocess.Popen[str] | None = None
        self.responses: queue.Queue[str | None] = queue.Queue()
        self.stderr: deque[str] = deque(maxlen=20)
        self.reader_threads: list[threading.Thread] = []
        self.request_lock = threading.Lock()
        self.process_lock = threading.Lock()
        self.closed = threading.Event()

    def request(self, payload: dict[str, Any]) -> dict[str, Any]:
        with self.request_lock:
            process = self._ensure_started()
            stdin = process.stdin
            assert stdin is not None
            try:
                stdin.write(json.dumps(payload, separators=(",", ":")) + "\n")
                stdin.flush()
            except OSError as error:
                self._fail(f"engine input failed: {self._failure_detail()}", error)

            try:
                line = self.responses.get(timeout=self.timeout)
            except queue.Empty as error:
                self._fail(f"engine did not respond within {self.timeout:g} seconds", error)
            if line is None:
                self._fail(f"engine exited without a response: {self._failure_detail()}")
            try:
                response = json.loads(line)
            except json.JSONDecodeError as error:
                self._fail(f"engine returned invalid JSON: {error}", error)
            if not isinstance(response, dict):
                self._fail("engine response is not a JSON object")
            if "error" in response:
                self._fail(str(response["error"]))
            return response

    def _fail(self, message: str, cause: BaseException | None = None) -> NoReturn:
        """Stops the process, so the next request starts a fresh one, and raises."""
        self._stop()
        raise EngineProcessError(message) from cause

    def close(self) -> None:
        self.closed.set()
        self._stop()

    def _ensure_started(self) -> subprocess.Popen[str]:
        with self.process_lock:
            if self.closed.is_set():
                raise EngineProcessError("engine session is closed")
            if self.process is not None and self.process.poll() is None:
                return self.process
            try:
                process = subprocess.Popen(
                    self.command,
                    stdin=subprocess.PIPE,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    text=True,
                    bufsize=1,
                    env=engine_environment(),
                )
            except OSError as error:
                raise EngineProcessError(f"could not start engine: {error}") from error
            self.process = process
            self.responses = queue.Queue()
            self.stderr.clear()
            stdout_thread = threading.Thread(
                target=self._read_stdout,
                args=(process.stdout, self.responses),
                name="hanabi-engine-stdout",
                daemon=True,
            )
            stderr_thread = threading.Thread(
                target=self._read_stderr,
                args=(process.stderr,),
                name="hanabi-engine-stderr",
                daemon=True,
            )
            self.reader_threads = [stdout_thread, stderr_thread]
            stdout_thread.start()
            stderr_thread.start()
            return process

    @staticmethod
    def _read_stdout(stream: TextIO, responses: queue.Queue[str | None]) -> None:
        try:
            for line in stream:
                responses.put(line)
        finally:
            responses.put(None)

    def _read_stderr(self, stream: TextIO) -> None:
        for line in stream:
            self.stderr.append(line.rstrip())

    def _failure_detail(self) -> str:
        if self.stderr:
            return self.stderr[-1]
        if self.process is not None and self.process.poll() is not None:
            return f"exit status {self.process.returncode}"
        return "no diagnostic output"

    def _stop(self) -> None:
        with self.process_lock:
            process = self.process
            self.process = None
            reader_threads = self.reader_threads
            self.reader_threads = []
        if process is None:
            return
        if process.stdin is not None:
            try:
                process.stdin.close()
            except OSError:
                pass
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=2)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
        for thread in reader_threads:
            thread.join(timeout=0.2)
        for stream in (process.stdout, process.stderr):
            if stream is not None:
                stream.close()
