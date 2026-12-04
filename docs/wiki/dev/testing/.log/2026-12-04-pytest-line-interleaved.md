## [2026-12-04] ingest | #888: a pytest progress line split by a stub server's traceback read as not executed

**CI run 47353717851, the Python SDK job.** `test_possession.py`'s slow-read test leaves a request behind when its
wait gives up (by design: the read takes 1.5 s, the wait 0.4 s). The stub's late reply met a closed socket, and
`socketserver` printed a `BrokenPipeError` traceback on stderr between the next test's id and its verdict, which
pytest writes separately: `…test_protected_key.py::…[set_with_min_acks] Traceback (most recent call last):` … `PASSED
[ 41%]`. `scripts/ci-test-coverage.py` matched only a line holding both, so the test, which passed, was counted not
executed. Both halves fixed: the stub drops a reply to a client that left (`the_stub_takes_a_client_that_left_before_its_reply_as_normal`,
which raised `BrokenPipeError` before), and the parser holds an id without a verdict for the next bare verdict and
finds an id anywhere on a line (the self-test's `pytest-interleaved` case, which failed before). Against the run's own
log the old parser counted 639 Python results, the new 640 — the one test, and nothing else moved.

Durable knowledge on the [verification-policy page](../verification-policy.md) § The record.
