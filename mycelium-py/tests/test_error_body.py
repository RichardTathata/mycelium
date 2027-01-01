"""A refusal by the tuple or board gateway shows the reason the node gave, its limit included. No node needed."""

import asyncio

import httpx
import pytest

from mycelium import TupleSpace
from mycelium.blackboard import Blackboard

REASON = "payload of 11534336 bytes does not fit a frame; the limit here is 10420196"

CALLS = [
    lambda: TupleSpace("127.0.0.1", 1).put("s", b"x"),
    lambda: TupleSpace("127.0.0.1", 1).put_keyed("s", "k", b"x"),
    lambda: TupleSpace("127.0.0.1", 1).complete("00000000000000000000000000000001.0", "s", b"x"),
    lambda: Blackboard("127.0.0.1", 1).post({"k": "v"}, b"x"),
]


def _answer_with(monkeypatch, status, **content):
    async def send(self, request, **_):
        return httpx.Response(status, request=request, **content)

    monkeypatch.setattr(httpx.AsyncClient, "send", send)


@pytest.mark.parametrize("call", CALLS)
def test_a_refusal_shows_the_nodes_reason(monkeypatch, call):
    _answer_with(monkeypatch, 413, json={"error": REASON})
    with pytest.raises(httpx.HTTPStatusError) as told:
        asyncio.run(call())
    assert REASON in str(told.value) and "413" in str(told.value)
    assert told.value.response.status_code == 413


@pytest.mark.parametrize("content", [{"text": "length limit exceeded"}, {"json": ["length limit exceeded"]}])
def test_a_body_that_is_not_the_gateways_json_is_shown_as_it_is(monkeypatch, content):
    _answer_with(monkeypatch, 413, **content)
    with pytest.raises(httpx.HTTPStatusError, match="length limit exceeded"):
        asyncio.run(CALLS[0]())


def test_an_empty_body_leaves_httpxs_message(monkeypatch):
    _answer_with(monkeypatch, 502)
    with pytest.raises(httpx.HTTPStatusError, match="502"):
        asyncio.run(CALLS[0]())
