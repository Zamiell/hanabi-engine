#!/usr/bin/env python3
"""Compare engine decisions with a fixture's recorded moves, many turns at once.

Each Hanab Live turn is an independent `hanabi-engine analyze` process, so a
scan uses every core instead of replaying turn after turn. Results are still
reported in turn order, and the scan stops at the first disagreement unless
`--all` is given.

This is a diagnostic. A match is not proof that a move is optimal, and the
fixture's review contract (`expert-manifest.json`) decides which turns carry
human-reviewed authority. The executable regression remains
`assert_expert_replay_matches_engine` in the Rust test suite.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import threading
import time
from concurrent.futures import Future, ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path

from repo import MANIFEST, ROOT, engine_binary, fixture_seed, resolve_fixture

OUTPUT = ROOT / "target/replay-scan"
ACTION_KEYS = ("type", "target", "value")


@dataclass
class TurnResult:
    turn: int
    seconds: float
    report: dict | None = None
    raw: str = ""
    error: str = ""

    @property
    def matches(self) -> bool:
        if self.report is None:
            return False
        actual = self.report["bestAction"]
        expected = self.report.get("fixtureAction") or {}
        return all(actual.get(key, 0) == expected.get(key, 0) for key in ACTION_KEYS)


def parse_arguments() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("fixture", help="seed such as p4v0s3, or a path to a replay JSON file")
    parser.add_argument("--from", dest="first", type=int, default=1, help="first Hanab Live turn")
    parser.add_argument(
        "--through",
        type=int,
        help="last Hanab Live turn (default: the manifest's reviewed boundary)",
    )
    parser.add_argument(
        "--all",
        action="store_true",
        help="report every disagreement instead of stopping at the first",
    )
    parser.add_argument(
        "--jobs",
        type=int,
        default=os.cpu_count() or 1,
        help="parallel analyses (default: all cores)",
    )
    parser.add_argument(
        "--profile",
        default="scan",
        help="Cargo profile for the engine binary (default: scan)",
    )
    parser.add_argument(
        "--no-build",
        action="store_true",
        help="reuse the existing engine binary",
    )
    return parser.parse_args()


def review_contract(seed: str) -> dict:
    for review in json.loads(MANIFEST.read_text()):
        if review["seed"] == seed:
            return review
    # Variants such as pre-revision copies have no contract of their own.
    return {"profile": "max", "objective": "perfect-score", "reviewedThrough": None}


def scan_turns(first: int, through: int | None, review: dict, action_count: int) -> range:
    """Hanab Live turns to analyze: from `first` through `through`, the manifest's
    reviewed boundary, or the last action, never past the last action. A fixture
    with no reviewed moves (boundary 0) is scanned to its end, for its review."""
    last = through or review.get("reviewedThrough") or action_count
    return range(max(1, first), min(last, action_count) + 1)


def build_engine(profile: str) -> Path:
    command = [
        "cargo",
        "build",
        "--locked",
        "--quiet",
        "--profile",
        profile,
        "-p",
        "hanabi-cli",
        "--bin",
        "hanabi-engine",
    ]
    started = time.monotonic()
    subprocess.run(command, cwd=ROOT, check=True)
    print(f"build ({profile}): {time.monotonic() - started:.1f}s", flush=True)
    return engine_binary(profile)


class Scanner:
    def __init__(self, engine: Path, fixture: Path, review: dict) -> None:
        self.engine = engine
        self.fixture = fixture
        self.review = review
        self.stopping = threading.Event()
        self.lock = threading.Lock()
        self.running: set[subprocess.Popen[str]] = set()

    def analyze(self, turn: int) -> TurnResult:
        if self.stopping.is_set():
            return TurnResult(turn, 0.0, error="cancelled")
        command = [
            str(self.engine),
            "analyze",
            str(self.fixture),
            "--live-turn",
            str(turn),
            "--convention",
            "h-group",
            "--h-group-level",
            self.review["profile"],
            "--objective",
            self.review["objective"],
            "--format",
            "json",
        ]
        started = time.monotonic()
        process = subprocess.Popen(
            command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True
        )
        with self.lock:
            self.running.add(process)
        try:
            stdout, stderr = process.communicate()
        finally:
            with self.lock:
                self.running.discard(process)
        seconds = time.monotonic() - started
        if process.returncode != 0:
            return TurnResult(turn, seconds, raw=stdout, error=stderr.strip())
        return TurnResult(turn, seconds, report=json.loads(stdout), raw=stdout)

    def stop(self) -> None:
        self.stopping.set()
        with self.lock:
            for process in self.running:
                process.kill()


def main() -> int:
    arguments = parse_arguments()
    try:
        fixture = resolve_fixture(arguments.fixture)
    except FileNotFoundError as error:
        sys.exit(str(error))
    seed = fixture_seed(fixture)
    review = review_contract(seed)
    action_count = len(json.loads(fixture.read_text())["actions"])
    turns = scan_turns(arguments.first, arguments.through, review, action_count)
    if not turns:
        sys.exit("empty turn range")
    if "reviewed-action-parity" not in review.get("checks", []):
        print(
            f"note: {seed} does not assert reviewed-action parity in the manifest; "
            "disagreements are diagnostic only",
            flush=True,
        )

    engine = (
        engine_binary(arguments.profile) if arguments.no_build else build_engine(arguments.profile)
    )

    print(
        f"{seed}: turns {turns.start}-{turns.stop - 1} with {arguments.jobs} jobs",
        flush=True,
    )
    OUTPUT.mkdir(parents=True, exist_ok=True)
    scanner = Scanner(engine, fixture, review)
    started = time.monotonic()
    disagreements: list[TurnResult] = []
    failures: list[TurnResult] = []
    slowest = 0.0
    with ThreadPoolExecutor(max_workers=max(1, arguments.jobs)) as pool:
        futures: list[Future[TurnResult]] = [pool.submit(scanner.analyze, turn) for turn in turns]
        try:
            for future in futures:
                result = future.result()
                slowest = max(slowest, result.seconds)
                if result.error:
                    failures.append(result)
                    print(f"{result.turn:3d} ERROR {result.error}", flush=True)
                    scanner.stop()
                    break
                assert result.report is not None
                if result.matches:
                    print(
                        f"{result.turn:3d} match     {result.report['bestLabel']} "
                        f"({result.seconds:.1f}s)",
                        flush=True,
                    )
                    continue
                disagreements.append(result)
                saved = OUTPUT / f"{seed}-turn-{result.turn}.json"
                saved.write_text(result.raw)
                print(
                    f"{result.turn:3d} DISAGREE  fixture: {result.report.get('fixtureLabel')}"
                    f" | engine: {result.report['bestLabel']} ({result.seconds:.1f}s)\n"
                    f"    replay: {result.report.get('replayLink')}\n"
                    f"    report: {saved.relative_to(ROOT)}",
                    flush=True,
                )
                if not arguments.all:
                    scanner.stop()
                    break
        except KeyboardInterrupt:
            scanner.stop()
            raise
        finally:
            for future in futures:
                future.cancel()

    elapsed = time.monotonic() - started
    print(
        f"scan wall time {elapsed:.1f}s; slowest finished turn {slowest:.1f}s; "
        f"{len(disagreements)} disagreement(s), {len(failures)} error(s)",
        flush=True,
    )
    return 1 if disagreements or failures else 0


if __name__ == "__main__":
    sys.exit(main())
