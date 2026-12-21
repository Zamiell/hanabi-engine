"""Repository paths and small file helpers shared by the developer scripts."""

from __future__ import annotations

import json
import os
import threading
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "crates/hanabi-protocol/tests/fixtures"
MANIFEST = FIXTURES / "expert-manifest.json"


def resolve_fixture(seed_or_path: str) -> Path:
    """A replay fixture named by seed (`p4v0s3`) or by a path to a JSON file.

    Raises `FileNotFoundError` when neither exists, so callers can report it.
    """
    path = Path(seed_or_path)
    if not path.suffix:
        path = FIXTURES / f"game-{seed_or_path}.json"
    if not path.is_file():
        raise FileNotFoundError(f"fixture not found: {path}")
    return path.resolve()


def fixture_seed(path: Path) -> str:
    """The seed a fixture file is named after (`game-p4v0s3.json` -> `p4v0s3`)."""
    return path.stem.removeprefix("game-")


def engine_binary(profile: str) -> Path:
    """Where Cargo writes the `hanabi-engine` binary for a build profile."""
    directory = "debug" if profile == "dev" else profile
    return ROOT / "target" / directory / "hanabi-engine"


def write_json_atomic(path: Path, value: Any, *, ensure_ascii: bool = True) -> None:
    """Write indented JSON so readers never observe a partially written file."""
    path.parent.mkdir(parents=True, exist_ok=True)
    # Unique per process and thread, so concurrent writers never share a file.
    temporary = path.with_name(f".{path.name}.{os.getpid()}.{threading.get_ident()}.tmp")
    try:
        with temporary.open("w", encoding="utf-8") as stream:
            json.dump(value, stream, indent=2, ensure_ascii=ensure_ascii)
            stream.write("\n")
        os.replace(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)
