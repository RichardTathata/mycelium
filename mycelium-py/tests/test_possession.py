"""A grant held by a client, and the SDK's ``tools/call`` and A2A clients signing as it (identity-and-lifecycle I1).

The possession vector — ``tests/fixtures/possession/vector.json`` — is shared with the gateway's Rust tests (which
check it with the gateway's own functions and verifier) and the TypeScript SDK. The clients are run against a stub
that records what they sent; the signatures in it are verified here, as the provider would.
"""
from __future__ import annotations

import base64
import hashlib
import json
import struct
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey

from mycelium import (A2aClient, ClientSigner, GrantNotIssuedError, McpClient, a2a_binding, arguments_digest,
                      client_signature_message, mandate_canonical_bytes, mandate_digest, mandate_request_bytes, mcp_binding,
                      possession_message)

VECTOR = json.loads((Path(__file__).resolve().parents[2] / "tests" / "fixtures" / "possession" / "vector.json").read_text())
HOLDER = bytes.fromhex(VECTOR["holder_seed_hex"])


def _verify(key_b64: str, message: bytes, sig_b64: str) -> None:
    Ed25519PublicKey.from_public_bytes(base64.b64decode(key_b64)).verify(base64.b64decode(sig_b64), message)


def test_the_possession_vector_is_rebuilt_from_its_inputs():
    mandate = VECTOR["grant"]["mandate"]
    assert mandate_canonical_bytes(mandate).hex() == VECTOR["mandate_canonical_hex"]
    assert mandate_digest(mandate).hex() == VECTOR["mandate_digest_hex"]
    assert arguments_digest(VECTOR["arguments"]).hex() == VECTOR["arguments_digest_hex"]
    request = mandate_request_bytes(VECTOR["operation"], VECTOR["resource"], arguments_digest(VECTOR["arguments"]))
    assert request.hex() == VECTOR["request_hex"]
    assert possession_message(mandate, request).hex() == VECTOR["possession_message_hex"]
    # The issuer signs the mandate's bytes as `mandate/grant` for one fleet (docs/reference/signatures.md).
    carried, issuer = base64.b64decode(VECTOR["grant"]["signature"]), base64.b64decode(VECTOR["issuer_key_b64"])
    key_id = hashlib.sha256(b"mycelium/key/v3\0\x01" + issuer).digest()
    head = b"mycelium/sig/v3\0\x01" + bytes([len("mandate/grant")]) + b"mandate/grant\x01" + bytes.fromhex(VECTOR["fleet_id_hex"]) + key_id
    signed = head + struct.pack("<Q", len(mandate_canonical_bytes(mandate))) + mandate_canonical_bytes(mandate)
    assert carried[:9] == b"\x01" + key_id[:8]
    _verify(VECTOR["issuer_key_b64"], signed, base64.b64encode(carried[9:]).decode())


def test_the_mandate_digest_is_rfc_8785_and_a_float_grant_is_admitted():
    # Identity-and-lifecycle I3 (section 9 O1): the digest is RFC 8785 - floats in exponent form, a key outside the BMP -
    # as the gateway's own arguments_digest computes it in Rust; an unsafe integer is refused; and the proof for a
    # grant bound to floats is the one the vector pins, which the gateway's verifier accepts.
    import hashlib
    for case in VECTOR["digest_cases"]:
        assert arguments_digest(case["arguments"]).hex() == case["digest_hex"], case["canonical"]
        assert hashlib.sha256(case["canonical"].encode()).hexdigest() == case["digest_hex"]
    for raw in VECTOR["unsafe_cases"]:
        with pytest.raises(ValueError, match="2\\^53"):
            arguments_digest(json.loads(raw))
    f = VECTOR["float_grant"]
    assert arguments_digest(f["arguments"]).hex() == f["arguments_digest_hex"]
    proof = ClientSigner(HOLDER, VECTOR["principal"]).prove_possession(f["grant"], VECTOR["operation"], VECTOR["resource"], f["arguments"])
    assert proof["possession"] == f["possession_b64"]


