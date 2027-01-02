"""A2A (Agent-to-Agent) protocol client for Mycelium.

Allows calling external A2A-speaking agents (AutoGen, LangChain, etc.) from
Python without knowing they are on Mycelium, and discovering their skills.

Usage::

    from mycelium.a2a import A2aClient

    client = A2aClient("http://host:8300")
    card   = client.fetch_card()          # discover available skills
    reply  = client.send("compute/gpu", "hello")
    for event in client.stream("compute/gpu", "hello"):
        print(event)
"""

from __future__ import annotations

import json
import struct
import uuid
from typing import Dict, Iterator, Optional

import httpx

from ._pool import ClientPool
from .client_sig import ClientSigner, a2a_binding

__all__ = ["A2aClient", "A2aError", "ActionRefusedError", "TaskCanceledError"]


class A2aError(Exception):
    """A JSON-RPC error from the A2A endpoint.

    Carries the numeric ``code`` and ``message`` rather than folding them into a string, so a
    caller can branch on them. Previously this raised a bare :class:`KeyError` with the code
    inside the message — which is the wrong type for a protocol error and forced callers to parse
    English to find out what happened.
    """

    def __init__(self, code: int, message: str, data: Optional[Dict] = None) -> None:
        super().__init__(f"A2A error {code}: {message}")
        self.code = code
        self.message = message
        self.data = data or {}

    @property
    def reason(self) -> Optional[str]:
        """The machine-readable reason, ``data.reason``, where the gateway gave one. ``cancel_not_standing`` after
        :meth:`A2aClient.cancel`: the cancel is made and its record is written over by another member; the task is kept, cancel it
        again. ``cancelled``: the call was withdrawn while it ran."""
        return self.data.get("reason")

    @property
    def mandate_cause(self) -> Optional[str]:
        """Why the provider did not take the call's own mandate, ``data.cause``: ``revoked``, ``barred`` (it may have been
        cancelled, and did not run), ``expired`` and others."""
        return self.data.get("cause")


class ActionRefusedError(A2aError):
    """The gateway's action evaluator refused the call.

    **Three refusals, and they must not be collapsed.** This is the distinction the whole
    authorisation slice exists to keep, and it has to survive the trip to a caller:

    ``action_denied`` (-32030)
        An authority decided **no**: a prohibition matched, or the mandate presented does not admit the call. Do not retry; the
        answer will not change until the policy or the mandate does. :attr:`mandate_revoked` names the one case to ask anew for.

    ``authority_not_established`` (-32031)
        **Nobody decided.** No clause covered the action, a fact could not be established, the
        policy revision was not the expected one, or the operation is outside the reviewed
        catalogue. This is *not* evidence of drift or of a violation — treating it as one reports
        a breach that never happened.

    ``evidence_not_recorded`` (-32032)
        The policy **permitted** the action, but the decision could not be recorded, so it was
        refused anyway. An action allowed to proceed with no record of why is an unlogged gate,
        not governance. Retrying is reasonable once the recording path is healthy.

    ``policy_revision`` in :attr:`data` is what tells a *stale policy* apart from a real denial:
    if the refusal names a revision you did not deploy, redeploy and retry rather than stop.
    """

    DENIED = "action_denied"
    NOT_ESTABLISHED = "authority_not_established"
    NOT_RECORDED = "evidence_not_recorded"

    #: The three JSON-RPC codes the evaluator seam uses.
    CODES = {-32030: DENIED, -32031: NOT_ESTABLISHED, -32032: NOT_RECORDED}

    @property
    def reason(self) -> str:
        """The machine-readable reason, from ``data.reason`` or the code."""
        return self.data.get("reason") or self.CODES.get(self.code, "unknown")

    @property
    def denied(self) -> bool:
        """An authority decided no."""
        return self.reason == self.DENIED

    @property
    def mandate_revoked(self) -> bool:
        """The mandate or grant presented is revoked and will never be admitted again: send the call without it, or with a new one."""
        return self.data.get("detail") == "mandate_revoked"

    @property
    def authority_not_established(self) -> bool:
        """Nobody decided — **never** the same as a denial."""
        return self.reason == self.NOT_ESTABLISHED

    @property
    def evidence_not_recorded(self) -> bool:
        """Permitted, but unrecordable, so refused."""
        return self.reason == self.NOT_RECORDED

    @property
    def policy_revision(self) -> Optional[str]:
        """Which policy artifact decided, when the gateway said."""
        return self.data.get("policy_revision")

    @property
    def checked(self) -> list:
        """What the evaluator reports it checked."""
        return self.data.get("checked", [])


