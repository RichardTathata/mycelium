"""The tuple space's and the blackboard's clients against a node that serves both.

    cargo run --example companions_node --features gateway,compliance -- 9331 9332
    MYCELIUM_COMPANIONS_PORT=9332 pytest mycelium-py/tests/live/test_companions.py

What only a node can show: that an id and a claim come back as the node reads them, and what it refuses. Skips itself without
MYCELIUM_COMPANIONS_PORT; with MYCELIUM_LIVE_REQUIRED set that is an error instead (conftest.py).
"""

import os
import re
import uuid

import httpx
import pytest

from mycelium import MyceliumAgent, TupleSpace, audit_stands
from mycelium.blackboard import Blackboard, BlackboardNotFoundError
from mycelium.tuple import TupleNotFoundError

PORT = os.getenv("MYCELIUM_COMPANIONS_PORT")
pytestmark = pytest.mark.skipif(not PORT, reason="MYCELIUM_COMPANIONS_PORT not set: needs `companions_node`")


@pytest.fixture
def space() -> TupleSpace:
    return TupleSpace("127.0.0.1", int(PORT or 0), ns="live")


@pytest.fixture
def board() -> Blackboard:
    return Blackboard("127.0.0.1", int(PORT or 0), ns="live")


@pytest.fixture
def name() -> str:
    """A stage, or a kind of fact, that no other test uses."""
    return uuid.uuid4().hex


async def test_an_item_keeps_its_id_and_goes_up_a_hop(space, name):
    put = await space.put(name, b"one")
    assert re.fullmatch(r"[0-9a-f]{32}\.0", put)
    assert await space.take(name, timeout_secs=5) == (put, b"one")
    after = await space.complete(put, name + "-2", b"two")
    assert after == put[:-1] + "1"
    with pytest.raises(TupleNotFoundError):
        await space.ack(put)  # that hop is over
    assert await space.take(name + "-2", timeout_secs=5) == (after, b"two")
    assert (await space.depth(name + "-2"))[name + "-2"] == {"depth": 0, "waiters": 0, "inflight": 1}
    await space.ack(after)
    with pytest.raises(TimeoutError):
        await space.take(name + "-2", timeout_secs=0)


async def test_an_item_that_no_worker_had_is_not_finished(space, name):
    put = await space.put(name, b"x")
    with pytest.raises(TupleNotFoundError):
        await space.ack(put)
    assert (await space.take(name, timeout_secs=5))[0] == put
    await space.ack(put)


async def test_a_keyed_item_goes_to_its_key(space, name):
    put = await space.put_keyed(name, "k", b"x")
    with pytest.raises(TimeoutError):
        await space.take(name, timeout_secs=0)
    assert await space.take_by_key(name, "k", timeout_secs=5) == (put, b"x")
    await space.ack(put)


async def test_a_claim_acks_a_fact_and_its_id_does_not(board, name):
    fact = await board.post({"kind": name}, b"3.2 kWh")
    assert re.fullmatch(r"[0-9a-f]{32}", fact)
    assert await board.read({"kind": name}) == [(fact, {"kind": name}, b"3.2 kWh")]
    with pytest.raises(BlackboardNotFoundError):
        await board.ack(fact + ".1")  # made up: nobody has claimed it
    claimed = await board.claim({"kind": name})
    assert claimed is not None
    claim, attributes, payload = claimed
    assert claim.startswith(fact + ".") and (attributes, payload) == ({"kind": name}, b"3.2 kWh")
    assert await board.claim({"kind": name}) is None
    with pytest.raises(httpx.HTTPStatusError) as refused:
        await board.ack(fact)  # what every reader knows
    assert refused.value.response.status_code == 400
    await board.release(claim)
    again = await board.claim({"kind": name})
    assert again is not None and again[0].startswith(fact + ".") and again[0] != claim
    await board.ack(again[0])
    with pytest.raises(BlackboardNotFoundError):
        await board.ack(again[0])
    assert await board.read({"kind": name}) == []


@pytest.mark.parametrize("route,body", [
    ("tuple/ack", {}), ("tuple/complete", {"next_stage": "s", "next_payload_b64": ""}), ("bb/ack", {}), ("bb/release", {}),
])
def test_a_2x_id_is_refused_by_name(route, body):
    answer = httpx.post(f"http://127.0.0.1:{PORT}/gateway/{route}", json={"ns": "live", "id": 1_734_000_000_000_123, **body})
    assert answer.status_code == 400
    assert "2.x" in answer.json()["error"] and "update the client" in answer.json()["error"]


def test_the_nodes_audit_record_stands_on_its_current_key() -> None:
    answer = MyceliumAgent("127.0.0.1", int(PORT or 0)).audit(limit=100)
    [stream] = answer["streams"]
    record = next(r for r in stream["records"] if (r["principal"], r["target"]) == ("node:companions", "live"))
    assert audit_stands(record), record
    assert (record["standing"]["basis"], record["standing"]["key"]) == ("current_key", "current")
    assert stream["standing"] == {"attested:current_key": stream["count"]}
    assert answer["refusals_not_recorded"]["presenters"] == 0


def test_a_request_nobody_made_has_no_rows() -> None:
    assert MyceliumAgent("127.0.0.1", int(PORT or 0)).grants_issued("no-such-request") == []