def test_two_threads_never_sign_with_one_counter():
    # #744's review, item 2: the counter is taken under a lock.
    signer = ClientSigner(HOLDER, VECTOR["principal"])
    seen: list = []
    barrier = threading.Barrier(8)

    def sign() -> None:
        barrier.wait()
        seen.extend(signer.sign("tools/call", "tool:x", bytes(32))["cn"]["c"] for _ in range(200))

    threads = [threading.Thread(target=sign) for _ in range(8)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert sorted(seen) == list(range(1600))


def test_the_signer_proves_possession_as_the_vector_does_and_only_for_its_own_grant():
    signer = ClientSigner(HOLDER, VECTOR["principal"])
    presented = signer.prove_possession(VECTOR["grant"], VECTOR["operation"], VECTOR["resource"], VECTOR["arguments"])
    assert presented == {"grant": VECTOR["grant"], "possession": VECTOR["possession_b64"]}
    with pytest.raises(ValueError, match="held by"):
        ClientSigner(HOLDER, "token:fleet/someone-else").prove_possession(VECTOR["grant"], "tools/call", "tool:weather.forecast", {})


class _Stub(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    seen: list = []
    answer: dict = {}
    delay: float = 0.0

    def _json(self, body: dict) -> None:
        data = json.dumps(body).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        try:
            self.end_headers()
            self.wfile.write(data)
        except (BrokenPipeError, ConnectionResetError):
            # A client that gave up before the reply (the slow-read test's wait) is normal here: drop the reply and
            # close, rather than let the server print a traceback over another test's progress line (#888).
            self.close_connection = True

    def do_GET(self) -> None:  # noqa: N802
        _Stub.seen.append(("GET", self.path, None))
        if _Stub.delay:
            import time
            time.sleep(_Stub.delay)
        self._json(_Stub.answer)

    def do_POST(self) -> None:  # noqa: N802
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))) or b"{}")
        _Stub.seen.append(("POST", self.path, body))
        if self.path == "/mcp":
            self._json({"jsonrpc": "2.0", "id": body["id"], "result": {"content": [{"type": "text", "text": "sunny"}]}})
        elif self.path == "/a2a":
            self._json({"jsonrpc": "2.0", "id": 1, "result": {"id": "t", "status": {"state": "completed"}, "artifacts": [{"parts": [{"type": "text", "text": "done"}]}]}})
        else:
            self._json({"ok": True, "request": "r-1", "key": "grant/ab/r-1", "resource": VECTOR["resource"], "reused": False})

    def log_message(self, *_: object) -> None:
        pass


@pytest.fixture
def stub(monkeypatch):
    monkeypatch.delenv("MYCELIUM_GATEWAY_TOKEN", raising=False)
    _Stub.seen = []
    _Stub.delay = 0.0
    server = ThreadingHTTPServer(("127.0.0.1", 0), _Stub)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    yield f"http://127.0.0.1:{server.server_address[1]}"
    server.shutdown()


def _cs_message(signer: ClientSigner, meta: dict, operation: str, resource: str, digest: bytes) -> bytes:
    return client_signature_message(signer.principal, operation, resource, digest, meta["cn"]["t"], int(meta["cn"]["i"], 16), meta["cn"]["c"])


def test_a_tools_call_is_signed_and_presents_its_grant_with_a_proof_for_this_call(stub):
    signer = ClientSigner(HOLDER, VECTOR["principal"])
    mcp = McpClient(stub, token="fc", signer=signer)
    result = mcp.call_tool("weather.forecast", VECTOR["arguments"], grant=VECTOR["grant"], correlation="run-1")
    assert result["content"][0]["text"] == "sunny"
    method, path, body = _Stub.seen[-1]
    assert (method, path, body["method"], body["params"]["name"]) == ("POST", "/mcp", "tools/call", "weather.forecast")
    meta = body["params"]["_meta"]
    # The client's signature, as the provider checks it: over the tool, the arguments' JCS digest, the nonce.
    op, res, digest = mcp_binding("weather.forecast", body["params"]["arguments"])
    _verify(meta["cs"]["k"], _cs_message(signer, meta, op, res, digest), meta["cs"]["sig"])
    # The grant, with a possession proof over this call, by the same key.
    assert meta["mandate"]["grant"] == VECTOR["grant"]
    request = mandate_request_bytes("tools/call", "tool:weather.forecast", arguments_digest(body["params"]["arguments"]))
    _verify(VECTOR["holder_key_b64"], possession_message(VECTOR["grant"]["mandate"], request), meta["mandate"]["possession"])
    assert meta["correlation"] == "run-1"


