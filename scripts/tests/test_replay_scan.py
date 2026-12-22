"""Scanner bookkeeping without running the engine."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import replay_scan
from repo import FIXTURES, fixture_seed, resolve_fixture


class ReplayScanTests(unittest.TestCase):
    def test_match_compares_only_action_fields_with_defaults(self) -> None:
        def result(best: dict, fixture: dict | None) -> replay_scan.TurnResult:
            report = {"bestAction": best, "fixtureAction": fixture}
            return replay_scan.TurnResult(1, 0.0, report=report)

        clue = {"type": 2, "target": 1, "value": 3}
        self.assertTrue(result(clue, {**clue, "tableID": 7}).matches)
        self.assertTrue(
            result({"type": 0, "target": 4}, {"type": 0, "target": 4, "value": 0}).matches
        )
        self.assertFalse(result(clue, {**clue, "value": 4}).matches)
        self.assertFalse(result({"type": 1, "target": 0}, None).matches)
        self.assertFalse(replay_scan.TurnResult(1, 0.0, error="failed").matches)

    def test_turn_range_respects_arguments_boundary_and_length(self) -> None:
        unbounded = {"reviewedThrough": None}
        self.assertEqual(replay_scan.scan_turns(1, None, unbounded, 40), range(1, 41))
        self.assertEqual(replay_scan.scan_turns(1, None, {"reviewedThrough": 36}, 40), range(1, 37))
        self.assertEqual(replay_scan.scan_turns(1, None, {"reviewedThrough": 0}, 40), range(1, 41))
        self.assertEqual(replay_scan.scan_turns(5, 60, unbounded, 40), range(5, 41))
        self.assertEqual(replay_scan.scan_turns(0, 3, unbounded, 40), range(1, 4))
        self.assertFalse(replay_scan.scan_turns(41, None, unbounded, 40))

    def test_unlisted_fixture_gets_the_default_contract(self) -> None:
        contract = replay_scan.review_contract("not-a-manifest-seed")
        self.assertEqual(contract["profile"], "max")
        self.assertIsNone(contract["reviewedThrough"])

    def test_fixture_resolution_accepts_seeds_and_paths(self) -> None:
        path = resolve_fixture("p4v0s3")
        self.assertEqual(path, (FIXTURES / "game-p4v0s3.json").resolve())
        self.assertEqual(resolve_fixture(str(path)), path)
        self.assertEqual(fixture_seed(path), "p4v0s3")
        with self.assertRaises(FileNotFoundError):
            resolve_fixture("no-such-seed")


if __name__ == "__main__":
    unittest.main()
