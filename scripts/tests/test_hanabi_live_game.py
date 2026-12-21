"""Unit tests for the per-table Hanabi Live game state."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from hanabi_live_game import LiveGame  # noqa: E402


class FakeEngine:
    def __init__(self) -> None:
        self.closed = False

    def request(self, payload: dict[str, Any]) -> dict[str, Any]:
        return payload

    def close(self) -> None:
        self.closed = True


def make_game(**overrides: Any) -> LiveGame:
    fields: dict[str, Any] = {
        "table_id": 7,
        "player_names": ["Bot", "Alice"],
        "our_player_index": 0,
        "spectating": False,
        "replay": False,
        "options": {"variantName": "No Variant"},
        "generation": 1,
        "h_group_level": "max",
    }
    fields.update(overrides)
    return LiveGame(**fields)


def turn(num: int, current_player: int) -> dict[str, Any]:
    return {"type": "turn", "num": num, "currentPlayerIndex": current_player}


class LiveGameTests(unittest.TestCase):
    def test_update_progress_tracks_turns_and_game_over(self) -> None:
        game = make_game()
        game.update_progress(turn(3, 1))
        self.assertEqual((game.turn, game.current_player, game.terminal), (3, 1, False))
        game.update_progress({"type": "draw", "playerIndex": 0, "order": 5})
        self.assertEqual((game.turn, game.current_player), (3, 1))
        game.update_progress({"type": "gameOver", "endCondition": 1})
        self.assertTrue(game.terminal)

    def test_load_actions_replaces_state_and_replays_progress(self) -> None:
        game = make_game()
        engine = FakeEngine()
        game.engine = engine
        game.engine_initialized = True
        game.synced_actions = 4
        game.in_flight = True
        game.last_decided_turn = 9
        game.terminal = True
        actions = [turn(0, 0), {"type": "draw", "playerIndex": 0}, turn(1, 1)]

        game.load_actions(actions, generation=5)

        self.assertEqual(game.generation, 5)
        self.assertIs(game.actions, actions)
        self.assertTrue(game.action_list_loaded)
        self.assertEqual((game.turn, game.current_player), (1, 1))
        self.assertFalse(game.terminal)
        self.assertFalse(game.in_flight)
        self.assertIsNone(game.last_decided_turn)
        self.assertIsNone(game.engine)
        self.assertFalse(game.engine_initialized)
        self.assertEqual(game.synced_actions, 0)
        # Loading detaches the engine; closing it is the caller's job.
        self.assertFalse(engine.closed)

    def test_snapshot_includes_only_the_requested_actions(self) -> None:
        game = make_game(spectating=True)
        game.load_actions([turn(0, 0), turn(1, 1)], generation=2)
        self.assertEqual(
            game.snapshot(1),
            {
                "tableID": 7,
                "playerNames": ["Bot", "Alice"],
                "ourPlayerIndex": 0,
                "spectating": True,
                "replay": False,
                "options": {"variantName": "No Variant"},
                "actions": [turn(0, 0)],
            },
        )

    def test_reset_engine_returns_the_old_engine_and_close_engine_closes_it(self) -> None:
        game = make_game()
        engine = FakeEngine()
        game.engine = engine
        game.engine_initialized = True
        game.synced_actions = 3
        self.assertIs(game.reset_engine(), engine)
        self.assertEqual(
            (game.engine, game.engine_initialized, game.synced_actions), (None, False, 0)
        )
        self.assertIsNone(game.reset_engine())

        game.engine = engine
        game.close_engine()
        self.assertTrue(engine.closed)
        self.assertIsNone(game.engine)

    def test_awaiting_our_move(self) -> None:
        game = make_game()
        self.assertFalse(game.awaiting_our_move(0), "the action list is not loaded")
        game.load_actions([turn(0, 0)], generation=2)
        self.assertTrue(game.awaiting_our_move(0))
        self.assertFalse(game.awaiting_our_move(1), "a different turn")

        game.last_decided_turn = 0
        self.assertFalse(game.awaiting_our_move(0), "already decided")
        game.last_decided_turn = None

        game.update_progress(turn(1, 1))
        self.assertFalse(game.awaiting_our_move(1), "another player's turn")
        game.update_progress(turn(2, 0))
        self.assertTrue(game.awaiting_our_move(2))
        game.update_progress({"type": "gameOver"})
        self.assertFalse(game.awaiting_our_move(2), "the game is over")

        for flag in ("spectating", "replay"):
            observer = make_game(**{flag: True})
            observer.load_actions([turn(0, 0)], generation=2)
            self.assertFalse(observer.awaiting_our_move(0), flag)


if __name__ == "__main__":
    unittest.main()