def test_an_unsigned_client_sends_no_meta_and_an_unsafe_integer_is_refused_before_sending(stub):
    McpClient(stub).call_tool("weather.forecast", {"city": "Lyon"})
    assert "_meta" not in _Stub.seen[-1][2]["params"]
    sent = len(_Stub.seen)
    with pytest.raises(ValueError, match="2\\^53"):
        McpClient(stub, signer=ClientSigner(HOLDER, VECTOR["principal"])).call_tool("weather.forecast", {"id": 2**60})
    with pytest.raises(ValueError, match="signer"):
        McpClient(stub).call_tool("weather.forecast", {}, grant=VECTOR["grant"])
    assert len(_Stub.seen) == sent, "nothing was sent"


def test_the_grant_verbs_ask_and_read_the_callers_own_answer(stub):
    mcp = McpClient(stub, token="fc")
    asked = mcp.request_grant("weather.forecast", {"city": "Lyon"}, arguments_class="public", window_secs=30)
    assert asked["request"] == "r-1"
    assert _Stub.seen[-1] == ("POST", "/gateway/grants/request", {"tool": "weather.forecast", "arguments": {"city": "Lyon"}, "arguments_class": "public", "window_secs": 30})
    _Stub.answer = {"ok": True, "state": "issued", "grant": VECTOR["grant"]}
    assert mcp.wait_for_grant("01a1-10.0.0.2:7946")["grant"] == VECTOR["grant"]
    assert _Stub.seen[-1][:2] == ("GET", "/gateway/grants/request/01a1-10.0.0.2%3A7946"), "the request id is one percent-encoded segment"
    _Stub.answer = {"ok": True, "state": "refused", "refusal": {"reason": "not today"}}
    with pytest.raises(GrantNotIssuedError) as e:
        mcp.wait_for_grant("r-1")
    assert e.value.state == "refused"


def test_an_a2a_send_and_stream_are_signed_over_the_skill_and_the_text(stub):
    signer = ClientSigner(HOLDER, VECTOR["principal"])
    assert A2aClient(stub, signer=signer).send("depot/dispatch", "go") == "done"
    meta = _Stub.seen[-1][2]["params"]["_meta"]
    _verify(meta["cs"]["k"], _cs_message(signer, meta, *a2a_binding("depot/dispatch", "go")), meta["cs"]["sig"])
    from mycelium.a2a import _task_params
    streamed = _task_params("t", "depot/dispatch", "go", None, signer=signer)["_meta"]
    assert streamed["cn"]["c"] == meta["cn"]["c"] + 1, "each send takes the next counter"
    _verify(streamed["cs"]["k"], _cs_message(signer, streamed, *a2a_binding("depot/dispatch", "go")), streamed["cs"]["sig"])
    assert "_meta" not in _task_params("t", "depot/dispatch", "go", None)


def test_the_stub_takes_a_client_that_left_before_its_reply_as_normal():
    # #888: the slow-read test below leaves its request behind when the wait gives up; the stub's late reply then met
    # a closed socket, and the server printed a BrokenPipeError traceback into the middle of the next test's progress
    # line. A client that leaves is normal for this stub: its reply is dropped, nothing is raised.
    import socket
    ours, theirs = socket.socketpair()
    try:
        theirs.sendall(b"GET /gateway/grants/r-1 HTTP/1.1\r\nHost: stub\r\n\r\n")
        theirs.close()
        _Stub.seen, _Stub.answer, _Stub.delay = [], {"ok": True, "state": "pending"}, 0.0
        _Stub(ours, ("stub", 0), None)
        assert _Stub.seen == [("GET", "/gateway/grants/r-1", None)], "the request was read before the client left"
    finally:
        ours.close()


def test_a_wait_ends_within_its_timeout_even_when_a_read_is_slow(stub):
    # #744's review, item 5: each read is bounded by the time left, so a slow read does not overshoot the wait.
    import time
    _Stub.answer = {"ok": True, "state": "pending"}
    _Stub.delay = 1.5
    started = time.monotonic()
    with pytest.raises(GrantNotIssuedError) as e:
        McpClient(stub, timeout_secs=10).wait_for_grant("r-1", timeout_secs=0.4, poll_secs=0.1)
    assert e.value.state == "pending"
    assert time.monotonic() - started < 1.0, "OVERSHOOT: the wait outlived its timeout by a whole read"
