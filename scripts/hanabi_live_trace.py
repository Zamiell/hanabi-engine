from __future__ import annotations

import atexit
import datetime
import json
import os
import threading
from dataclasses import dataclass
from pathlib import Path
from typing import Any, TextIO

from repo import write_json_atomic

TRACE_SCHEMA_VERSION = 1

_LOG_LOCK = threading.Lock()
_LOG_STREAM: TextIO | None = None


def _utc_now() -> datetime.datetime:
    return datetime.datetime.now(datetime.timezone.utc)


def configure_log_file(path: Path) -> None:
    global _LOG_STREAM
    path.parent.mkdir(parents=True, exist_ok=True)
    with _LOG_LOCK:
        if _LOG_STREAM is not None:
            _LOG_STREAM.close()
        _LOG_STREAM = path.open("a", encoding="utf-8", buffering=1)


def close_log_file() -> None:
    global _LOG_STREAM
    with _LOG_LOCK:
        stream = _LOG_STREAM
        _LOG_STREAM = None
        if stream is not None:
            stream.close()


atexit.register(close_log_file)


def log(message: str) -> None:
    with _LOG_LOCK:
        print(message, flush=True)
        if _LOG_STREAM is not None:
            try:
                _LOG_STREAM.write(f"{_utc_now().isoformat()} {message}\n")
            except OSError:
                # Console logging must remain usable if the trace volume disappears.
                pass


@dataclass(frozen=True)
class DecisionContext:
    """Where one decision's trace files go and which events they belong to."""

    decision_id: int
    table_id: int
    turn: int
    action_count: int
    generation: int
    stem: str
    table_directory: Path

    def path(self, suffix: str) -> Path:
        return self.table_directory / f"{self.stem}.{suffix}"


class TraceRecorder:
    """Writes player-safe, replayable diagnostics for one bridge invocation."""

    def __init__(self, root: Path, metadata: dict[str, Any]) -> None:
        root.mkdir(parents=True, exist_ok=True)
        timestamp = _utc_now().strftime("%Y%m%dT%H%M%S.%fZ")
        candidate = root / f"{timestamp}-{os.getpid()}"
        suffix = 1
        while candidate.exists():
            candidate = root / f"{timestamp}-{os.getpid()}-{suffix}"
            suffix += 1
        candidate.mkdir()
        self.run_directory = candidate
        self.events_path = candidate / "events.jsonl"
        self.lock = threading.RLock()
        self.next_decision_id = 1
        manifest = {
            "schemaVersion": TRACE_SCHEMA_VERSION,
            "startedAt": _utc_now().isoformat(),
            **metadata,
        }
        _write_json(candidate / "run.json", manifest)

    def begin_decision(
        self,
        table_id: int,
        turn: int,
        action_count: int,
        generation: int,
        snapshot: dict[str, Any],
    ) -> DecisionContext:
        with self.lock:
            decision_id = self.next_decision_id
            self.next_decision_id += 1
            table_directory = self.run_directory / "tables" / str(table_id)
            table_directory.mkdir(parents=True, exist_ok=True)
            context = DecisionContext(
                decision_id=decision_id,
                table_id=table_id,
                turn=turn,
                action_count=action_count,
                generation=generation,
                stem=f"decision-{decision_id:06d}-turn-{turn:06d}",
                table_directory=table_directory,
            )
            snapshot_path = context.path("snapshot.json")
            _write_json(snapshot_path, snapshot)
            self._record_event(
                "decisionStarted",
                context,
                {"snapshot": self._relative(snapshot_path)},
            )
            return context

    def record_request(
        self,
        context: DecisionContext,
        attempt: int,
        payload: dict[str, Any],
    ) -> None:
        path = context.path(f"attempt-{attempt:02d}.request.json")
        _write_json(path, payload)
        self._record_event(
            "engineRequest",
            context,
            {"attempt": attempt, "request": self._relative(path)},
        )

    def record_response(
        self,
        context: DecisionContext,
        attempt: int,
        response: dict[str, Any],
    ) -> None:
        path = context.path(f"attempt-{attempt:02d}.response.json")
        _write_json(path, response)
        self._record_event(
            "engineResponse",
            context,
            {"attempt": attempt, "response": self._relative(path)},
        )

    def record_engine_error(
        self,
        context: DecisionContext,
        attempt: int,
        error: Exception,
    ) -> None:
        path = context.path(f"attempt-{attempt:02d}.error.json")
        _write_json(path, {"error": str(error)})
        self._record_event(
            "engineError",
            context,
            {"attempt": attempt, "error": str(error), "details": self._relative(path)},
        )

    def finish_decision(
        self,
        context: DecisionContext,
        status: str,
        *,
        action: dict[str, Any] | None = None,
        error: Exception | None = None,
    ) -> None:
        result: dict[str, Any] = {"status": status}
        if action is not None:
            result["action"] = action
        if error is not None:
            result["error"] = str(error)
        path = context.path("result.json")
        _write_json(path, result)
        self._record_event(
            "decisionFinished",
            context,
            {**result, "result": self._relative(path)},
        )

    def _relative(self, path: Path) -> str:
        return path.relative_to(self.run_directory).as_posix()

    def _record_event(
        self,
        kind: str,
        context: DecisionContext,
        details: dict[str, Any],
    ) -> None:
        event = {
            "timestamp": _utc_now().isoformat(),
            "kind": kind,
            "decisionId": context.decision_id,
            "tableID": context.table_id,
            "turn": context.turn,
            **details,
        }
        with self.lock:
            with self.events_path.open("a", encoding="utf-8") as stream:
                stream.write(json.dumps(event, separators=(",", ":")) + "\n")


class NullTraceRecorder:
    """Records nothing, so the bot can trace unconditionally when tracing is off."""

    def begin_decision(
        self,
        table_id: int,
        turn: int,
        action_count: int,
        generation: int,
        snapshot: dict[str, Any],
    ) -> DecisionContext | None:
        del table_id, turn, action_count, generation, snapshot
        return None

    def record_request(
        self, context: DecisionContext, attempt: int, payload: dict[str, Any]
    ) -> None:
        pass

    def record_response(
        self, context: DecisionContext, attempt: int, response: dict[str, Any]
    ) -> None:
        pass

    def record_engine_error(self, context: DecisionContext, attempt: int, error: Exception) -> None:
        pass

    def finish_decision(
        self,
        context: DecisionContext,
        status: str,
        *,
        action: dict[str, Any] | None = None,
        error: Exception | None = None,
    ) -> None:
        pass


def _write_json(path: Path, value: Any) -> None:
    # Traces keep non-ASCII text (such as player names) readable.
    write_json_atomic(path, value, ensure_ascii=False)
