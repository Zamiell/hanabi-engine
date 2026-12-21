# Future-card quality: September 15, 2026

> Historical report from September 15, 2026; counts, versions and links reflect
> that time and are not maintained.

The current comparison rules are in
[future-card quality](../future-card-quality.md).

## Reviewed opening

At
[p4v0s1, #1](https://hanab.live/shared-replay-json/415ifirpxqufunsxcwgc-tbokayavlbjdgwqvekus-pdfanhhmkrpml,03tdeh-sbxckceeeisbkdegfjep-edgcelevwbereseyocwa-eueofaefobfmew1a1den-fbeze2xae7fqfxf3f4f5-f0lceGodeIeFecetfEe1-,0#1).
the raw clue priorities were 596 for the 3 Bluff and 500 for the 4 Charm;
without the erroneous dominance pruning, the Bluff won.

## Validation and remaining disagreement

All 52 actions in p4v0s1 agree again, without editing the fixture. The full
non-fail-fast Rust run completed in 249.04 seconds: 333 passed, 3 failed, 28
skipped. `scripts/check.sh` passes formatting/build/Clippy but stops at the
existing red-3 inference assertion. The separately run documentation, Python
typing/tests, and dead-public-code checks pass.

The three failures are the same inverse-planning failures documented in the
[removal report](audit-removal-results.md), not regressions introduced here. The
next action disagreement remains
[p4v0s2, turn 37](https://hanab.live/shared-replay-json/415wpiksfxldvautbukq-caxdvrochugihfywsepn-qjnmflmaprgbk,03obpd-elepgcsdejwaeaxaeken-ftehsaerebsceqsbewee-eiemkdegfse4kce5pafo-e1ffe3gbece8tbobfdeE-fukceDexeC,0#37):
Alice clues 5s to Bob instead of playing y4 (#2), because her possibilities
remain y4/g4 after removal of the inference from a declined alternative clue.
The candidate scores and interpretations in that report were rechecked and are
unchanged. That removed inference was not restored as part of these
rank/distance comparisons.
