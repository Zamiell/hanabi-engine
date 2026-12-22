"""Keep the nextest tiers complementary so every test runs in some CI job."""

import re
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import test_tiers
from repo import ROOT
from workflow import checked_in_known_failures

CONFIG = ROOT / ".config/nextest.toml"
WORKFLOWS = ROOT / ".github/workflows"


def default_filters(text: str) -> dict[str, str]:
    """Each profile's `default-filter`, whitespace removed (Python 3.10 lacks tomllib)."""
    filters = {}
    for section in re.split(r"^\[", text, flags=re.MULTILINE)[1:]:
        header, _, body = section.partition("]")
        match = re.search(r'default-filter\s*=\s*("""(.*?)"""|"(.*?)")', body, re.DOTALL)
        if header.startswith("profile.") and match:
            value = match.group(2) if match.group(2) is not None else match.group(3)
            filters[header.removeprefix("profile.")] = "".join(value.split())
    return filters


class TestTierTests(unittest.TestCase):
    def test_standard_and_slow_tiers_partition_the_suite(self) -> None:
        filters = default_filters(CONFIG.read_text())
        slow = filters["slow"]
        self.assertTrue(slow, "the slow tier must name its tests")
        self.assertEqual(filters["default"], f"not({slow})")
        self.assertEqual(filters["full"], "all()")

    def test_nextest_filters_are_generated_from_the_slow_list(self) -> None:
        names = test_tiers.slow_tests()
        self.assertEqual(len(names), len(set(names)), "a slow test is listed twice")
        config = CONFIG.read_text()
        self.assertEqual(
            config, test_tiers.render(config, names), "run scripts/test_tiers.py --write"
        )

    def test_checked_in_known_failures_are_slow_tier_tests(self) -> None:
        # `check.sh --known-failures` runs them with the slow profile, and the
        # blocking slow job excludes them; a non-slow entry would run nowhere.
        slow = default_filters(CONFIG.read_text())["slow"]
        known = checked_in_known_failures()
        self.assertTrue(known)
        self.assertEqual(len(known), len(set(known)))
        for name in known:
            self.assertIn(f"test(={name})", slow)

    def test_ci_runs_tests_only_through_check_scripts(self) -> None:
        # A raw `cargo nextest` or `cargo test` in CI bypasses the tiers and the
        # known-failure list that `scripts/workflow.py ci` compares against.
        ci = (WORKFLOWS / "ci.yml").read_text()
        for workflow in WORKFLOWS.glob("*.yml"):
            text = workflow.read_text()
            self.assertNotRegex(text, r"cargo\s+(\+\S+\s+)?(nextest|test)\b", workflow.name)
        for mode in ("scripts/check.sh\n", "scripts/check.sh --slow", "--known-failures"):
            self.assertIn(mode, ci)


if __name__ == "__main__":
    unittest.main()
