#!/usr/bin/env python3
"""The `Test` job of `.github/workflows/ci.yml`: one answer for the jobs the tests are split into.

GitHub counts a job that was skipped as passed, and skips a job whose need failed. So the job that answers for the others runs whatever became of them, and
passes only if each of them ran and succeeded. For a pull request of pages alone (`changes` answered `code=false`, scripts/ci-changes.py) it
passes only if each was left out. NEEDS is the workflow's `toJSON(needs)`.

Run: NEEDS='…' GITHUB_EVENT_NAME=pull_request python3 scripts/ci-gate.py     --self-test: its cases
"""
import json
import os
import re
import sys
from pathlib import Path


def faults(needs: dict, event: str) -> list[str]:
    jobs = {name: job or {} for name, job in needs.items()}
    changes = jobs.pop("changes", {})
    code = (changes.get("outputs") or {}).get("code")
    if changes.get("result") != "success" or code not in ("true", "false"):
        return [f"changes: {changes.get('result') or 'no result'}, code={code!r}: whether the tests were needed is not known"]
    if code == "false" and event != "pull_request":
        return [f"changes: code='false' on {event or 'an unnamed event'}, where everything runs"]
    if not jobs:
        return ["no job to answer for"]
    want = "success" if code == "true" else "skipped"
    return [f"{name}: {job.get('result') or 'no result'}, not {want}" for name, job in jobs.items() if job.get("result") != want]


def self_test() -> None:
    PR, ok, out = "pull_request", {"result": "success"}, {"result": "skipped"}
    said = lambda code, result="success": {"result": result, "outputs": {"code": code}}
    for event in (PR, "push", "schedule"):
        assert faults({"changes": said("true"), "a": ok, "b": ok}, event) == []
        for result in ("failure", "cancelled", "skipped", "", None):
            assert len(faults({"changes": said("true"), "a": ok, "b": {"result": result}}, event)) == 1, result
    assert faults({"changes": said("false"), "a": out, "b": out}, PR) == []
    for result in ("success", "failure", "cancelled", None):
        assert faults({"changes": said("false"), "a": out, "b": {"result": result}}, PR), result
    assert faults({"changes": said("false"), "a": out}, "push") and faults({"changes": said("false"), "a": out}, "")
    # No answer is no leave to skip.
    for changes in (None, {}, ok, said(""), said(None), said("true", "failure"), said("false", "cancelled"), {"result": "success", "outputs": {}}):
        assert faults({"changes": changes, "a": out}, PR) and faults({"changes": changes, "a": ok}, PR), changes
    assert faults({"a": ok}, PR) and faults({}, PR) and faults({"changes": said("true")}, PR)
    # Each job that runs tests is answered for: one left out of `needs` could fail beside a green `Test`.
    workflow = (Path(__file__).parent.parent / ".github/workflows/ci.yml").read_text()
    split = set(re.findall(r"^  (test-[a-z-]+):$", workflow, re.M)) - {"test-universe", "test-coverage"}
    needs = re.search(r"^  test:\n(?:    .*\n)*?    needs: \[(.*)\]$", workflow, re.M)
    assert len(split) == 5 and needs and set(needs.group(1).split(", ")) == split | {"changes"}, (split, needs)
    print("ci-gate: self-test ok")


if __name__ == "__main__":
    if sys.argv[1:] == ["--self-test"]:
        self_test()
        sys.exit(0)
    found = faults(json.loads(os.environ["NEEDS"]), os.environ.get("GITHUB_EVENT_NAME", ""))
    for f in found:
        print(f"::error::{f}")
    print("ci-gate: " + (f"{len(found)} fault(s)" if found else "every job is as it must be"))
    sys.exit(bool(found))
