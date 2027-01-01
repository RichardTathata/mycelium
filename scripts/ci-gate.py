#!/usr/bin/env python3
"""The `Test` job of `.github/workflows/ci.yml`: one answer for the jobs the tests are split into.

GitHub counts a job that was skipped as passed, and skips a job whose need failed. So the job that answers for the others always runs, and
passes only if each of them ran and succeeded. NEEDS is the workflow's `toJSON(needs)`.

Run: NEEDS='{"test-rest": {"result": "success"}}' python3 scripts/ci-gate.py     --self-test: its cases
"""
import json
import os
import sys


def faults(needs: dict) -> list[str]:
    if not needs:
        return ["no job to answer for: `needs` is empty"]
    return [f"{name}: {(job or {}).get('result') or 'no result'}" for name, job in needs.items() if (job or {}).get("result") != "success"]


def self_test() -> None:
    ok = {"result": "success"}
    assert faults({"a": ok, "b": ok}) == []
    for result in ("failure", "cancelled", "skipped", "", None):
        assert faults({"a": ok, "b": {"result": result}}) == [f"b: {result or 'no result'}"], result
    assert faults({}) and faults({"a": None}) and faults({"a": {}})
    print("ci-gate: self-test ok")


if __name__ == "__main__":
    if sys.argv[1:] == ["--self-test"]:
        self_test()
        sys.exit(0)
    found = faults(json.loads(os.environ["NEEDS"]))
    for f in found:
        print(f"::error::{f}")
    print("ci-gate: " + (f"{len(found)} job(s) did not pass" if found else "every job passed"))
    sys.exit(bool(found))
