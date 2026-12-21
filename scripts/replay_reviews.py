"""Look up human review notes without running the engine or modifying fixtures."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
from functools import cache
from typing import Any

from repo import ROOT, fixture_seed, resolve_fixture

REVIEWS = ROOT / "docs/replay-reviews"
# Go's math/rand seed table, read from the Rust port so it exists only once.
COOKED_SOURCE = ROOT / "crates/hanabi-protocol/src/seed/cooked.rs"
CANONICAL_SEED = re.compile(r"^p([2-5])v0s\d+$")
MASK64 = (1 << 64) - 1
LEGACY_ACTIONS = {0: "play", 1: "discard", 2: "color", 3: "rank"}
# Card notes, the game ID and player names do not change the position.
COSMETIC_FIELDS = {"notes", "id", "players", "playerNames"}


@cache
def _cooked() -> tuple[int, ...]:
    body = COOKED_SOURCE.read_text().split("[i64; 607] = [", 1)[1]
    values = tuple(int(value.replace("_", "")) & MASK64 for value in re.findall(r"-?[\d_]+", body))
    if len(values) != 607:
        raise ValueError(f"expected 607 seed constants in {COOKED_SOURCE}")
    return values


def _crc64_ecma(data: bytes) -> int:
    crc = MASK64
    for byte in data:
        crc ^= byte
        for _ in range(8):
            crc = (crc >> 1) ^ (0xC96C_5795_D787_0F42 if crc & 1 else 0)
    return crc ^ MASK64


def deck_from_seed(seed: str) -> list[list[int]]:
    """Hanab Live's No Variant deal for a canonical seed, as [suitIndex, rank]
    pairs. A port of `crates/hanabi-protocol/src/seed.rs` (Go's math/rand)."""
    crc = _crc64_ecma(seed.encode())
    x = (crc - (1 << 64) if crc >> 63 else crc) % 2_147_483_647 or 89_482_311

    def next_seed() -> int:
        nonlocal x
        x = x * 48_271 % 2_147_483_647
        return x

    for _ in range(20):
        next_seed()
    state = [
        ((next_seed() << 40) ^ (next_seed() << 20) ^ next_seed() ^ cooked) & MASK64
        for cooked in _cooked()
    ]
    tap, feed = 0, 607 - 273

    def int31() -> int:
        nonlocal tap, feed
        tap, feed = (tap + 606) % 607, (feed + 606) % 607
        state[feed] = (state[feed] + state[tap]) & MASK64
        return (state[feed] & 0x7FFF_FFFF_FFFF_FFFF) >> 32

    def int31n(n: int) -> int:
        if n & (n - 1) == 0:
            return int31() & (n - 1)
        limit = (1 << 31) - 1 - (1 << 31) % n
        value = int31()
        while value > limit:
            value = int31()
        return value % n

    copies = (3, 2, 2, 2, 1)
    deck = [
        [suit, rank] for suit in range(5) for rank in range(1, 6) for _ in range(copies[rank - 1])
    ]
    # Hanab Live uses ascending swaps, including Intn(1), which consumes RNG.
    for i in range(len(deck)):
        j = int31n(i + 1)
        deck[i], deck[j] = deck[j], deck[i]
    return deck


def normalized_action(action: dict[str, Any]) -> list[Any]:
    """One action in a format-independent form: legacy numeric and current
    tagged actions for the same move are equal."""
    kind = action["type"]
    if isinstance(kind, int):
        name = LEGACY_ACTIONS.get(kind)
        if name in {"play", "discard"}:
            return [name, action["target"]]
        if name in {"color", "rank"}:
            return ["clue", action["target"], name, action["value"]]
    elif kind in {"play", "discard"}:
        return [kind, action["order"]]
    elif kind == "clue":
        clue = action["clue"]
        return ["clue", action["receiverIndex"], clue["type"], clue[clue["type"]]]
    # Unknown actions stay as written, so they still change the key.
    return ["raw", action]


def normalized_setup(game: dict[str, Any]) -> dict[str, Any]:
    """The game's setup with format-only differences removed: the deal (an
    explicit deck, or the one a canonical seed implies), the player count, the
    variant, and any other non-cosmetic field, conservatively."""
    seed = game.get("seed") or ""
    match = CANONICAL_SEED.match(seed)
    names = game.get("playerNames", game.get("players"))
    if names is not None:
        players = len(names)
    elif match:
        players = int(match[1])
    else:
        raise ValueError("the replay names neither its players nor a canonical seed")
    if "deck" in game:
        deck: Any = [[card["suitIndex"], card["rank"]] for card in game["deck"]]
    elif match and int(match[1]) == players:
        deck = deck_from_seed(seed)
    else:
        deck = {"seed": seed}
    options = dict(game.get("options") or {})
    variant = options.pop("variant", None) or options.pop("variantRecipe", None)
    variant = "No Variant" if variant in {None, "r-y-g-b-p"} else variant
    other = {
        key: value
        for key, value in game.items()
        if key not in COSMETIC_FIELDS | {"seed", "deck", "options", "actions"}
        and value not in ([], {}, None)
    }
    return {"players": players, "deck": deck, "variant": variant, "options": options, **other}


def position_key(game: dict[str, Any], turn: int) -> str:
    """Bind to the setup and preceding actions, not the proposed move.

    The key hashes the normalized setup and actions, so formatting, key order,
    the replay format (legacy or current actions, deck or seed) and later moves
    do not invalidate a review; any earlier action or setup edit does.
    """
    actions = game["actions"]
    if turn < 1 or turn > len(actions) + 1:
        raise ValueError("turn must identify a position in the replay")
    position = {
        **normalized_setup(game),
        "actions": [normalized_action(action) for action in actions[: turn - 1]],
    }
    canonical = json.dumps(position, sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(canonical.encode()).hexdigest()


def anchored_game(entry: dict[str, Any], current: dict[str, Any]) -> dict[str, Any]:
    """The replay an entry is anchored to: its `historicalFixture`, if any."""
    historical = entry.get("historicalFixture")
    return json.loads((ROOT / historical).read_text()) if historical else current


def anchor_status(entry: dict[str, Any], game: dict[str, Any]) -> str:
    if entry["positionKey"] is None:
        return "UNANCHORED: historical context only"
    try:
        current = position_key(game, entry["turn"])
    except ValueError:
        return "STALE: turn no longer exists"
    return "MATCH" if current == entry["positionKey"] else "STALE: position changed"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture", help="seed such as p4v0s3, or a path to a replay JSON file")
    parser.add_argument("--turn", type=int, required=True, help="Hanab Live one-based turn")
    args = parser.parse_args()
    try:
        path = resolve_fixture(args.fixture)
        seed = fixture_seed(path)
        game = json.loads(path.read_text())
        key = position_key(game, args.turn)
        notes = REVIEWS / f"{seed}.json"
        entries = json.loads(notes.read_text()) if notes.exists() else []
        print(f"{seed}, turn {args.turn}\npositionKey: {key}")
        print("Position match is not approval or proof of regression coverage.")
        matching = [entry for entry in entries if entry["turn"] == args.turn]
        if not matching:
            print(
                "No recorded review for this turn. Search the ledger/history before asking again."
            )
        for entry in matching:
            status = anchor_status(entry, anchored_game(entry, game))
            where = entry.get("historicalFixture")
            print(f"\n{entry['id']}: {status}" + (f" (against {where})" if where else ""))
            print(json.dumps(entry, indent=2))
        others = [entry["id"] for entry in entries if entry["turn"] != args.turn]
        if others:
            print("\nOther reviews in this replay: " + ", ".join(others))
        return 0
    except (OSError, ValueError, KeyError, TypeError) as error:
        parser.exit(1, f"Review lookup failed: {error}\n")


if __name__ == "__main__":
    raise SystemExit(main())
