"""Position-key invariants and the review ledgers' schema, not convention expectations."""

import json
import re
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from replay_reviews import REVIEWS, anchor_status, deck_from_seed, position_key
from repo import FIXTURES, ROOT

CLUE = {"type": "clue", "receiverIndex": 1, "clue": {"type": "rank", "rank": 3}}
LEGACY_CLUE = {"type": 3, "target": 1, "value": 3}


def game(**fields: object) -> dict:
    return {"seed": "p4v0s1", "actions": [{"type": "play", "order": 4}, CLUE], **fields}


class ReviewAnchorTests(unittest.TestCase):
    def test_only_setup_and_prefix_determine_position(self) -> None:
        key = position_key(game(), 2)
        later = game(actions=[{"type": "play", "order": 4}, {"type": "discard", "order": 1}])
        self.assertEqual(key, position_key(later, 2))
        earlier = game(actions=[{"type": "play", "order": 5}, CLUE])
        self.assertNotEqual(key, position_key(earlier, 2))
        self.assertNotEqual(key, position_key(game(seed="p4v0s2"), 2))
        self.assertNotEqual(key, position_key(game(options={"variant": "Rainbow"}), 2))
        self.assertNotEqual(key, position_key(game(characters=[1]), 2))

    def test_format_only_changes_keep_the_key(self) -> None:
        key = position_key(game(), 3)
        deck = [{"suitIndex": suit, "rank": rank} for suit, rank in deck_from_seed("p4v0s1")]
        legacy = {
            "seed": "p4v0s1",
            "players": ["Alice", "Bob", "Cathy", "Donald"],
            "deck": deck,
            "options": {"variant": "No Variant"},
            "notes": [["note"], [], [], []],
            "characters": [],
            "id": 0,
            "actions": [{"type": 0, "target": 4}, LEGACY_CLUE],
        }
        self.assertEqual(key, position_key(legacy, 3))
        self.assertEqual(key, position_key(game(options={"variantRecipe": "r-y-g-b-p"}), 3))
        self.assertEqual(key, position_key(game(playerNames=["A", "B", "C", "D"]), 3))
        # A different deal is a different position, whatever the seed says.
        swapped = [deck[1], deck[0], *deck[2:]]
        self.assertNotEqual(key, position_key({**legacy, "deck": swapped}, 3))
        self.assertNotEqual(key, position_key(game(players=["A", "B", "C"]), 3))

    def test_seed_deck_matches_a_recorded_hanab_live_deal(self) -> None:
        # Hanab Live's deal for p4v0s1, as fixture revision f3efb30 recorded it.
        self.assertEqual(
            deck_from_seed("p4v0s1")[:6], [[1, 4], [1, 1], [1, 4], [3, 3], [3, 1], [4, 4]]
        )
        deck = deck_from_seed("p4v0s9")
        self.assertEqual(len(deck), 50)
        self.assertEqual(sorted(deck), sorted(deck_from_seed("p4v0s1")))

    def test_stale_and_unanchored_are_not_matches(self) -> None:
        entry = {"turn": 1, "positionKey": position_key(game(), 1)}
        self.assertEqual(anchor_status(entry, game()), "MATCH")
        self.assertTrue(
            anchor_status({**entry, "positionKey": None}, game()).startswith("UNANCHORED")
        )
        self.assertTrue(anchor_status({**entry, "positionKey": "old"}, game()).startswith("STALE"))
        self.assertTrue(anchor_status({**entry, "turn": 5}, game()).startswith("STALE"))

    def test_one_based_range(self) -> None:
        for turn in [0, -1, 4]:
            with self.assertRaises(ValueError):
                position_key(game(), turn)
        position_key(game(), 3)  # End position is valid too.


REQUIRED = {"id", "turn", "positionKey", "status", "perspective", "source", "explanation"}
STATUSES = {"user-explained", "unresolved", "superseded"}
TEST_FUNCTIONS = {
    match
    for path in (ROOT / "crates").rglob("*.rs")
    for match in re.findall(r"\bfn\s+(\w+)", path.read_text())
}


class LedgerSchemaTests(unittest.TestCase):
    def test_every_ledger_entry_is_well_formed(self) -> None:
        ledgers = sorted(REVIEWS.glob("*.json"))
        self.assertTrue(ledgers)
        for ledger in ledgers:
            self.assertTrue((FIXTURES / f"game-{ledger.stem}.json").is_file(), ledger.name)
            entries = json.loads(ledger.read_text())
            ids = [entry["id"] for entry in entries]
            self.assertEqual(len(ids), len(set(ids)), f"{ledger.name}: duplicate ids")
            for entry in entries:
                with self.subTest(ledger=ledger.name, id=entry["id"]):
                    self.check_entry(entry, set(ids))

    def check_entry(self, entry: dict, ids: set[str]) -> None:
        self.assertLessEqual(REQUIRED, entry.keys())
        self.assertIn(entry["status"], STATUSES)
        self.assertIsInstance(entry["turn"], int)
        self.assertGreaterEqual(entry["turn"], 1)
        key = entry["positionKey"]
        self.assertTrue(key is None or re.fullmatch(r"[0-9a-f]{64}", key), key)
        self.assertNotIn("coverage", entry, "use coverageNote")
        for field in ("supersededBy", "continuationSupersededBy"):
            if field in entry:
                self.assertIn(entry[field], ids, field)
        if entry["status"] == "superseded" and "supersededBy" in entry:
            self.assertNotEqual(entry["supersededBy"], entry["id"])
        if "historicalFixture" in entry:
            self.assertTrue((ROOT / entry["historicalFixture"]).is_file())
        # Deleted tests belong in `removedRegressions`, with where they went.
        for name in entry["regressions"]:
            self.assertIn(name.rsplit("::", 1)[-1], TEST_FUNCTIONS, name)


if __name__ == "__main__":
    unittest.main()
