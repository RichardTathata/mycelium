"""A call that waits on consensus outlasts the gateway's own answer.

A proposal answers within 36 s with the substrate's defaults, and an election within 37 (``docs/guide/deprecations.md``
§278). A client that gives up at the 30 s every other request has reports a lost request where the gateway still had an
answer to give: who won, or that nobody did. No node needed: the deadline is read where the request would be sent.
"""

from __future__ import annotations

import httpx
import pytest

from mycelium import MyceliumAgent

CALLS = {
    "/gateway/overlay/consistent/set": lambda a: a.consistent_set("k", b"v"),
    "/gateway/overlay/lock/acquire": lambda a: a.distributed_lock("l"),
    "/gateway/overlay/elect": lambda a: a.elect_leader("g"),
    "/gateway/consensus/cross_group_propose": lambda a: a.cross_group_propose("s", b"v", [{"group": "g"}]),
    # The controls: one that proposes nothing, and one that reads.
    "/gateway/overlay/log/append": lambda a: a.append("s", b"v"),
    "/gateway/overlay/consistent/get": lambda a: a.consistent_get("k"),
}
CONSENSUS = list(CALLS)[:4]


def deadline(monkeypatch, agent: MyceliumAgent, path: str) -> float | None:
    """The read timeout httpx would send ``path``'s request with."""
    seen: dict[str, float | None] = {}

    def send(_client, request, **_):
        seen[request.url.path] = request.extensions["timeout"]["read"]
        raise httpx.ConnectError("not dialled", request=request)

    monkeypatch.setattr(httpx.Client, "send", send)
    with pytest.raises(httpx.ConnectError):
        CALLS[path](agent)
    return seen[path]


@pytest.mark.parametrize("path", CALLS)
def test_a_consensus_call_waits_45_seconds_and_every_other_call_30(monkeypatch, path):
    assert deadline(monkeypatch, MyceliumAgent("127.0.0.1", 1), path) == (45.0 if path in CONSENSUS else 30.0)


@pytest.mark.parametrize("path", CALLS)
@pytest.mark.parametrize("timeout", [2.0, 30.0, 120.0, None])
def test_the_callers_own_timeout_stands(monkeypatch, path, timeout):
    """30.0 too: a caller who writes the default's number has still chosen it."""
    assert deadline(monkeypatch, MyceliumAgent("127.0.0.1", 1, timeout), path) == timeout
