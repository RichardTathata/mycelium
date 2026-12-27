"""Until when a leadership holds (``elect_leader_receipt``, #1201): never past the lease's end, whatever the answer took.

The gateway answers ``lease_ends_in_ms``, counted from when it received the request. No node needed: a stub clock and a stub
answer stand for a slow election.
"""

from __future__ import annotations

import httpx
import pytest

from mycelium import Leadership, MyceliumAgent

ANSWER = {"ok": True, "leader": "127.0.0.1:1", "epoch": "9007199254740993", "basis": "decided",
          "expires_at_ms": 1_767_225_600_000, "lease_ends_in_ms": 30_000}


def elect(monkeypatch, answer: dict, took: float = 0.0, **options):
    """``elect_leader_receipt`` against ``answer``, which arrives ``took`` seconds after the request left at 1000.0."""
    clock, sent = [1000.0], {}

    def send(_client, request, **_):
        sent.update(httpx.Response(200, content=request.content).json())
        clock[0] += took
        return httpx.Response(200, json=answer, request=request)

    monkeypatch.setattr(httpx.Client, "send", send)
    monkeypatch.setattr("mycelium.agent.time.monotonic", lambda: clock[0])
    return MyceliumAgent("127.0.0.1", 1).elect_leader_receipt("g", **options), clock, sent


def test_the_deadline_counts_from_the_request_and_not_from_the_answer(monkeypatch):
    l, clock, sent = elect(monkeypatch, ANSWER, took=12.0, ttl_secs=29.5)
    assert sent == {"group": "g", "ttl_secs": 30}, "whole seconds, rounded up"
    assert (l.leader, l.epoch, l.basis, l.expires_at_ms) == ("127.0.0.1:1", 9007199254740993, "decided", 1_767_225_600_000)
    assert l.deadline == 1030.0, "PAST ITS LEASE: counted from the answer"
    assert l.seconds_left == 18.0 and not l.is_over
    clock[0] = 1030.0
    assert l.is_over and l.seconds_left == 0.0


def test_a_permanent_leadership_has_no_end(monkeypatch):
    l, clock, sent = elect(monkeypatch, {**ANSWER, "expires_at_ms": None, "lease_ends_in_ms": None})
    assert sent == {"group": "g"}
    clock[0] = 1e9
    assert l.deadline is None and l.seconds_left == float("inf") and not l.is_over


def test_a_gateway_that_does_not_say_is_not_read_as_permanent(monkeypatch):
    with pytest.raises(RuntimeError, match="older than 3.0.0.*may have become the leader"):
        elect(monkeypatch, {"ok": True, "leader": "127.0.0.1:1"})


def test_the_type_is_exported():
    assert Leadership.__module__ == "mycelium.agent"