class TaskCanceledError(A2aError):
    """The task was cancelled (engineering review ER26): its send was answered ``status.state`` ``"canceled"`` — a
    cancel recorded at the gateway won — so there is no result. Distinct from an empty answer, which :meth:`A2aClient.send`
    returns as ``""``. Not a JSON-RPC error: :attr:`code` is ``0``, and :attr:`task_id` names the task.
    """

    def __init__(self, task_id: str) -> None:
        super().__init__(0, f"the task {task_id} was cancelled; it has no result", {"task_id": task_id})
        self.task_id = task_id


def _raise_for_error(error: Dict) -> None:
    """Raise the most specific error type this JSON-RPC error warrants."""
    code = error.get("code", 0)
    message = error.get("message", "")
    data = error.get("data")
    if code in ActionRefusedError.CODES:
        raise ActionRefusedError(code, message, data)
    raise A2aError(code, message, data)


def arguments_digest(arguments: Dict) -> bytes:
    """SHA-256 of ``arguments`` as the gateway digests a mandate's arguments: RFC 8785 (JCS), since
    identity-and-lifecycle I3 (§9 O1) — :func:`~mycelium.client_sig.canonical_json`, the form Rust, Python and
    TypeScript reproduce byte for byte, so a float in exponent form binds. It was ``json.dumps(sort_keys=True)``, which
    wrote ``1e-05`` where the gateway wrote ``1e-5``, and a Python holder with such a float was refused.

    For ``/a2a`` the arguments are ``{"text": message}``. This is the digest a mandate holder's possession proof binds
    to and a grant's ``bound:args:`` (Boundary H, A1 at the gateway). Raises ``ValueError`` for arguments holding an
    integer outside ±(2**53 - 1), which no digest binds exactly: send it as a string.
    """
    from .client_sig import client_arguments_digest, holds_unsafe_integer

    if holds_unsafe_integer(arguments):
        raise ValueError("an integer outside +-(2^53 - 1) cannot be bound exactly by a mandate: send it as a string")
    return client_arguments_digest(arguments)


def mandate_request_bytes(operation: str, resource: str, digest: bytes) -> bytes:
    """The exact request bytes a presented mandate's possession proof binds to.

    ``resource`` may include the resolved provider (``skill:ns/name@node``); only the part before
    ``@`` is bound. The holder signs ``possession_payload(grant, these bytes)`` with its own key and
    passes the grant and base64 signature as ``mandate=`` — :meth:`~mycelium.ClientSigner.prove_possession`
    does both. The format is pinned by golden vectors shared with the gateway and the TypeScript SDK.
    """
    if len(digest) != 32:
        raise ValueError("the arguments digest is 32 bytes")
    out = bytearray(b"mycelium.gateway/mandate-request/1")
    for part in (operation.encode("utf-8"), resource.split("@", 1)[0].encode("utf-8")):
        out += struct.pack("<I", len(part)) + part
    out += digest
    return bytes(out)


def _task_params(
    task_id: str,
    skill_id: str,
    message: str,
    mandate: Optional[Dict],
    correlation: Optional[str] = None,
    parent: Optional[str] = None,
    signer: "Optional[ClientSigner]" = None,
) -> Dict:
    params: Dict = {
        "id":       task_id,
        "skillId":  skill_id,
        "message":  {"role": "user", "parts": [{"type": "text", "text": message}]},
    }
    meta: Dict = {}
    if mandate is not None:
        # {"grant": <SignedMandateGrant>, "possession": <base64>} — see mandate_request_bytes.
        meta["mandate"] = mandate
    # The causal fields (adopter-surface X4): the run's id and the parent record's hash, in the application
    # payload — the gateway reads them nowhere else and refuses a malformed one (``request_malformed``).
    if correlation is not None:
        meta["correlation"] = correlation
    if parent is not None:
        meta["parent"] = parent
    # Identity-and-lifecycle I1: the client's own signature over this send — the skill and {"text": message}.
    if signer is not None:
        meta.update(signer.sign(*a2a_binding(skill_id, message)))
    if meta:
        params["_meta"] = meta
    return params


