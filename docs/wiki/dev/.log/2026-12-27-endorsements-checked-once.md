## [2026-12-27] ingest | an endorsement is checked once, not at every change of roots

- **A test that waited on folds stalled in CI** (`tickets_are_answered_under_a_busy_fold_and_changing_roots`, #1200): every fold
  was cut. A fold answers only if it runs whole under one roots generation, and since records carry an endorsement a cold
  fold on a slow runner took as long as the test leaves between two changes. The time from a neighbouring test to this one went from
  7 to 8 s to 14 to 43 s with the endorsements, and nobody looked: a test close to its limit shows it in its duration first.
- **Uniform slowness did not explain it.** The pause between changes hardly grows with the cost of a check, and a fold grows by
  nine of them. A cost added to each check on a fast machine reproduced the failure, 778 of 780 folds cut at 5 ms.
- **The endorsement is the CA's signature, not the record's own**, so its verdict does depend on which CA key is asked. The key of
  the memory names the keys tried.
- A record judged outside a pass sat in the cache in front, so the pass never learnt it: the cache carries the finding too.
- Cold fold, optimised build, Apple M-series, before: 12 ms for 100 nodes, 134 ms for 1,000. The first fold after a start still costs that.
- **After review:** a verdict kept until the certificate's end date is wrong for a refusal. One pass with a clock far ahead left
  genuine nodes refused for the rest of a certificate's life, in the fold's cache and in the client certificates', where a clock
  far behind did the same. A verdict on dates holds on the side of them where it was reached (`CertSpan`).
- `scripts/ci-retest.sh` shows a retry while it runs.
- Pages: [security](../security.md).
