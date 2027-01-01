"""
`set()` returns the receipt `POST /gateway/kv` has answered since v2.16.0 — rung 1 always, rung 2 as
`local_durability` — instead of discarding it (zero-gaps Z7; the doc-coverage matrix carried the gap
since run 18). No node needed: a stub answers with the JSON the gateway emits.
"""

from __future__ import annotations

import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pytest

from mycelium import KvReceipt, MyceliumAgent, TooFewReplicasError, WriteSupersededError


class _Stub(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    reply: dict = {"ok": True}

    def do_POST(self) -> None:  # noqa: N802
        self.rfile.read(int(self.headers.get("Content-Length", 0)))
        data = json.dumps(_Stub.reply).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *_: object) -> None:
        pass


@pytest.fixture
def port():
    server = ThreadingHTTPServer(("127.0.0.1", 0), _Stub)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        yield server.server_address[1]
    finally:
        server.shutdown()


def test_set_carries_the_causal_fields_and_the_receipt_echoes_them(port):
    # Adopter-surface X4: `correlation` and `parent` at the body's top level, echoed by the gateway.
    h = "cd" * 32
    _Stub.reply = {"ok": True, "operation_id": "op-1", "local_durability": "on_disk", "correlation": "run-1", "parent": h}
    with MyceliumAgent("127.0.0.1", port) as agent:
        r = agent.set("k", b"v", correlation="run-1", parent=h)
    assert (r.correlation, r.parent) == ("run-1", h)
    _Stub.reply = {"ok": True, "operation_id": "op-2", "local_durability": "on_disk"}
    with MyceliumAgent("127.0.0.1", port) as agent:
        r = agent.set("k", b"v")
    assert (r.correlation, r.parent) == (None, None)


@pytest.mark.parametrize("reply,operation_id,durability,error", [
    ({"ok": True, "operation_id": "op-7f3a", "local_durability": "on_disk"}, "op-7f3a", "on_disk", None),
    ({"ok": True, "operation_id": "op-7f3b", "local_durability": "failed",
      "local_durability_error": "the WAL append did not acknowledge"},
     "op-7f3b", "failed", "the WAL append did not acknowledge"),
    ({"ok": True, "operation_id": "op-7f3c", "local_durability": "unknown",
      "local_durability_detail": "the log did not answer within 5s"}, "op-7f3c", "unknown", None),
    ({"ok": True}, None, None, None),   # a pre-v2.16.0 gateway: a bare ok
])
def test_set_returns_the_receipt(port, reply, operation_id, durability, error):
    _Stub.reply = reply
    with MyceliumAgent("127.0.0.1", port) as agent:
        r = agent.set("k", b"v")
    assert isinstance(r, KvReceipt)
    assert r.operation_id == operation_id
    assert r.local_durability == durability
    assert r.local_durability_error == error
    assert r.local_durability_detail == reply.get("local_durability_detail")
    assert r.on_disk is (durability == "on_disk")


def test_a_quorum_writes_client_outwaits_the_nodes_own_write(monkeypatch):
    """The route writes locally first: up to 5 s for the node's log and 2 s for a gossip shard, before the
    ``timeout_secs`` it gives the peers. A client that gives up inside that reads a slow disk as a lost request."""
    agent = MyceliumAgent("127.0.0.1", 1)
    seen = []

    def sync(timeout=None):
        seen.append(timeout)
        raise ConnectionError("not dialled")

    monkeypatch.setattr(agent._pool, "sync", sync)
    with pytest.raises(ConnectionError):
        agent.set_with_min_acks("k", b"v", min_acks=1, timeout_secs=3.0)
    assert seen[0] > 3.0 + 7.0


def test_too_few_replicas_is_said_apart_from_a_timeout(port):
    """Waiting longer helps against the one and not against the other, so ``except TimeoutError`` catches only that one."""
    said = {"ok": False, "application": "applied", "acks_received": 1, "unknown_peers": 2, "peers_without_persistence": 2}
    with MyceliumAgent("127.0.0.1", port) as agent:
        _Stub.reply = {**said, "error": "too_few_replicas"}
        with pytest.raises(TooFewReplicasError) as e:
            agent.set_with_min_acks("k", b"v", min_acks=3)
        assert not isinstance(e.value, TimeoutError)
        assert (e.value.acks_received, e.value.unknown_peers, e.value.peers_without_persistence) == (1, 2, 2)
        _Stub.reply = {**said, "error": "timeout"}
        with pytest.raises(TimeoutError):
            agent.set_with_min_acks("k", b"v", min_acks=3)


def test_a_write_that_finds_a_newer_value_has_an_error_of_its_own(port):
    """It is not ``ok``, and no wait or peer would help, so neither of the other two errors may catch it."""
    _Stub.reply = {"ok": False, "error": "superseded", "application": "superseded", "acks_received": 0, "detail": "a newer value stands at the key"}
    with MyceliumAgent("127.0.0.1", port) as agent, pytest.raises(WriteSupersededError) as e:
        agent.set_with_min_acks("k", b"v", min_acks=1)
    assert not isinstance(e.value, (TimeoutError, TooFewReplicasError))
    assert (str(e.value), e.value.application) == ("a newer value stands at the key", "superseded")
