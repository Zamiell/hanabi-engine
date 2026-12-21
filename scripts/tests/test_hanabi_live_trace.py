"""Tests for the bot's player-safe trace files."""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from hanabi_live_trace import TRACE_SCHEMA_VERSION, NullTraceRecorder, TraceRecorder  # noqa: E402


class TraceRecorderTests(unittest.TestCase):
    def test_writes_the_manifest_and_decision_files(self) -> None:
        with tempfile.TemporaryDirectory() as temporary_directory:
            recorder = TraceRecorder(Path(temporary_directory), {"username": "Bøt"})
            manifest_text = (recorder.run_directory / "run.json").read_text(encoding="utf-8")
            self.assertIn("Bøt", manifest_text)
            manifest = json.loads(manifest_text)
            self.assertEqual(manifest["schemaVersion"], TRACE_SCHEMA_VERSION)
            self.assertIn("startedAt", manifest)

            context = recorder.begin_decision(7, 3, 2, 1, {"actions": []})
            recorder.record_request(context, 1, {"kind": "initialize"})
            recorder.record_engine_error(context, 1, RuntimeError("crash"))
            recorder.record_response(context, 2, {"type": 0})
            recorder.finish_decision(context, "sent", action={"type": 0})

            table_directory = recorder.run_directory / "tables" / "7"
            self.assertEqual(
                sorted(path.name for path in table_directory.iterdir()),
                [
                    f"decision-000001-turn-000003.{suffix}"
                    for suffix in (
                        "attempt-01.error.json",
                        "attempt-01.request.json",
                        "attempt-02.response.json",
                        "result.json",
                        "snapshot.json",
                    )
                ],
            )
            events = [
                json.loads(line)
                for line in recorder.events_path.read_text(encoding="utf-8").splitlines()
            ]
            self.assertEqual(
                [event["kind"] for event in events],
                [
                    "decisionStarted",
                    "engineRequest",
                    "engineError",
                    "engineResponse",
                    "decisionFinished",
                ],
            )
            self.assertEqual(
                {key: events[-1][key] for key in ("decisionId", "tableID", "turn", "status")},
                {"decisionId": 1, "tableID": 7, "turn": 3, "status": "sent"},
            )
            self.assertEqual(
                events[-1]["result"], "tables/7/decision-000001-turn-000003.result.json"
            )

    def test_null_recorder_starts_no_decision(self) -> None:
        self.assertIsNone(NullTraceRecorder().begin_decision(7, 0, 0, 1, {}))


if __name__ == "__main__":
    unittest.main()
