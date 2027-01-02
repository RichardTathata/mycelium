"""What a caller reads off an answer: a cancel's reason, a grant's state, an audit record's standing. No node."""

import json

import httpx
import pytest

import mycelium._pool as pool
from mycelium import A2aClient, A2aError, ActionRefusedError, CalleeRefusedError, GrantNotIssuedError, McpClient, MyceliumAgent, audit_stands

ANSWERS: dict = {}
SEEN: list = []


@pytest.fixture(autouse=True)
def gateway(monkeypatch):
    def answer(request: httpx.Request) -> httpx.Response:
        SEEN.append(request.url.raw_path.decode())
        status, body = ANSWERS[request.url.path]
        return httpx.Response(status, content=json.dumps(body))

    real = pool._Client
    monkeypatch.delenv("MYCELIUM_GATEWAY_TOKEN", raising=False)
    monkeypatch.setattr(pool, "_Client", lambda **kw: real(transport=httpx.MockTransport(answer), **{k: v for k, v in kw.items() if k != "verify"}))
    ANSWERS.clear()
    SEEN.clear()


@pytest.mark.parametrize(
    "data, reason, cause",
    [
        ({"reason": "cancel_not_standing"}, "cancel_not_standing", None),
        ({"reason": "authority_not_established", "detail": "call_mandate_not_established", "cause": "barred"}, "authority_not_established", "barred"),
        (None, None, None),
    ],
)
def test_a_cancel_says_why_it_was_refused(data, reason, cause):
    ANSWERS["/a2a"] = (200, {"jsonrpc": "2.0", "id": 1, "error": {"code": -32603, "message": "m", **({"data": data} if data else {})}})
    with pytest.raises(A2aError) as e:
        A2aClient("http://gw").cancel("t-1")
    assert (e.value.code, e.value.reason, e.value.mandate_cause) == (-32603, reason, cause)


@pytest.mark.parametrize("detail, revoked", [("mandate_revoked", True), (None, False)])
def test_a_refusal_for_a_revoked_mandate_is_read_from_its_data(detail, revoked):
    data = {"reason": "action_denied", **({"detail": detail} if detail else {})}
    ANSWERS["/a2a"] = (200, {"jsonrpc": "2.0", "id": 1, "error": {"code": -32030, "message": "m", "data": data}})
    with pytest.raises(ActionRefusedError) as e:
        A2aClient("http://gw").cancel("t-1")
    assert (e.value.denied, e.value.mandate_revoked) == (True, revoked)
    assert CalleeRefusedError("n", {"reason": "action_denied", "data": data}).mandate_revoked is revoked
    assert not CalleeRefusedError("n", {"reason": "action_denied", "data": None}).mandate_revoked


@pytest.mark.parametrize("state", ["barred", "revoked", "refused", "expired"])
def test_a_wait_for_a_grant_ends_in_the_state_the_node_gave(state):
    ANSWERS["/gateway/grants/request/r-1"] = (200, {"ok": True, "state": state, "detail": "d"})
    with pytest.raises(GrantNotIssuedError) as e:
        McpClient("http://gw").wait_for_grant("r-1")
    assert (e.value.state, e.value.answer["detail"]) == (state, "d")


def test_the_rows_of_a_request_are_read():
    rows = [{"key": "grant/a/r/1", "state": "barred"}]
    ANSWERS["/gateway/grants/issued/r/1"] = (200, {"ok": True, "request": "r/1", "grants": rows, "now_ms": 1})
    assert MyceliumAgent().grants_issued("r/1") == rows
    assert SEEN[-1] == "/gateway/grants/issued/r%2F1", "one percent-encoded segment"


def test_an_audit_record_counts_only_where_it_is_attested():
    records = [{"seq": n, "standing": s} for n, s in enumerate(
        [{"is": "attested", "basis": "current_key"}, {"is": "unattested", "basis": "key_stolen"}, {"is": "conflict", "basis": "two_branches"}, None])] + [{"seq": 4}]
    ANSWERS["/gateway/audit"] = (200, {"streams": [{"node": "n", "records": records}], "refusals_not_recorded": {"presenters": 0, "most": []}})
    answer = MyceliumAgent().audit(node="127.0.0.1:7946", limit=5)
    assert [r["seq"] for r in answer["streams"][0]["records"] if audit_stands(r)] == [0]
    assert SEEN[-1] == "/gateway/audit?node=127.0.0.1%3A7946&limit=5"
    MyceliumAgent().audit()
    assert SEEN[-1] == "/gateway/audit"
    ANSWERS["/gateway/audit"] = (400, {"error": "invalid node id"})
    with pytest.raises(httpx.HTTPStatusError, match="invalid node id"):
        MyceliumAgent().audit(node="x")


def test_an_answer_that_does_not_say_whether_a_key_was_found_is_an_error() -> None:
    """A proxy's 200 of its own. ``None`` would read as no such key, and a session store on it as no session."""
    for path, read in (("/gateway/kv", "get"), ("/gateway/overlay/consistent/get", "consistent_get")):
        for body in ({"status": "ok"}, {"found": "false"}, {"found": None}, {"found": 1, "value_b64": ""}, {"found": True}, []):
            ANSWERS[path] = (200, body)
            with pytest.raises(ValueError, match="does not say"):
                getattr(MyceliumAgent("gw"), read)("k")
