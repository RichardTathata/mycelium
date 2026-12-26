"""
`consistent_set` / `cross_group_propose` surface the gateway's `local_durability`: what the commit established on the
gateway node's own disk. No node needed — a stub answers with the JSON shapes the gateway emits.
"""

from __future__ import annotations

import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import pytest

from mycelium import CommitResult, MyceliumAgent


class _Stub(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    reply: dict = {"ok": True, "local_durability": "on_disk"}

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


GROUPS = [{"group": "a", "quorum": 0.5}]


@pytest.mark.parametrize("reply,durability,error,on_disk", [
    ({"ok": True, "local_durability": "on_disk"}, "on_disk", None, True),
    # No persistence on that node: nothing was promised. Not a failure, and not on disk.
    ({"ok": True, "local_durability": "not_configured"}, "not_configured", None, False),
    # The node should have written it and could not say it had: a disk fault there, and a committed value.
    ({"ok": True, "local_durability": "failed",
      "local_durability_error": "the commit's WAL append did not acknowledge"},
     "failed", "the commit's WAL append did not acknowledge", False),
    # The node's log had not answered when the write stopped waiting for it: not on disk as far as anybody knows, and
    # not failed, so no error.
    ({"ok": True, "local_durability": "unknown", "local_durability_detail": "the log did not answer within 5s"},
     "unknown", None, False),
    # A 2.x gateway older than 2.8.0 says `persisted` alone, which cannot tell the first two apart: not read.
    ({"ok": True, "persisted": True}, None, None, False),
])
def test_local_durability_is_surfaced(port, reply, durability, error, on_disk):
    _Stub.reply = reply
    with MyceliumAgent("127.0.0.1", port) as agent:
        r1 = agent.consistent_set("k", b"v")
        r2 = agent.cross_group_propose("slot", b"v", GROUPS)
    for r in (r1, r2):
        assert isinstance(r, CommitResult)
        assert r.local_durability == durability
        assert r.local_durability_error == error
        assert r.local_durability_detail == reply.get("local_durability_detail")
        assert r.on_disk is on_disk


@pytest.mark.parametrize("durability", ["on_disk", "not_configured", "failed", "unknown"])
def test_a_commit_result_has_no_persisted_and_no_truth_value(durability):
    """``persisted`` is gone, and so is the truth value that was ``persisted is True``: with neither defined, every
    result, a failed one included, would be true. Seen failing first (2026-12-25) with the field still there."""
    r = CommitResult(local_durability=durability)
    with pytest.raises(AttributeError):
        r.persisted  # noqa: B018
    with pytest.raises(TypeError, match="local_durability"):
        bool(r)


def test_failed_commit_still_raises(port):
    _Stub.reply = {"ok": False, "error": "superseded"}
    with MyceliumAgent("127.0.0.1", port) as agent:
        with pytest.raises(RuntimeError, match="superseded"):
            agent.consistent_set("k", b"v")
        with pytest.raises(RuntimeError):
            agent.cross_group_propose("slot", b"v", GROUPS)
