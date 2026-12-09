"""Keep the nextest tiers complementary so every test runs in some CI job."""

from pathlib import Path
import re
import unittest

CONFIG = Path(__file__).resolve().parents[2] / ".config/nextest.toml"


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


if __name__ == "__main__":
    unittest.main()
