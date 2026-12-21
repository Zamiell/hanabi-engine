"""Local task/command timing and failure comparison; never changes check results."""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import time
import uuid
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
STORE = ROOT / "target" / "workflow"
ANSI = re.compile(r"\x1b\[[0-9;]*m")
FAILURE = re.compile(r"^\s*(?:FAIL|TIMEOUT|XPASS|LEAK)\s+\[[^]]*\]\s+(?:\([^)]*\)\s+)?(.+)$")
STAGE = re.compile(r"^CHECK TIMING: (.*): (\d+)s \(exit (\d+)\)$")
# `gh run view --log-failed` prefixes each line with "job<TAB>step<TAB>timestamp ".
CI_PREFIX = re.compile(r"^[^\t]*\t[^\t]*\t\ufeff?\S+Z ?")
CARGO_TEST_FAILURE = re.compile(r"^test (\S+) \.\.\. FAILED$")


def read_json(path: Path) -> dict[str, Any]:
    return json.loads(path.read_text())


def write_json(path: Path, value: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_suffix(".tmp")
    temporary.write_text(json.dumps(value, indent=2) + "\n")
    temporary.replace(path)


def git(*args: str) -> str:
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()


def identity() -> dict[str, str]:
    # The diff hash distinguishes successive dirty trees on the same commit.
    diff = subprocess.check_output(["git", "diff", "HEAD", "--binary"], cwd=ROOT)
    import hashlib

    return {
        "commit": git("rev-parse", "HEAD"),
        "diff_sha256": hashlib.sha256(diff).hexdigest(),
        "status": git("status", "--short"),
    }


def parse_log(text: str) -> tuple[list[str], dict[str, dict[str, int]]]:
    failures: set[str] = set()
    stages: dict[str, dict[str, int]] = {}
    for line in ANSI.sub("", text).splitlines():
        failure = FAILURE.match(line)
        stage = STAGE.match(line)
        if failure:
            failures.add(failure[1])
        if stage:
            stages[stage[1]] = {"seconds": int(stage[2]), "exit_code": int(stage[3])}
    return sorted(failures), stages


def parse_ci_log(text: str) -> list[str]:
    """Failing test paths in a GitHub Actions failed-job log, from nextest
    (`FAIL [..] binary path`) and `cargo test` (`test path ... FAILED`)."""
    failures: set[str] = set()
    for line in ANSI.sub("", text).splitlines():
        line = CI_PREFIX.sub("", line).strip()
        nextest = FAILURE.match(line)
        cargo = CARGO_TEST_FAILURE.match(line)
        if nextest:
            failures.add(nextest[1].split(" ", 1)[-1])
        elif cargo:
            failures.add(cargo[1])
    return sorted(failures)


def ci_status() -> int:
    """Compare the latest finished CI run on this branch with the recorded
    baseline. Returns 1 when it reports anything the baseline does not explain."""

    def gh(*args: str) -> str:
        return subprocess.check_output(
            ["gh", *args], cwd=ROOT, text=True, stderr=subprocess.DEVNULL
        )

    try:
        branch = git("rev-parse", "--abbrev-ref", "HEAD")
        runs = json.loads(
            gh(
                "run",
                "list",
                "--branch",
                branch,
                "--workflow",
                "CI",
                "--limit",
                "20",
                "--json",
                "databaseId,status,conclusion,headSha,url",
            )
        )
    except (OSError, subprocess.CalledProcessError, json.JSONDecodeError):
        print("CI: status unavailable (gh failed); check GitHub Actions manually.")
        return 0
    pending = [run for run in runs if run["status"] != "completed"]
    finished = [
        run for run in runs if run["status"] == "completed" and run["conclusion"] != "cancelled"
    ]
    if pending:
        print(f"CI: run in progress for {pending[0]['headSha'][:7]}: {pending[0]['url']}")
    if not finished:
        print("CI: no finished run on this branch.")
        return 0
    run = finished[0]
    where = f"{run['headSha'][:7]} ({run['url']})"
    if run["conclusion"] == "success":
        print(f"CI: passed at {where}.")
        return 0
    path = STORE / "failure-baseline.json"
    baseline = (
        {name.split(" ", 1)[-1] for name in read_json(path)["failures"]} if path.exists() else set()
    )
    run_id = str(run["databaseId"])
    jobs = json.loads(gh("run", "view", run_id, "--json", "jobs"))["jobs"]
    failed_jobs = [job["name"] for job in jobs if job["conclusion"] == "failure"]
    failures = parse_ci_log(gh("run", "view", run_id, "--log-failed"))
    new = [name for name in failures if name not in baseline]
    print(f"CI: {run['conclusion']} at {where}; failed jobs: {', '.join(failed_jobs) or 'none'}.")
    print(f"CI: {len(failures) - len(new)} failing tests are in the baseline.")
    if new:
        print("CI: NEW failures not in the baseline (fix these first):")
        for name in new:
            print(f"  {name}")
    elif not failures:
        print("CI: NEW failure outside the test suite (no failing tests parsed); read the job log.")
    return 1 if new or not failures else 0


def failure_delta(current: list[str], baseline: list[str]) -> dict[str, list[str]]:
    return {
        "new": sorted(set(current) - set(baseline)),
        "still_failing": sorted(set(current) & set(baseline)),
        "no_longer_reported": sorted(set(baseline) - set(current)),
    }


def active_task() -> dict[str, Any] | None:
    path = STORE / "active.json"
    return read_json(path) if path.exists() else None


def run_command(label: str, command: list[str]) -> int:
    if command[:1] == ["--"]:
        command = command[1:]
    if not command:
        raise ValueError("run requires a command after --")
    STORE.mkdir(parents=True, exist_ok=True)
    run_id = uuid.uuid4().hex
    task = active_task()
    record: dict[str, Any] = {
        "kind": "command",
        "id": run_id,
        "label": label,
        "task_id": task["id"] if task else None,
        "command": command,
        "started": time.time(),
        **identity(),
    }
    log_path = STORE / f"{run_id}.log"
    started = time.monotonic()
    code = 127
    try:
        with log_path.open("w") as log:
            with subprocess.Popen(
                command,
                cwd=ROOT,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
                errors="replace",
            ) as process:
                assert process.stdout is not None
                try:
                    for line in process.stdout:
                        sys.stdout.write(line)
                        sys.stdout.flush()
                        log.write(line)
                    code = process.wait()
                except KeyboardInterrupt:
                    process.terminate()
                    try:
                        process.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()
                    code = 130
    finally:
        record.update(
            seconds=time.monotonic() - started,
            finished=time.time(),
            exit_code=code,
            log=str(log_path),
        )
        failures, stages = parse_log(log_path.read_text() if log_path.exists() else "")
        record.update(failures=failures, stages=stages)
        baseline = STORE / "failure-baseline.json"
        # Compare only full runs that reached the end. A focused run cannot
        # establish that omitted tests have been fixed.
        complete = "Final ownership" in stages and "Rust tests" in stages
        if label == "check-full" and complete and baseline.exists():
            record["failure_delta"] = failure_delta(failures, read_json(baseline)["failures"])
            print(
                "Failure comparison (does not waive failures):", json.dumps(record["failure_delta"])
            )
        write_json(STORE / f"{run_id}.json", record)
        print(f"WORKFLOW: {label}: {record['seconds']:.2f}s; exit {code}; record {run_id}")
    return code if code >= 0 else 128 - code


def known_filter() -> str:
    """A nextest filterset for the recorded baseline's failures, for excluding
    already-known failures from focused runs (`-E 'EXPR - KNOWN'`). Without a
    baseline it matches nothing, so nothing is excluded."""
    path = STORE / "failure-baseline.json"
    names = read_json(path)["failures"] if path.exists() else []
    # A failure is "<binary> <test path>"; match on the test path.
    terms = [f"test(={name.split(' ', 1)[-1]})" for name in names]
    return "(" + " | ".join(terms) + ")" if terms else "none()"


def union_seconds(intervals: list[tuple[float, float]]) -> float:
    total = 0.0
    end = float("-inf")
    for start, finish in sorted(intervals):
        total += max(0.0, finish - max(start, end))
        end = max(end, finish)
    return total


def report() -> None:
    records = [
        read_json(path)
        for path in STORE.glob("*.json")
        if path.name not in {"active.json", "failure-baseline.json"}
    ]
    for task in sorted((r for r in records if r.get("kind") == "task"), key=lambda r: r["started"]):
        runs = [r for r in records if r.get("kind") == "command" and r.get("task_id") == task["id"]]
        command_time = union_seconds([(r["started"], r["finished"]) for r in runs])
        waits = task.get("waits", [])
        print(
            json.dumps(
                {
                    "task": task["label"],
                    "id": task["id"],
                    "started": task["started"],
                    "elapsed_seconds": task["finished"] - task["started"],
                    "command_wall_seconds": command_time,
                    "recorded_wait_seconds": union_seconds([tuple(w) for w in waits]),
                    "full_runs": sum(r["label"] == "check-full" for r in runs),
                    "commands": [
                        {"label": r["label"], "seconds": r["seconds"], "exit_code": r["exit_code"]}
                        for r in runs
                    ],
                }
            )
        )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="operation", required=True)
    commands.add_parser("start").add_argument("label")
    for name in ("finish", "wait-start", "wait-end", "report"):
        commands.add_parser(name)
    baseline = commands.add_parser(
        "baseline", help="Explicitly record failures from a completed full-check log"
    )
    baseline.add_argument("log", type=Path)
    baseline.add_argument("--revision", required=True, help="Revision that produced the log")
    commands.add_parser(
        "known-filter", help="Print a nextest filterset matching the baseline's failing tests"
    )
    commands.add_parser(
        "ci", help="Compare the latest finished CI run on this branch with the baseline"
    )
    run = commands.add_parser("run")
    run.add_argument("--label", required=True)
    run.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    if args.operation == "run":
        return run_command(args.label, args.command)
    if args.operation == "report":
        report()
        return 0
    if args.operation == "known-filter":
        print(known_filter())
        return 0
    if args.operation == "ci":
        return ci_status()
    if args.operation == "baseline":
        failures, stages = parse_log(args.log.read_text())
        if "Final ownership" not in stages or "Rust tests" not in stages:
            raise ValueError("baseline requires a completed full-check log")
        write_json(
            STORE / "failure-baseline.json",
            {
                "revision": args.revision,
                "log": str(args.log.resolve()),
                "failures": failures,
                "stages": stages,
            },
        )
        print(
            f"Recorded {len(failures)} failing tests; this does not change any check exit status."
        )
        return 0
    task = active_task()
    if args.operation == "start":
        if task:
            raise ValueError("a task is already active; finish it before starting another")
        task = {
            "kind": "task",
            "id": uuid.uuid4().hex,
            "label": args.label,
            "started": time.time(),
            "waits": [],
            **identity(),
        }
        # The slow tier runs only in CI; surface what the last push broke.
        ci_status()
    else:
        if not task:
            raise ValueError("no active task")
        if args.operation == "wait-start":
            if "wait_started" in task:
                raise ValueError("already recording a wait")
            task["wait_started"] = time.time()
        elif args.operation == "wait-end":
            if "wait_started" not in task:
                raise ValueError("no wait is active")
            task["waits"].append([task.pop("wait_started"), time.time()])
        elif args.operation == "finish":
            task["finished"] = time.time()
            if "wait_started" in task:
                task["waits"].append([task.pop("wait_started"), task["finished"]])
            write_json(STORE / f"{task['id']}.json", task)
            (STORE / "active.json").unlink()
            report()
            return 0
    write_json(STORE / "active.json", task)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (ValueError, OSError) as error:
        print(f"workflow: {error}", file=sys.stderr)
        sys.exit(1)
