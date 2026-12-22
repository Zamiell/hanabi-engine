"""Generate the nextest tier filters from `.config/slow-tests.txt`.

The default profile's filter must be the exact negation of the slow profile's,
so both are written from one list: edit `.config/slow-tests.txt`, then run
`python3 scripts/test_tiers.py --write`. Without `--write` it only checks that
`.config/nextest.toml` is current (scripts/tests/test_test_tiers.py runs it).
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

from repo import ROOT

SLOW_TESTS = ROOT / ".config" / "slow-tests.txt"
CONFIG = ROOT / ".config" / "nextest.toml"
BLOCK = re.compile(
    r'(\[profile\.(default|slow)\]\n(?:[^\[]*?\n)?default-filter = """\n)(.*?)(""")', re.DOTALL
)


def slow_tests() -> list[str]:
    """Test paths in the slow-tier list (blank lines and `#` comments skipped)."""
    lines = (line.split("#", 1)[0].strip() for line in SLOW_TESTS.read_text().splitlines())
    return [line for line in lines if line]


def slow_filter(names: list[str], indent: str) -> str:
    """One `test(=path)` term per line, joined with `|`."""
    terms = [f"{indent}test(={name})" for name in names]
    return " |\n".join(terms) + "\n"


def render(config: str, names: list[str]) -> str:
    """`config` with both tier filters regenerated from `names`."""

    def replace(match: re.Match[str]) -> str:
        if match.group(2) == "slow":
            body = slow_filter(names, "  ")
        else:
            body = "not (\n" + slow_filter(names, "  ") + ")\n"
        return match.group(1) + body + match.group(4)

    rendered, count = BLOCK.subn(replace, config)
    if count != 2:
        raise ValueError(f"expected the default and slow filters in {CONFIG}, found {count}")
    return rendered


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--write", action="store_true", help="rewrite .config/nextest.toml")
    args = parser.parse_args()
    names = slow_tests()
    if len(names) != len(set(names)):
        print(f"{SLOW_TESTS} lists a test twice", file=sys.stderr)
        return 1
    current = CONFIG.read_text()
    expected = render(current, names)
    if args.write:
        CONFIG.write_text(expected)
        return 0
    if current != expected:
        print(f"{CONFIG} is stale: run python3 scripts/test_tiers.py --write", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
