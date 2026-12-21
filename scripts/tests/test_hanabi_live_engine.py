"""Tests for the live-session engine subprocess wrapper."""

from __future__ import annotations

import json
import sys
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import hanabi_live_engine  # noqa: E402
from hanabi_live_engine import (  # noqa: E402
    EngineProcessError,
    PersistentEngine,
    validate_engine_binary,
)


class EngineProcessTests(unittest.TestCase):
    def test_versioned_handshake_accepts_only_supported_protocol(self) -> None:
        for version, accepted in [(1, True), (2, False), (True, False)]:
            response = mock.Mock(
                returncode=0,
                stderr="",
                stdout=json.dumps(
                    {
                        "protocol": "hanabi-live-session",
                        "version": version,
                        "capabilities": ["planning-details", "exact-budgets"],
                    }
                ),
            )
            with mock.patch.object(
                hanabi_live_engine.subprocess, "run", return_value=response
            ) as run:
                if accepted:
                    validate_engine_binary(Path("engine"))
                else:
                    with self.assertRaises(EngineProcessError):
                        validate_engine_binary(Path("engine"))
            self.assertEqual(run.call_args.args[0], ["engine", "protocol-info"])

    def test_closed_engine_cannot_restart(self) -> None:
        engine = PersistentEngine(["unused-engine"], 1)
        engine.close()
        with self.assertRaisesRegex(EngineProcessError, "session is closed"):
            engine.request({"kind": "initialize"})

    def test_rejects_a_stale_engine_before_connecting(self) -> None:
        stale = mock.Mock()
        stale.returncode = 0
        stale.stdout = "hanabi-engine live-action [options] < live-snapshot.json\n"
        stale.stderr = ""
        with (
            mock.patch.object(hanabi_live_engine.subprocess, "run", return_value=stale) as run,
            mock.patch.dict(
                hanabi_live_engine.os.environ,
                {"HANABI_USERNAME": "Bot", "HANABI_PASSWORD": "secret"},
            ),
            self.assertRaisesRegex(EngineProcessError, "cargo build --release"),
        ):
            validate_engine_binary(Path("/tmp/hanabi-engine"))

        environment = run.call_args.kwargs["env"]
        self.assertNotIn("HANABI_USERNAME", environment)
        self.assertNotIn("HANABI_PASSWORD", environment)

    def test_reuses_one_child_process_for_multiple_requests(self) -> None:
        program = (
            "import json,sys\n"
            "for line in sys.stdin:\n"
            " request=json.loads(line)\n"
            " table=request.get('tableID', request.get('snapshot',{}).get('tableID'))\n"
            " print(json.dumps({'tableID':table,'type':0,'target':0}), flush=True)\n"
        )
        engine = PersistentEngine([sys.executable, "-u", "-c", program], 2)
        try:
            first = engine.request({"kind": "initialize", "snapshot": {"tableID": 7}})
            assert engine.process is not None
            process_id = engine.process.pid
            second = engine.request({"kind": "append", "tableID": 7, "actions": []})
            self.assertEqual(first["tableID"], 7)
            self.assertEqual(second["tableID"], 7)
            assert engine.process is not None
            self.assertEqual(engine.process.pid, process_id)
        finally:
            engine.close()

    def test_an_engine_error_response_stops_the_process(self) -> None:
        program = 'import sys\nfor line in sys.stdin:\n print(\'{"error":"bad"}\', flush=True)\n'
        engine = PersistentEngine([sys.executable, "-u", "-c", program], 2)
        try:
            with self.assertRaisesRegex(EngineProcessError, "^bad$"):
                engine.request({"kind": "initialize"})
            self.assertIsNone(engine.process)
        finally:
            engine.close()


if __name__ == "__main__":
    unittest.main()