class A2aClient:
    """HTTP client for A2A-protocol nodes (requires the ``a2a`` cargo feature).

    Parameters
    ----------
    base_url:
        Base URL of the target node's HTTP gateway, e.g. ``"http://localhost:8300"``.
        The ``/.well-known/agent.json`` and ``/a2a`` paths are derived from this.
    timeout_secs:
        Default RPC timeout in seconds (can be overridden per call).
    token:
        Gateway bearer; defaults to ``MYCELIUM_GATEWAY_TOKEN`` when unset.
    ca_file:
        PEM bundle of a private fleet CA to trust for an ``https://`` base URL (verification
        stays on; the system store is used without it).
    signer:
        A service's :class:`~mycelium.ClientSigner` (identity-and-lifecycle I1): every ``send`` and
        ``stream`` is then signed with its client-certificate key (``params._meta.cs``/``cn``), and the
        provider checks it. Its principal must be the one the bearer authenticates as.
    """

    def __init__(
        self,
        base_url: str,
        *,
        timeout_secs: float = 30.0,
        token: Optional[str] = None,
        ca_file: Optional[str] = None,
        signer: Optional[ClientSigner] = None,
    ) -> None:
        self._base   = base_url.rstrip("/")
        self._timeout = timeout_secs
        self._pool   = ClientPool(self._base, timeout_secs, token=token, ca_file=ca_file)
        self.signer  = signer

    # ── Discovery ─────────────────────────────────────────────────────────────

    def fetch_card(self) -> Dict:
        """Fetch the AgentCard from ``/.well-known/agent.json``.

        Returns
        -------
        dict
            Parsed AgentCard JSON with at minimum ``name``, ``url``, and ``skills``.

        Raises
        ------
        httpx.HTTPStatusError
            If the server returns a non-2xx status.
        """
        with self._pool.sync() as c:
            resp = c.get("/.well-known/agent.json")
        resp.raise_for_status()
        return resp.json()

    # ── Synchronous task dispatch ─────────────────────────────────────────────

    def send(
        self,
        skill_id: str,
        message:  str,
        *,
        timeout_secs: Optional[float] = None,
        task_id: Optional[str] = None,
        mandate: Optional[Dict] = None,
        correlation: Optional[str] = None,
        parent: Optional[str] = None,
    ) -> str:
        """Send a ``tasks/send`` request and return the reply text.

        Parameters
        ----------
        skill_id:
            Skill identifier in ``"ns/name"`` format, e.g. ``"compute/gpu"``.
        message:
            Plain-text message to the skill.
        timeout_secs:
            Override the per-client default timeout.
        task_id:
            Optional explicit task ID; auto-generated if omitted.
        mandate:
            Optional presented mandate, ``{"grant": ..., "possession": ...}``, sent as
            ``params._meta.mandate``. A gateway with an execution authority establishes it for this
            call (Boundary H A1); see :func:`mandate_request_bytes` for what the holder signs.
        correlation:
            The run this call belongs to — one key segment, sent as ``params._meta.correlation`` and
            carried onto every evidence record the gateway writes for it (adopter-surface X4).
        parent:
            The content hash (64 lowercase hex) of the record this call depends on, sent as
            ``params._meta.parent``. The gateway refuses a malformed value (``request_malformed``).

        Returns
        -------
        str
            The first text part of the completed task's first artifact.

        Raises
        ------
        TaskCanceledError
            If the task was cancelled (its send is answered ``canceled``).
        A2aError
            If the server responds with a JSON-RPC error.
        """
        tid      = task_id or str(uuid.uuid4())
        timeout  = timeout_secs or self._timeout
        payload  = {
            "jsonrpc": "2.0",
            "id":      1,
            "method":  "tasks/send",
            "params":  _task_params(tid, skill_id, message, mandate, correlation, parent, self.signer),
        }
        with self._pool.sync(timeout=timeout + 5.0) as c:  # network headroom
            resp = c.post("/a2a", json=payload)
        resp.raise_for_status()
        body = resp.json()
        if "error" in body:
            _raise_for_error(body["error"])
        task = body.get("result", {})
        if task.get("status", {}).get("state") == "canceled":
            raise TaskCanceledError(task.get("id", tid))
        return _extract_text(task)

    # ── Task lifecycle ────────────────────────────────────────────────────────

    def get_task(self, task_id: str, *, timeout_secs: Optional[float] = None) -> Dict:
        """``tasks/get``: the task as the node holds it — ``id``, ``status.state``, ``artifacts``.

        Readable only by the identity that created it (the gateway's ownership rule); another caller's bearer is
        answered with a JSON-RPC error, raised as :class:`A2aError`. A task lives in the node that accepted it:
        after that node restarts, or at another node, the id is unknown.
        """
        return self._task_call("tasks/get", task_id, timeout_secs)

    def cancel(self, task_id: str, *, timeout_secs: Optional[float] = None) -> Dict:
        """``tasks/cancel``: ask the node to cancel a task this bearer created, and return the task as it stands.

        A task already ``completed`` or ``failed`` is answered with a JSON-RPC error (raised as :class:`A2aError`):
        a terminal task is not re-opened. The returned task's ``status.state`` is ``"canceled"`` when the node took
        the cancel. This is the one cancel this SDK carries: ``tools/call`` has none, and ending a stream closes
        only the client's side (adopter-surface X7).
        """
        return self._task_call("tasks/cancel", task_id, timeout_secs)

    def _task_call(self, method: str, task_id: str, timeout_secs: Optional[float]) -> Dict:
        timeout = timeout_secs or self._timeout
        payload = {"jsonrpc": "2.0", "id": 1, "method": method, "params": {"id": task_id}}
        with self._pool.sync(timeout=timeout + 5.0) as c:
            resp = c.post("/a2a", json=payload)
        resp.raise_for_status()
        body = resp.json()
        if "error" in body:
            _raise_for_error(body["error"])
        return body.get("result", {})

    # ── SSE streaming ─────────────────────────────────────────────────────────

    def stream(
        self,
        skill_id: str,
        message:  str,
        *,
        timeout_secs: Optional[float] = None,
        task_id: Optional[str] = None,
        mandate: Optional[Dict] = None,
        correlation: Optional[str] = None,
        parent: Optional[str] = None,
    ) -> Iterator[Dict]:
        """Send a ``tasks/sendSubscribe`` request and yield SSE status events.

        Each yielded dict is a deserialized ``task_status_update`` SSE event,
        e.g. ``{"id": "…", "status": {"state": "working"}}``.

        The iterator terminates when the stream closes, after its terminal event: ``completed``, ``failed`` or
        ``canceled``; or, where a cancel of the task was not recorded or its outcome is not known at the gateway, an
        event with no ``status`` and ``error`` ``"cancel_not_recorded"`` — the task is kept.

        Parameters
        ----------
        skill_id:
            Skill identifier, e.g. ``"llm/chat"``.
        message:
            Plain-text input.
        timeout_secs:
            Override the streaming read timeout.
        task_id:
            Optional explicit task ID.

        Yields
        ------
        dict
            Task status update events.
        """
        tid     = task_id or str(uuid.uuid4())
        timeout = timeout_secs or self._timeout
        payload = {
            "jsonrpc": "2.0",
            "id":      1,
            "method":  "tasks/sendSubscribe",
            "params":  _task_params(tid, skill_id, message, mandate, correlation, parent, self.signer),
        }
        self._pool.look()
        with httpx.stream(
            "POST",
            f"{self._base}/a2a",
            json=payload,
            headers=self._pool.headers,
            verify=self._pool.verify,
            timeout=timeout + 5.0,
        ) as resp:
            resp.raise_for_status()
            for line in resp.iter_lines():
                if line.startswith("data:"):
                    data = line[len("data:"):].strip()
                    if data:
                        try:
                            yield json.loads(data)
                        except json.JSONDecodeError:
                            pass

    def close(self) -> None:
        """Close the underlying HTTP client."""
        self._pool.close()

    def __enter__(self) -> "A2aClient":
        return self

    def __exit__(self, *_: object) -> None:
        self.close()


# ── Helpers ───────────────────────────────────────────────────────────────────

def _extract_text(task: Dict) -> str:
    """Return the first text part from a completed task artifact, or empty string."""
    artifacts = task.get("artifacts", [])
    if not artifacts:
        return ""
    parts = artifacts[0].get("parts", [])
    if not parts:
        return ""
    return parts[0].get("text", "")
