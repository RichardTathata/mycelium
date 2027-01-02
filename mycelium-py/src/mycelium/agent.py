"""
mycelium.agent — HTTP gateway client for the Mycelium gossip mesh.

Connects to a running Rust Mycelium node's HTTP gateway (``/gateway/*``
endpoints) and exposes a Python-native API for capability advertisement,
signal emission, signal subscription, demand pressure, RPC calls, KV
operations, scatter-gather, and mailbox event delivery.

The gateway is the sidecar described in the Layer 4 architecture:

    Python agent  →  HTTP (loopback, ~1 ms)  →  Mycelium Rust node
                         /gateway/capability/*
                         /gateway/signal/*
                         /gateway/demand
                         /gateway/rpc/*
                         /gateway/scatter
                         /gateway/kv[/keys]
                         /gateway/mailbox/*

Example::

    import asyncio
    from mycelium import MyceliumAgent

    async def main():
        agent = MyceliumAgent("127.0.0.1", 7946)

        handle = agent.advertise_capability("compute", "gpu",
            interval_secs=30,
            attributes={"model": "A100"},
            authorized_callers=["orchestrator"],
        )

        providers = agent.resolve_capability("compute", "gpu",
            caller_id="orchestrator")
        print(providers)

        async for signal in agent.on_signal("render-job"):
            print("received:", signal)
            break  # handle one then stop

        handle.drop()

    asyncio.run(main())
"""

from __future__ import annotations

import asyncio
import base64
import time
from dataclasses import dataclass, field
from typing import Any, AsyncIterator, Dict, Optional

import httpx
from httpx_sse import aconnect_sse

from ._pool import ClientPool, base_url, path_segment, raise_for_refusal, whole_seconds
from ._causal import with_causal

#: The node's bound on a re-assertion or lease period (``MAX_TIMER_PERIOD_SECS``): past it, the
#: gateway answers 400 ``timer_out_of_range``.
MAX_TIMER_PERIOD_SECS = 3600


def _timer_period(secs: float, name: str) -> int:
    """Whole seconds, rounded up; refused locally at 0 or past the node's 3600 s bound, as the node refuses them
    (post-360 row E)."""
    if not isinstance(secs, bool) and isinstance(secs, (int, float)) and secs == 0:
        raise ValueError(f"{name} must be at least 1 second (the node refuses 0), not {secs!r}")
    whole = whole_seconds(secs, name=name)
    if whole > MAX_TIMER_PERIOD_SECS:
        raise ValueError(f"{name} {secs!r} is past the node's bound of {MAX_TIMER_PERIOD_SECS} seconds")
    return whole


class ProtectedKindError(PermissionError):
    """The gateway refused a **protected** RPC kind on a raw mesh route (HTTP 403 ``protected_kind``).

    ``mcp.invoke``, ``skill.invoke`` and ``llm.invoke`` (plus any kind the operator lists in
    ``protected_rpc_kinds``) are work with a door of their own, where authority is checked: use
    ``/mcp``, :class:`~mycelium.A2aClient` or the LLM client instead. ``kind`` names the refused kind.
    """

    def __init__(self, kind: str, message: str) -> None:
        super().__init__(message)
        self.kind = kind


class ServeEvictedError(ProtectedKindError):
    """A serve stream (:meth:`MyceliumAgent.rpc_serve`) was **closed by the node** because a receiver of its own
    registered for the kind: the node now serves it, so no client stream may hold it (0.2.12; substrate post-360
    row R). A :class:`ProtectedKindError`, so a handler for the refusal at open catches this too. ``kind`` names
    the kind. The worker should stop serving it on this node, or serve it elsewhere."""


class CalleeRestartedError(TimeoutError):
    """The node a call went to restarted while the call was under way (HTTP 504 ``callee_restarted``).

    **Unknown, as a timeout is, never a negative**: its last process may have run the call; its new one did not. So it is a
    :class:`TimeoutError`, only sooner. Send the call again only if it may run twice.
    """


class CalleeBusyError(RuntimeError):
    """The node a call went to is full and **did not run it** (HTTP 503 ``busy``). Sending the call again is safe: it runs once.
    Wait a moment first, and longer each time; the SDK does not send it again by itself."""


class CalleeRefusedError(RuntimeError):
    """The node a call went to refused it, and says why (HTTP 403 ``refused_by_provider``): ``reason``, a stable name such as
    ``not_a_named_gateway`` or ``action_denied``, ``detail``, a sentence, and ``data``, what else it said, or ``None``.

    **Nothing ran, unless** :attr:`may_have_run`: a call whose authority ended while it ran (``cancelled``, HTTP 409) may have done some
    or all of its work. That is the target's word, which nobody signed: repeat only what can be done twice. What a program answers is never this
    error, whatever it looks like."""

    def __init__(self, target: str, answer: Dict[str, Any]) -> None:
        self.reason = str(answer.get("reason") or "refused")
        self.detail = str(answer.get("detail") or "")
        self.data = answer.get("data")
        super().__init__(f"{target} refused the call ({self.reason}): {self.detail}")

    @property
    def may_have_run(self) -> bool:
        return self.reason == "cancelled"

    @property
    def mandate_revoked(self) -> bool:
        """The mandate or grant presented is revoked and will never be admitted again: send the call without it, or with a new one."""
        return isinstance(self.data, dict) and self.data.get("detail") == "mandate_revoked"


def _raise_if_refused(resp: httpx.Response, target: str) -> None:
    if resp.status_code in (403, 409) and _error_word(resp) == "refused_by_provider":
        raise CalleeRefusedError(target, resp.json())


class CancelNotReceivedError(RuntimeError):
    """:meth:`MyceliumAgent.rpc_confirm_stopped` was called for a request whose stream never received a ``cancel``
    event for it (identity-and-lifecycle I4; the maintainer's decision of 2026-11-17): the SDK never claims a stop it
    was not asked for. Raised before anything is sent."""


class _ProtectedWriteError(PermissionError, httpx.HTTPStatusError):
    """A raw KV or log route refused a namespace that a component owns (HTTP 403).

    Both a :class:`PermissionError` (as :class:`ProtectedKindError` is) and the
    :class:`httpx.HTTPStatusError` these verbs raised for the same 403 before 0.2.7, so an existing
    ``except`` clause of either kind still catches it. ``message`` is the gateway's, naming the route
    that owns the namespace; ``response`` is the 403.
    """

    def __init__(self, message: str, response: httpx.Response) -> None:
        PermissionError.__init__(self, message)
        self.message = message
        self.request = response.request
        self.response = response

    def __str__(self) -> str:
        return self.message


class SupersededError(httpx.HTTPStatusError):
    """A consensus write that did not commit **your** value: the slot was decided for another (HTTP 409
    ``superseded``, substrate 2.30.0+ — the normal answer to a concurrent loser).

    Raised by ``consistent_set``, ``cross_group_propose``, ``distributed_lock`` and ``elect_leader`` (0.2.8). Still an :class:`httpx.HTTPStatusError`,
    what these verbs raised for the same 409 before, so an existing ``except`` keeps catching it. Read the
    decided value with ``consistent_get``. A timeout (504) and the other 409s stay plain HTTP errors.
    """

    def __init__(self, response: httpx.Response) -> None:
        super().__init__("the slot was decided for another value (409 superseded)",
                         request=response.request, response=response)


def _error_word(resp: httpx.Response) -> str | None:
    """The ``error`` of a JSON body, or ``None``."""
    try:
        return resp.json().get("error")
    except (ValueError, AttributeError):
        return None


class ExpiredBeforeGrantError(httpx.HTTPStatusError):
    """A lock or a leadership was won too late: its lease had run out before the decision was made (HTTP 409 ``expired_before_grant``).

    Raised by ``distributed_lock``, ``elect_leader`` and ``elect_leader_receipt``. Nobody holds it through this call, and nobody else has to
    have wanted it, so it is no :class:`SupersededError`: try again, or ask for a longer ``ttl_secs``.
    """

    def __init__(self, resp: httpx.Response) -> None:
        super().__init__(
            "won too late: the lease had run out before the decision was made (409 expired_before_grant); try again, or ask for a longer lease",
            request=resp.request, response=resp,
        )


def _raise_if_superseded(resp: httpx.Response) -> None:
    if resp.status_code == 409 and _error_word(resp) == "superseded":
        raise SupersededError(resp)
    if resp.status_code == 409 and _error_word(resp) == "expired_before_grant":
        raise ExpiredBeforeGrantError(resp)


class ProtectedKeyError(_ProtectedWriteError):
    """The gateway refused a **protected key** on a raw KV route (HTTP 403 ``protected_key``).

    ``set``, ``delete``, ``set_with_min_acks`` and ``consistent_set`` write application keys only
    (``ckpt/``, ``manifest/``, ``schemas/``, your own namespaces), and ``get``, ``consistent_get``,
    ``scan_prefix`` and ``keys`` (for a prefix inside a namespace whose names are hidden) read them only
    (0.2.16); a key in a namespace the substrate or a companion owns (``sys/``, ``grp/``, ``cap/``,
    ``prompts/``, ``log/``, ``mailbox/`` …) is written and read through its own route, which ``message``
    names. ``key`` is the refused key (the prefix, for ``keys``).
    """

    def __init__(self, key: str, message: str, response: httpx.Response) -> None:
        super().__init__(message, response)
        self.key = key


class ProtectedStreamError(_ProtectedWriteError):
    """The gateway refused a **protected log stream** (HTTP 403 ``protected_stream``).

    ``append`` and ``compact_log`` refuse a stream under ``cn/``, ``wiki/`` or ``reason/`` — the
    commitment net's, a wiki's and ``mycelium-reason``'s — which are written through those components, and
    ``scan_log``, ``subscribe_log`` and ``subscribe_log_group`` refuse to read one (the substrate release after
    2.40.0; the typed error for the read verbs is this SDK's 0.2.16): ``message`` names the route that reads the stream
    where there is one (a trace: ``ReasonClient.trace``). ``stream`` is the refused stream.
    """

    def __init__(self, stream: str, message: str, response: httpx.Response) -> None:
        super().__init__(message, response)
        self.stream = stream


class ProtectedSlotError(_ProtectedWriteError):
    """The gateway refused a **protected consensus slot** (HTTP 403 ``protected_slot``).

    ``cross_group_propose`` proposes on application slots only (the substrate release after 2.40.0; this SDK's
    0.2.16). A slot in a family a component or one of the substrate's own verbs proposes in — ``cn/`` (a
    commitment's award), ``clog/`` (a consumer group's claim), ``electorate/``, ``ae-seat/``,
    ``lock/``, ``leader/``, ``consistent/`` — is refused before anything is proposed, and ``message`` names the
    route or the component that proposes in it (``distributed_lock``, ``elect_leader`` and ``consistent_set``
    for the last three). ``slot`` is the refused slot.
    """

    def __init__(self, slot: str, message: str, response: httpx.Response) -> None:
        super().__init__(message, response)
        self.slot = slot


#: The most requests the node hands a declaring serve stream before the stream ends one (``read_ahead``): the depth
#: of the node's own channel for the stream. The node enforces it; the SDK only asks for it.
_READ_AHEAD = 256

#: How many handed-out requests a serve stream remembers so a ``cancel`` event finds its request.
_HANDED_KEPT = 4096


def _raise_if_serve_refused(resp: httpx.Response) -> None:
    """Raise :class:`ProtectedKindError` for a serve stream refused on a kind its node serves itself: ``403
    protected_kind`` (``mcp.invoke``, ``skill.invoke``, ``llm.invoke``) or ``403 served_in_process`` (any kind
    with a receiver on that node). Anything else is left to ``raise_for_status``."""
    if resp.status_code != 403:
        return
    try:
        data = resp.json()
    except ValueError:
        return
    if isinstance(data, dict) and data.get("error") in ("protected_kind", "served_in_process"):
        raise ProtectedKindError(str(data.get("kind", "")), str(data.get("message", data.get("error"))))


def _found(data: Any, route: str) -> Optional[bytes]:
    """The value of a read, ``None`` where the gateway says ``"found": false``. Any other answer is not the gateway's: an error."""
    found = data.get("found") if isinstance(data, dict) else None
    if found is False:
        return None
    if found is True and isinstance(data.get("value_b64"), str):
        return base64.b64decode(data["value_b64"])
    raise ValueError(f"GET {route}: the answer does not say whether the key was found")


def _raise_if_protected(
    resp: httpx.Response, *, key: Optional[str] = None, stream: Optional[str] = None,
    slot: Optional[str] = None,
) -> None:
    """Raise the typed error for a gateway ``403`` that names a protected kind, key, stream or slot.

    Any other response (an ordinary scope refusal included) is left to ``raise_for_status``.
    """
    if resp.status_code == 403:
        try:
            data = resp.json()
        except ValueError:
            return
        if not isinstance(data, dict):
            return
        error = data.get("error")
        if error == "protected_kind":
            raise ProtectedKindError(str(data.get("kind", "")), str(data.get("message", "protected kind")))
        if error == "protected_key":
            raise ProtectedKeyError(key or "", str(data.get("message", "protected key")), resp)
        if error == "protected_stream":
            raise ProtectedStreamError(stream or "", str(data.get("message", "protected stream")), resp)
        if error == "protected_slot":
            raise ProtectedSlotError(slot or "", str(data.get("message", "protected slot")), resp)


async def _raise_if_stream_refused(resp: httpx.Response, stream: str) -> None:
    """A log subscription refused at open: ``403 protected_stream`` (a JSON body, not an event stream) is raised
    as :class:`ProtectedStreamError`, and any other refusal as the :class:`httpx.HTTPStatusError` it is — never
    as the SSE reader's content-type error."""
    if resp.status_code < 400:
        # The reader's own error for this is a transport error, which a loop that subscribes again takes for a lost connection.
        content = resp.headers.get("content-type", "")
        if content.partition(";")[0].strip().lower() != "text/event-stream":
            raise RuntimeError(f"not the gateway's event stream: HTTP {resp.status_code}, content type {content!r} (a proxy's page?)")
        resp.headers["content-type"] = "text/event-stream"  # the reader compares the case, which a media type does not have
        return
    await resp.aread()
    _raise_if_protected(resp, stream=stream)
    resp.raise_for_status()


from .artifacts import Artifacts
from .federation import Federation


@dataclass
class CapabilityHandle:
    """Returned by :meth:`MyceliumAgent.advertise_capability`.

    Drop this handle (call :meth:`drop`) to retract the advertisement and
    tombstone the capability in the mesh. Use as a context manager for
    automatic cleanup::

        async with agent.advertise_capability("compute", "gpu") as handle:
            ...  # capability is live here
        # tombstoned here
    """

    _agent:     "MyceliumAgent"
    handle_id:  str

    def drop(self) -> None:
        """Retract the advertised capability synchronously."""
        with self._agent._pool.sync(timeout=5.0) as c:
            c.delete(f"/gateway/capability/{path_segment(self.handle_id)}")

    async def adrop(self) -> None:
        """Retract the advertised capability asynchronously."""
        async with self._agent._pool.asy(timeout=5.0) as c:
            await c.delete(f"/gateway/capability/{path_segment(self.handle_id)}")

    def heartbeat(self) -> None:
        """Renew the lease on an advertisement made with ``lease_secs``.

        Must be called within every ``lease_secs`` window or the node
        retracts the advert.  Raises :class:`httpx.HTTPStatusError` on a
        retracted handle (404) or one advertised without a lease (409).
        """
        with self._agent._pool.sync(timeout=5.0) as c:
            c.post(f"/gateway/capability/{path_segment(self.handle_id)}/heartbeat").raise_for_status()

    async def aheartbeat(self) -> None:
        """Async variant of :meth:`heartbeat`."""
        async with self._agent._pool.asy(timeout=5.0) as c:
            (await c.post(f"/gateway/capability/{path_segment(self.handle_id)}/heartbeat")).raise_for_status()

    def __enter__(self) -> "CapabilityHandle":
        return self

    def __exit__(self, *_: Any) -> None:
        self.drop()

    async def __aenter__(self) -> "CapabilityHandle":
        return self

    async def __aexit__(self, *_: Any) -> None:
        await self.adrop()


@dataclass
class UnitHandle(CapabilityHandle):
    """Returned by :meth:`MyceliumAgent.declare_units` / :meth:`MyceliumAgent.declare_from`: one
    handle for a whole unit file's declarations. :meth:`drop` retracts them all."""

    principal:    str | None = None
    declared:     dict[str, int] = field(default_factory=dict)
    not_enforced: list[str] = field(default_factory=list)


@dataclass
class Signal:
    """A signal received from the mesh via :meth:`MyceliumAgent.on_signal`."""

    kind:        str
    sender:      str
    payload:     bytes
    nonce:       int


@dataclass
class DemandStatus:
    """Demand-pressure snapshot returned by :meth:`MyceliumAgent.demand`."""

    ns:               str
    name:             str
    providers:        int
    requirers:        int
    demand_pressure:  float  # requirers / max(providers, 1)


@dataclass
class RpcRequest:
    """An incoming RPC request received via :meth:`MyceliumAgent.rpc_serve`.

    Pass this to :meth:`MyceliumAgent.rpc_respond` to complete the round-trip.

    ``caller`` is present when a *gateway* dispatched the call for one of its HTTP/SDK
    clients (core v3 item 7): ``{"principal", "via", "scopes", "attested"}`` — the
    client's resolved principal (``oidc:…`` / ``token:#i`` / ``token:legacy`` /
    ``anonymous``), the gateway node, the scopes granted for the request, and whether
    the node verified the gateway's signature. ``None`` for a direct in-mesh call, where
    ``sender`` *is* the principal. A request whose context failed verification is never
    delivered.

    ``cancelled`` is set when the node stops waiting for this call — its authority lapsed: the caller's mandate, or
    the gateway cancelled the call (identity-and-lifecycle I4). The node has then answered the caller ``cancelled``
    and discards a later :meth:`MyceliumAgent.rpc_respond`. A subscriber that declared ``stops_on_cancel`` promised to
    stop the work when it is set, and confirms with :meth:`MyceliumAgent.rpc_confirm_stopped`.
    """

    kind:        str
    nonce_hex:   str
    sender:      str
    payload:     bytes
    caller:      Optional[Dict[str, Any]] = None
    #: The serve stream this request went out on, as the node named it; sent back on :meth:`MyceliumAgent.rpc_respond`.
    stream:      Optional[str] = None
    cancelled:   asyncio.Event = field(default_factory=asyncio.Event, repr=False, compare=False)
    #: Set only by the stream, when its ``cancel`` event for this request arrived.
    _cancel_received: bool = field(default=False, repr=False, compare=False)


@dataclass
class ScheduleDeclaration:
    """A ``[[schedule]]`` declared through the gateway (adopter-surface Y12): one holder per slot among the nodes that
    run it and match ``holders``, a slot ``(now - phase) / period`` counted from the Unix epoch, a missed run decided
    by ``on_missed`` (``"skip"``, ``"run_late"`` or ``"run_once"``). The node the client is connected to stands in the
    holder band for it. ``holders`` is ``(ns, name)``."""

    id:          str
    period_secs: int
    holders:     "tuple[str, str]"
    phase_secs:  int = 0
    on_missed:   str = "skip"

    def toml(self) -> str:
        """The ``[[schedule]]`` TOML this declares — what :meth:`MyceliumAgent.schedule_runs` sends."""
        for name, v in (("period_secs", self.period_secs), ("phase_secs", self.phase_secs)):
            if not isinstance(v, int) or isinstance(v, bool) or v < 0:
                raise ValueError(f"{name} must be a whole number of seconds, got {v!r}")
        q = toml_basic_string
        ns, name = self.holders
        return "\n".join([
            "[[schedule]]",
            f"id = {q(self.id)}",
            f"period_secs = {self.period_secs}",
            f"phase_secs = {self.phase_secs}",
            f"on_missed = {q(self.on_missed)}",
            "[schedule.holders]",
            f"ns = {q(ns)}",
            f"name = {q(name)}",
        ]) + "\n"


_TOML_SHORT = {"\b": "\\b", "\t": "\\t", "\n": "\\n", "\f": "\\f", "\r": "\\r", '"': '\\"', "\\": "\\\\"}


def toml_basic_string(value: str) -> str:
    """``value`` as a TOML basic string (TOML 1.0 § String): ``"`` and ``\\`` escaped, the controls TOML forbids raw
    (U+0000–U+001F and U+007F) as their short escape or ``\\uXXXX``, every other character — a non-BMP one included —
    written as itself. Not JSON's escaping: ``json.dumps`` writes a non-BMP character as a surrogate pair, which TOML
    refuses."""
    out = ['"']
    for ch in value:
        code = ord(ch)
        if ch in _TOML_SHORT:
            out.append(_TOML_SHORT[ch])
        elif code < 0x20 or code == 0x7F:
            out.append(f"\\u{code:04X}")
        else:
            out.append(ch)
    out.append('"')
    return "".join(out)


@dataclass
class ScheduleRun:
    """One run of a schedule, handed to the client by :meth:`MyceliumAgent.schedule_runs` (adopter-surface Y12).

    ``kind`` is ``"on_time"`` (the slot due now), ``"late"`` (a missed slot under ``run_late``) or ``"for_gap"`` (one
    run for a gap under ``run_once``; ``first_slot`` is the gap's oldest). ``operation_id`` is the run's idempotency
    key, ``sched/{id}~{principal}/{slot}`` (the schedule scoped by this client's principal): carry it on every effect the run causes, with content that depends on the run alone, so
    two holders running one slot (a partition) make one effect at a destination that deduplicates."""

    run_id:        str
    schedule:      str
    slot:          int
    kind:          str
    first_slot:    int
    slot_start_ms: int
    operation_id:  str


class ScheduleRefusedError(ValueError):
    """The gateway refused a schedule run stream (adopter-surface Y12): not one valid ``[[schedule]]`` (``status``
    400 or 422, ``detail`` naming what), or this node already runs the id (``status`` 409, ``schedule_running``)."""

    def __init__(self, status: int, error: str, detail: str) -> None:
        super().__init__(f"schedule refused ({status} {error}): {detail}")
        self.status = status
        self.error = error
        self.detail = detail


class UnservedRunError(PermissionError):
    """:meth:`MyceliumAgent.schedule_ack` was refused (HTTP 403 ``unserved_run``): the run was not handed to this
    principal, was answered already, or ended without an answer — past its period, or after the stream closed — and
    nothing was recorded."""

    def __init__(self, run_id: str, message: str) -> None:
        super().__init__(message)
        self.run_id = run_id


class ToolProvideRefusedError(ValueError):
    """The gateway refused to provide a tool (:meth:`MyceliumAgent.serve_tool`, #974): ``status`` 400
    (``invalid_request``, ``request_unreadable``, ``invalid_tool_name``, ``invalid_schema``, ``description_conflict``),
    409 (``tool_name_held``, ``tool_name_settling``), 413 (``request_too_large``), 429 (``too_many_provided_tools``,
    ``provide_rate_limited``) or 503 (``not_registered``);
    ``error`` names which, ``detail`` says why. Nothing was registered. ``retryable`` is true for a refusal that passes
    with time: ``tool_name_settling`` and ``provide_rate_limited``."""

    RETRYABLE = frozenset({"tool_name_settling", "provide_rate_limited"})

    def __init__(self, status: int, error: str, detail: str) -> None:
        super().__init__(f"tool refused ({status} {error}): {detail}")
        self.status = status
        self.error = error
        self.detail = detail
        self.retryable = error in self.RETRYABLE


class ToolNameHeldError(ToolProvideRefusedError):
    """``409 tool_name_held``: the tool's name is already registered on the connected node — by a Rust tool, a bridge
    or another principal's stream — or another node provides it, and a stream provides only a name no other node does.
    The node refuses a second registrant rather than let it take the first one's calls. Your own principal's open stream
    is not a holder: a new :meth:`MyceliumAgent.serve_tool` of the name takes it over (but see
    :class:`ToolNameSettlingError`)."""


class ToolNameSettlingError(ToolProvideRefusedError):
    """``409 tool_name_settling``: another open of the same name by your own principal is still being made on the
    connected node. Retryable (``retryable`` is true): open again in a moment."""


class ToolWithdrawnError(RuntimeError):
    """The node ended a :meth:`MyceliumAgent.serve_tool` stream: ``reason`` ``taken_over`` (a new stream of your
    principal took the name over), ``superseded`` (a newer registration of the name on the node serves it),
    ``overflowed`` (the stream's events were not read), ``shutting_down`` (the node is shutting down),
    ``provided_elsewhere`` (another node provides the name now), or ``stream_ended`` (the stream ended without saying
    why: the connection closed, or broke — then the transport error is the ``__cause__``). The tool is no longer
    provided by this stream."""

    def __init__(self, reason: str, message: str) -> None:
        super().__init__(f"tool stream withdrawn ({reason}): {message}")
        self.reason = reason


class ToolProtocolError(RuntimeError):
    """The node sent a :meth:`MyceliumAgent.serve_tool` stream an event this SDK cannot read (``event`` names it): not
    JSON, not an object, or missing a field. The stream is not read further — fail fast rather than skip a call."""

    def __init__(self, event: str, message: str) -> None:
        super().__init__(f"malformed `{event}` event on the tool stream: {message}")
        self.event = event


def _tool_event(event: str, data: str) -> Dict[str, Any]:
    """A provide stream event's data, a JSON object; anything else is :class:`ToolProtocolError`."""
    import json as _json
    try:
        d = _json.loads(data)
    except ValueError as e:
        raise ToolProtocolError(event, f"not JSON: {e}") from e
    if not isinstance(d, dict):
        raise ToolProtocolError(event, "not a JSON object")
    return d


class ToolProvideForbiddenError(PermissionError):
    """HTTP 403 on the provide routes (#974): the token lacks the scope ``mcp:provide`` (``required_scope`` names
    it), or :meth:`MyceliumAgent.respond_tool` answered a call handed to a stream another principal opened (``error``
    ``not_your_stream``)."""

    def __init__(self, error: str, message: str, required_scope: Optional[str] = None) -> None:
        super().__init__(message)
        self.error = error
        self.required_scope = required_scope


class UnknownToolCallError(LookupError):
    """:meth:`MyceliumAgent.respond_tool` was answered ``404 unknown_call``: no call with that id is waiting — it was
    answered already, cancelled (the node stopped waiting for it), or its stream ended. Nothing was delivered."""

    def __init__(self, call_id: str, message: str) -> None:
        super().__init__(message)
        self.call_id = call_id


def _provide_refusal(resp: httpx.Response) -> Exception:
    """The typed error for a refused provide route, or the HTTP error for anything else."""
    try:
        data = resp.json()
    except ValueError:
        data = {}
    if not isinstance(data, dict):
        data = {}
    error = str(data.get("error", "refused"))
    detail = str(data.get("detail") or data.get("message") or "")
    if resp.status_code == 403:
        scope = data.get("required_scope")
        return ToolProvideForbiddenError(error, detail or error, str(scope) if scope is not None else None)
    if resp.status_code == 409:
        if error == "tool_name_settling":
            return ToolNameSettlingError(409, error, detail)
        return ToolNameHeldError(409, error, detail)
    if resp.status_code in (400, 413, 429, 503):
        return ToolProvideRefusedError(resp.status_code, error, detail)
    return httpx.HTTPStatusError(f"HTTP {resp.status_code}: {detail or error}", request=resp.request, response=resp)


def _answer_body(call: "ToolCall", result: Any, error: Optional[str]) -> Dict[str, Any]:
    """The body of ``provide/respond``: the result, or the error."""
    if error is not None:
        return {"call_id": call.call_id, "error": error}
    return {"call_id": call.call_id, "result": result}


def _raise_for_answer(call: "ToolCall", resp: httpx.Response) -> None:
    """Raise the typed error for a refused answer; return for an answer the caller is given."""
    if resp.status_code == 404:
        try:
            data = resp.json()
        except ValueError:
            data = {}
        if isinstance(data, dict) and data.get("error") == "unknown_call":
            raise UnknownToolCallError(call.call_id, str(data.get("detail", "unknown_call")))
    if resp.status_code >= 400:
        raise _provide_refusal(resp)


@dataclass
class ToolCall:
    """One call of a tool this agent provides, handed over by :meth:`MyceliumAgent.serve_tool` (#974). It came in
    through the connected node's own gateway. Through ``/mcp``: the ``mcp:invoke`` scope in a ``compliance`` build
    whose gateway authenticates (without ``compliance`` no scope is checked); in a ``tls`` build the client's signature
    when the client signed, and the evaluator's preflight and grants when an evaluator is attached; then the node
    verified the caller context (signed only when it has a TLS identity), and ran provider enforcement when it is on.
    An embedder's own gateway route runs only its own checks. Which of these ran depends on how the node is
    configured: authorise inside the tool what your configuration does not.

    ``principal`` is who is calling; ``carried_mandate`` the mandate the call carried (``None`` without one — carried,
    verified only where enforcement is on); ``arguments`` the arguments the call was decided on. ``cancelled`` is set
    when the stream delivers a ``cancel`` event for this call — the node stopped waiting for it: ``cancel_reason``
    ``cancelled`` (by its caller, or its authority lapsed or was revoked), ``timed_out`` or ``shutting_down``. The event
    is read while the iteration waits for the next call: to see it during a call's work, run the work as a task and
    keep iterating."""

    call_id:         str
    tool:            str
    principal:       str
    carried_mandate: Optional[Dict[str, Any]]
    arguments:       Any
    cancelled:       bool = False
    cancel_reason:   Optional[str] = None


@dataclass
class MailboxEvent:
    """An event received from this node's mailbox via :meth:`MyceliumAgent.mailbox`."""

    kind:        str
    sender:      str
    payload:     bytes


@dataclass
class LogEntry:
    """A single entry in an ordered durable log stream.

    :attr:`hlc` is the HLC timestamp — a bound for :meth:`MyceliumAgent.scan_log` and an
    inclusive floor for :meth:`MyceliumAgent.subscribe_log`, not a resume token: entries can share a
    stamp, and a live subscription can yield a lower stamp after a higher one.
    """

    hlc:    int    # u64 Hybrid Logical Clock timestamp
    value:  bytes


@dataclass(frozen=True)
class KvReceipt:
    """The receipt ``set`` returns (zero-gaps Z7): what ``POST /gateway/kv`` has answered since
    v2.16.0 — rung 1 (applied on the gateway node) always, rung 2 as ``local_durability`` with the
    same names ``CommitResult`` uses (``"on_disk"`` · ``"buffered"`` · ``"not_configured"`` ·
    ``"failed"``, with ``local_durability_error`` · ``"unknown"``, with ``local_durability_detail``: the
    gateway node's log had not answered when the write stopped waiting for it, so it is neither on disk
    nor failed as far as anyone knows). Every field is ``None`` on a
    gateway that predates v2.16.0, which answered a bare ``{"ok": true}``.
    """
    operation_id: Optional[str]
    local_durability: Optional[str] = None
    local_durability_error: Optional[str] = None
    #: Why durability is ``"unknown"``; ``None`` for every other state.
    local_durability_detail: Optional[str] = None
    #: The causal fields the write carried, echoed by the gateway (adopter-surface X4); ``None`` when none was sent.
    correlation: Optional[str] = None
    parent: Optional[str] = None

    @property
    def on_disk(self) -> bool:
        """The one state that establishes durability on the gateway node."""
        return self.local_durability == "on_disk"


@dataclass(frozen=True)
class Leadership:
    """Who leads a group, and **until when** (``elect_leader_receipt``; the Rust ``Leadership``).

    ``deadline`` is on this process's ``time.monotonic()`` clock: when a leader must have stopped, or renewed. It is counted
    from the moment the request was sent, so it is not past the lease's end, however long the answer took. The two exceptions: the gateway node's clock
    was set back while it answered, and this machine slept since, which stops the monotonic clock on most systems.
    The end on the wall clock of the node that answered is ``expires_at_ms``. Both are ``None`` for a permanent leadership.

    ``epoch`` is the fencing token: have the resource refuse a lower one. ``basis`` is ``"decided"`` when the gateway's node
    counted a quorum's votes for itself, and ``"observed"`` when it reads who leads.
    """
    leader: str
    epoch: int
    basis: str
    expires_at_ms: Optional[int]
    deadline: Optional[float]

    @property
    def seconds_left(self) -> float:
        """What is left until ``deadline``, never below 0; ``inf`` for a permanent leadership."""
        return float("inf") if self.deadline is None else max(0.0, self.deadline - time.monotonic())

    @property
    def is_over(self) -> bool:
        """Whether ``deadline`` has passed."""
        return self.seconds_left == 0.0

    @staticmethod
    def _from_json(data: dict, sent: float) -> "Leadership":
        # Absent is not permanent: a gateway that does not say is not read as "for ever".
        if "lease_ends_in_ms" not in data:
            raise RuntimeError("the gateway did not say when the leadership ends (older than 3.0.0); its node may have become the leader "
                               "all the same, for 30 s or the ttl_secs asked for: use elect_leader")
        ends = data["lease_ends_in_ms"]
        return Leadership(
            leader=data["leader"], epoch=int(data["epoch"]), basis=data["basis"], expires_at_ms=data["expires_at_ms"],
            deadline=None if ends is None else sent + ends / 1000.0,
        )


@dataclass(frozen=True, kw_only=True)
class CommitResult:
    """Outcome of a consensus-backed write (``consistent_set``, ``cross_group_propose``).

    The commit itself is cluster-wide — the call only returns after quorum, and raises on a failed
    commit. ``local_durability`` says what the commit established on **the gateway node's own
    disk** (the receipt vocabulary of ``docs/design/contracts-receipts.md``, the names the Rust
    ``LocalDurability`` uses):

    * ``"on_disk"``        — the forced fdatasync returned; the one state that establishes durability.
    * ``"buffered"``       — accepted by the WAL, not yet synced (never produced by a consensus
      commit, which forces the sync; named so the vocabulary is complete).
    * ``"not_configured"`` — that node has no persistence; nothing was promised, nothing is claimed.
    * ``"failed"``         — committed and applied, and durability on that node was not established;
      ``local_durability_error`` says why. After a restart it recovers the slot from its peers:
      treat a run of these as a disk fault on the node you are talking to.
    * ``"unknown"``        — committed and applied, and that node's log had not answered when the commit
      stopped waiting for it: the records may be on disk, or reach it later. Neither durable nor failed;
      ``local_durability_detail`` says which wait ran out.
    * ``None``             — the gateway did not say (older than v2.8.0).

    There is no ``persisted`` field (removed for gateway 3.0.0: it was ``True`` both for *on disk* and
    for *nothing was promised*), and a result has no truth value: ``if result:`` raises
    ``TypeError``. Ask ``on_disk``, or compare ``local_durability``.
    """
    local_durability: Optional[str] = None
    local_durability_error: Optional[str] = None
    local_durability_detail: Optional[str] = None

    def __bool__(self) -> bool:
        raise TypeError(
            "a CommitResult has no truth value: the value is committed (a failed commit raises); "
            "read .local_durability or .on_disk for the gateway node's disk"
        )

    @property
    def on_disk(self) -> bool:
        """``True`` only when the gateway node established the slot on its own disk — not for
        ``"not_configured"``, and not for ``"failed"`` or ``"unknown"``."""
        return self.local_durability == "on_disk"

    @staticmethod
    def _from_json(data: dict) -> "CommitResult":
        d = data.get("local_durability")
        e = data.get("local_durability_error")
        why = data.get("local_durability_detail")
        return CommitResult(
            local_durability=None if d is None else str(d),
            local_durability_error=None if e is None else str(e),
            local_durability_detail=None if why is None else str(why),
        )


@dataclass
class LockGuard:
    """A distributed lock guard returned by :meth:`MyceliumAgent.distributed_lock`.

    Releases the lock when dropped (or :meth:`release` / :meth:`arelease` called).
    Supports both synchronous and async context-manager protocols::

        with agent.distributed_lock("my-lock") as guard:
            print("fencing token:", guard.token)

        guard = agent.distributed_lock("my-lock")   # acquired here, synchronously
        async with guard:                             # released on exit (``arelease``)
            ...
    """

    _agent:   "MyceliumAgent"
    guard_id: str
    token:    int  # monotonic fencing token (commit HLC); compare with >= to fence stale writers

    def release(self) -> None:
        """Release the lock synchronously."""
        with self._agent._pool.sync(timeout=5.0) as c:
            c.delete(f"/gateway/overlay/lock/{path_segment(self.guard_id)}")

    async def arelease(self) -> None:
        """Release the lock asynchronously."""
        async with self._agent._pool.asy(timeout=5.0) as c:
            await c.delete(f"/gateway/overlay/lock/{path_segment(self.guard_id)}")

    def __enter__(self) -> "LockGuard":
        return self

    def __exit__(self, *_: Any) -> None:
        self.release()

    async def __aenter__(self) -> "LockGuard":
        return self

    async def __aexit__(self, *_: Any) -> None:
        await self.arelease()


#: The timeout of a request when the caller sets none. Compared by identity, so a caller's own ``30.0`` is a choice.
_DEFAULT_TIMEOUT = 30.0
#: The timeout of a call that waits on consensus, when the caller sets none. The gateway answers within 37 s with the
#: node's defaults, and an election within 39: three ballots of two 5 s phases, the pauses between them, and what it waits for other proposers.
_CONSENSUS_TIMEOUT = 45.0


class MyceliumAgent:
    """HTTP gateway client for a Mycelium mesh node.

    All operations go through the node's HTTP gateway (``/gateway/*``
    endpoints). The gateway is started automatically when the node is
    configured with an ``http_port``.

    Args:
        host: Gateway host (usually ``"127.0.0.1"``).
        port: HTTP port the Mycelium node is listening on.
        timeout: Default request timeout in seconds. Unless you set it, the calls that wait on consensus
            (:meth:`consistent_set`, :meth:`distributed_lock`, :meth:`elect_leader`,
            :meth:`cross_group_propose`) have 45 s and every other call 30 s.
        token: Gateway bearer token; defaults to ``MYCELIUM_GATEWAY_TOKEN`` when unset.
        scheme: ``"http"`` (default) or ``"https"`` — a gateway serving TLS (``gateway_tls``, or a
            TLS-terminating proxy) is reached with ``scheme="https"``. Verification stays on.
        ca_file: PEM bundle of a private fleet CA to trust instead of the system store (the
            node-cert mode of ``gateway_tls`` serves the cluster CA's ``ca-cert.pem``).
    """

    def __init__(
        self,
        host:    str = "127.0.0.1",
        port:    int = 7946,
        timeout: float = _DEFAULT_TIMEOUT,
        *,
        token:   Optional[str] = None,
        scheme:  str = "http",
        ca_file: Optional[str] = None,
    ) -> None:
        self._base_url = base_url(host, port, scheme)
        self._timeout  = timeout
        # A caller's own timeout stands for every call, the general default's number included.
        self._consensus_timeout = _CONSENSUS_TIMEOUT if timeout is _DEFAULT_TIMEOUT else timeout
        # One persistent keep-alive client pool for every request/response call
        # (a fresh client per call exhausts macOS ephemeral ports at Group-scale
        # write rates — see mycelium/_pool.py). SSE streams stay dedicated but
        # carry the same headers (the gateway bearer) and the same TLS trust.
        self._pool     = ClientPool(self._base_url, timeout, token=token, ca_file=ca_file)

    # ── Lifecycle ───────────────────────────────────────────────────────────

    def close(self) -> None:
        """Close the pooled HTTP client. Optional — the OS reclaims sockets on
        process exit — but tidy for long-lived hosts creating many agents."""
        self._pool.close()

    async def aclose(self) -> None:
        """Async variant of :meth:`close` (also closes this loop's async client)."""
        await self._pool.aclose()

    def __enter__(self) -> "MyceliumAgent":
        return self

    def __exit__(self, *_: Any) -> None:
        self.close()

    async def __aenter__(self) -> "MyceliumAgent":
        return self

    async def __aexit__(self, *_: Any) -> None:
        await self.aclose()

    # ── Federated domains ───────────────────────────────────────────────────

    def federation(self) -> Federation:
        """The federation verbs on this node's gateway — discover a partner domain, read the
        exports it granted us, and call one.

        Shares this agent's connection pool and bearer, so it is cheap to call repeatedly.
        See :mod:`mycelium.federation`; the one thing to read before using it is what a
        refusal's ``sent`` and ``delivery`` fields mean.
        """
        return Federation(_pool=self._pool)

    # ── Artifact catalogue ──────────────────────────────────────────────────

    def artifacts(self) -> Artifacts:
        """The artifact catalogue's gateway door (plan A3): publish an **already-signed**
        catalogue line into the gossiped ``installable/`` catalogue. The key stays with the
        publisher; the bytes stay at the library. See :mod:`mycelium.artifacts`."""
        return Artifacts(_pool=self._pool)

    # ── Capability advertisement ────────────────────────────────────────────

    def advertise_capability(
        self,
        ns:                 str,
        name:               str,
        *,
        interval_secs:      float                  = 30,
        lease_secs:         float                  | None = None,
        attributes:         dict[str, Any]         | None = None,
        authorized_callers: list[str]              | None = None,
    ) -> CapabilityHandle:
        """Advertise a capability on the mesh.

        The capability is re-asserted on every ``interval_secs`` tick so late
        joiners discover it.  Drop the returned :class:`CapabilityHandle` to
        tombstone the advertisement.

        Args:
            ns:                 Capability namespace (e.g. ``"compute"``).
            name:               Capability name (e.g. ``"gpu"``).
            interval_secs:      Re-assertion interval, sent in whole seconds (a
                                fraction rounds up); the node accepts 1–3600.
            lease_secs:         If set, binds the advertisement to THIS
                                process's liveness: the node retracts it
                                unless :meth:`CapabilityHandle.heartbeat` is
                                called within every ``lease_secs`` window
                                (beat at ``lease_secs / 3`` for margin).
                                Without it, the node's refresh task keeps the
                                advert alive until :meth:`CapabilityHandle.drop`
                                or node shutdown — which outlives a crashed
                                client.
            attributes:         Typed key-value annotations.
            authorized_callers: If non-empty, only callers whose identity is
                                in this list will see the capability via
                                :meth:`resolve_capability`.  Leave empty for
                                unrestricted access.

        Returns:
            A :class:`CapabilityHandle`; call :meth:`CapabilityHandle.drop`
            or use as a context manager to retract.
        """
        # Whole seconds (post-360 row E): the gateway refuses a fraction, which it once replaced with 30.
        body: dict[str, Any] = {"ns": ns, "name": name, "interval_secs": _timer_period(interval_secs, "interval_secs")}
        if lease_secs is not None:
            # Whole seconds (0.2.10): the gateway reads `as_u64()`, and a fraction left the advert unleased.
            body["lease_secs"] = _timer_period(lease_secs, "lease_secs")
        if attributes:
            body["attributes"] = attributes
        if authorized_callers:
            body["authorized_callers"] = authorized_callers

        with self._pool.sync() as c:
            resp = c.post("/gateway/capability/advertise", json=body)
            resp.raise_for_status()
            handle_id = resp.json()["handle_id"]

        return CapabilityHandle(_agent=self, handle_id=handle_id)

    # ── Unit files (design-time-tooling.md Q2) ──────────────────────────────

    def declare_units(
        self,
        toml_text: str,
        *,
        interval_secs: float = 30,
        lease_secs:    float | None = None,
    ) -> "UnitHandle":
        """Declare a unit file's capabilities, requirements and groups on the node, under one handle.

        The node parses and validates the text with its own loader — the same file ``mycelium
        wire-check`` reads — so this SDK carries text and never a second parser. Hosting sections
        (``[hosts]``, ``[[presence]]``, ``[[activation]]``, ``[[serve]]``) are a stem's and are
        refused (422), as is ``[[schedule]]``, which runs only while something supplies its work — :meth:`schedule_runs` (adopter-surface Y12); ``[[lane]]``, ``[[mandate]]`` and ``[[rule]]`` are accepted as declarations and
        reported in :attr:`UnitHandle.not_enforced`. Drop the handle (or exit its context) to retract the whole
        unit; with ``lease_secs``, call :meth:`UnitHandle.heartbeat` within every window.
        """
        body: dict[str, Any] = {"toml": toml_text, "interval_secs": _timer_period(interval_secs, "interval_secs")}
        if lease_secs is not None:
            body["lease_secs"] = _timer_period(lease_secs, "lease_secs")  # as advertise_capability
        with self._pool.sync() as c:
            resp = c.post("/gateway/units/declare", json=body)
            resp.raise_for_status()
            data = resp.json()
        return UnitHandle(
            _agent=self,
            handle_id=data["handle_id"],
            principal=data.get("principal"),
            declared=data.get("declared", {}),
            not_enforced=list(data.get("not_enforced", [])),
        )

    # ── Grants (adopter-surface X3's door, the supervisor's side) ───────────────

    def grants_pending(self) -> list:
        """``GET /gateway/grants/pending`` (``grant:read``): the agents' open grant requests on this node, oldest
        first — each a dict with ``key`` (``grant/{agent}/{request}``), ``agent``, ``request``, ``asked_by`` (the node
        that asked, ``node:{id}``: the gateway lists a request only if this node signed it), ``tool``,
        ``arguments_digest`` and the rendering a human approves, ``policy_revision``, ``requested_at_ms`` and
        ``expires_at_ms``. A request answered or expired is not listed.
        """
        with self._pool.sync() as c:
            resp = c.get("/gateway/grants/pending")
            resp.raise_for_status()
            data = resp.json()
        return list(data.get("pending", [])) if isinstance(data, dict) else []

    def grants_issued(self, request: str) -> list:
        """``GET /gateway/grants/issued/{request}`` (``grant:read``): what became of the requests with this id, one dict for
        each holder that has one, for a supervisor about to revoke.

        Each has ``key`` (``grant/{agent}/{request}``) and ``state``: ``live``, ``ended``, ``revoked``, or ``barred`` (no door takes
        the grant for a new call, and :meth:`grant_revoke` still stops what runs under it), each with ``grant``, the signed grant,
        and ``arguments``; ``issued_elsewhere`` with ``issuer``, the node that can revoke it; ``unreadable``; and ``refused``,
        ``expired`` or ``pending``, where no grant was issued.
        """
        with self._pool.sync() as c:
            resp = c.get(f"/gateway/grants/issued/{path_segment(request)}")
            raise_for_refusal(resp)
            data = resp.json()
        return list(data.get("grants", [])) if isinstance(data, dict) else []

    # ── The audit trail ─────────────────────────────────────────────────────────

    def audit(self, *, node: Optional[str] = None, limit: Optional[int] = None) -> Dict[str, Any]:
        """``GET /gateway/audit`` (``audit:read``; a node built with ``compliance``): the audit streams this node holds, and for each
        record whether it stands.

        The answer has ``streams`` and ``refusals_not_recorded``. A stream has ``node``, ``count``, ``standing`` (how many records
        stand on what, and how many do not and why: ``{"attested:current_key": 12}``), ``conflict_from_seq``, ``verify_error``,
        ``head_hash`` and ``records``. A record's ``standing`` is ``{"is", "basis", "why", "key", "seen_at_ms"}``; :func:`audit_stands`
        reads it. ``node`` asks for one stream, ``limit`` for the newest records of each.
        """
        params: Dict[str, Any] = {k: v for k, v in (("node", node), ("limit", limit)) if v is not None}
        with self._pool.sync() as c:
            resp = c.get("/gateway/audit", params=params)
            raise_for_refusal(resp)
            return resp.json()

    def grant_decide(
        self,
        record: Dict[str, Any],
        decision: str,
        *,
        ttl_secs: Optional[int] = None,
        reason: Optional[str] = None,
        signer: Optional[Any] = None,
        node: Optional[str] = None,
    ) -> Dict[str, Any]:
        """``POST /gateway/grants/{agent}/{request}`` (``grant:issue``, or ``grant:relay`` with ``signer``): answer a
        pending request.

        ``record`` is the request as ``grants_pending()`` lists it or ``grants_stream()`` reports it, and the decision
        **names what was decided on** (identity-and-lifecycle I7-S): its tool, resource, arguments digest and expiry
        (:func:`~mycelium.shown_from_record`) — signed inside the decision with ``signer``, sent beside it without,
        which a gateway from 2.46.0 refuses. The node compares them with its own record and refuses a difference by name, so a record rewritten after it
        was read here is not the one decided.

        With ``signer`` (a :class:`~mycelium.ClientSigner` for a principal holding a client certificate and
        ``grant:issue`` at the node), the decision is signed (identity-and-lifecycle I3): the node records the signer
        as its actor, so this client's own bearer needs only ``grant:relay``. It is addressed to ``node`` — the node
        whose gateway this client talks to, read from ``GET /health`` when not given; ``agent`` is then the holder's
        principal, as the pending list's ``agent`` names it.

        ``decision`` is ``"issue"`` or ``"refuse"``; ``ttl_secs`` bounds an issued grant (default 300, at most
        3 600); ``reason`` is shown to the agent on a refusal. Issuing is itself an action the node's evaluator
        decides (D22). Returns the route's answer: the record's ``key``, the write's ``operation_id`` and
        ``local_durability``. Every refusal is raised by ``raise_for_status`` as an :class:`httpx.HTTPStatusError`,
        its body's ``error`` naming it:

        - the scope: 403 ``insufficient scope`` (neither ``grant:issue`` nor ``grant:relay``);
        - the request: 400 ``bad_request``; 400 ``malformed_request_id`` (an id no Mycelium door makes: no grant is issued on it);
          409 ``revocation_key_taken`` (something stands where the grant's revocation would go, so no door would take it: have
          the agent ask again); 404 ``unknown_request``; 409 ``not_a_member`` (an agent on no member
          node this gateway knows); 409 ``unreadable_request``; 409 ``already_answered``; 410 ``expired``; 409
          ``decision_in_flight`` while another decision on the request is being answered at that node — retry, and it
          answers ``already_answered`` once that one is written;
        - a signed decision: 400 ``decision_signature_malformed``; 403 ``not_the_decider`` (another key, a superseded
          one, or terms the signature does not cover); 403 ``decision_wrong_fleet``; 403 ``decision_retargeted``; 409 ``not_addressed_here``; 403
          ``stale``; 403 ``decider_lacks_scope``; 403 ``decision_unverifiable`` (the node has no identity); 409
          ``gateway_identity_issuer_unset``; 403 ``decision_grade_mismatch`` (a body naming a grade other than the
          one recorded for its key — a service's is ``service``; identity-and-lifecycle I7);
        - no ``signer``: 403 ``decision_unsigned``, whichever scope the bearer holds, at a gateway from 2.46.0;
        - what it names (I7-S): 403 ``decision_names_nothing`` (a decision signed without the record's block); 409
          ``decision_names_another_request`` (the node's record differs, the field named); 409
          ``unreadable_request`` (the node's record disagrees with itself);
        - the policy: 403 with the evaluator's reason (the actor — the decider of a signed decision — is not
          permitted), or 403 ``no_evaluator`` (no evaluator attached);
        - the node's memory of its answers (I7-S): 409 ``already_answered`` also when the node's own journal holds the
          answer and the KV no longer does; 409 ``decision_predates_start`` (a signed issue, at a node that cannot
          vouch for an earlier process's answers — no ``[persistence]``, a journal created at this start, or one it
          could not read — signed before its start plus ``max_clock_drift_ms``: sign again then);
        - the answer: 403 ``no_identity`` (the node cannot sign a grant); 409 ``already_revoked`` (a later checkpoint
          of this node's stands beside the request); 503 ``not_durable`` (the answer is not on disk — the WAL's or the
          node's decision journal; the request is still pending — retry); 500 ``serialise``.
        """
        from .client_sig import shown_from_record

        if not isinstance(record, dict):
            raise TypeError("grant_decide(record, decision): record is a row of grants_pending(), or a grant_request event")
        agent, request, shown = record.get("agent"), record.get("request"), shown_from_record(record)
        if not isinstance(agent, str) or not isinstance(request, str):
            raise ValueError("a request record names its agent and request")
        if decision not in ("issue", "refuse"):
            raise ValueError('decision must be "issue" or "refuse"')
        body: Dict[str, Any] = {"decision": decision}
        if ttl_secs is not None:
            body["ttl_secs"] = ttl_secs
        if reason is not None:
            body["reason"] = reason
        if signer is not None:
            body["signed"] = signer.sign_grant_decision(
                node if node is not None else self.node_id, agent, request, decision,
                ttl_secs=ttl_secs if decision == "issue" else None,
                reason=reason if decision == "refuse" else None,
                shown=shown,
            )
        elif shown is not None:
            body["shown"] = shown
        with self._pool.sync() as c:
            resp = c.post(f"/gateway/grants/{path_segment(agent)}/{path_segment(request)}", json=body)
            resp.raise_for_status()
            data = resp.json()
        return data if isinstance(data, dict) else {}

    async def grants_stream(self) -> AsyncIterator[Dict[str, Any]]:
        """``GET /gateway/grants/stream`` (``grant:read``): the open grant requests as they come, as an async
        iterator of events. Each is a dict with ``event`` — ``"grant_request"`` (a request record: ``request``,
        ``agent``, ``tool``, ``arguments`` or its withheld rendering, ``arguments_digest``, ``expires_at_ms``, ``key``)
        or ``"grant_answered"`` (``request``, ``node`` that answered, ``outcome`` ``issued`` · ``refused`` · ``revoked``, and for the first two ``issuer``,
        ``reason``; an issue then a revocation is two) or ``"grant_expired"`` (a reported request that lapsed
        unanswered) — and the record's fields. On connect the requests standing now come first; then each new one as
        it lands; a request is reported once. Break the loop to stop.
        """
        import json as _json
        url = f"{self._base_url}/gateway/grants/stream"
        async with self._pool.stream_client() as client:
            async with aconnect_sse(client, "GET", url) as event_source:
                async for event in event_source.aiter_sse():
                    data = _json.loads(event.data) if event.data else {}
                    if isinstance(data, dict):
                        data["event"] = event.event or "grant_request"
                        yield data

    def grant_revoke(self, agent: str, request: str, *, reason: Optional[str] = None, signer: Optional[Any] = None,
                     node: Optional[str] = None) -> Dict[str, Any]:
        """``POST /gateway/grants/{agent}/{request}/revoke`` (``grant:issue``, or ``grant:relay`` with ``signer``):
        revoke an issued grant, at the node that issued it. Revoking is an action the node's evaluator decides
        (``grant.revoke``). The grant is refused at every door afterwards, and work running under it is stopped.
        ``signer`` and ``node`` sign the revocation as :meth:`grant_decide` signs a decision; without a ``signer`` a gateway
        from 2.46.0 answers 403 ``decision_unsigned``. Returns the route's
        answer: the revoking checkpoint's ``key``, ``operation_id`` and ``local_durability``. Every refusal is raised by
        ``raise_for_status`` as an :class:`httpx.HTTPStatusError`, its body's ``error`` naming it:

        - the scope: 403 ``insufficient scope``;
        - the grant: 400 ``bad_request``; 404 ``not_issued``; 409 ``unreadable_grant``; 409 ``not_the_issuer``
          (revoke at the node that issued it); 409 ``already_revoked``; 409 ``decision_in_flight`` while another
          decision on the grant is being answered at that node — retry, and it answers ``already_revoked`` once that
          one is written;
        - a signed revocation: the signed-decision refusals :meth:`grant_decide` lists;
        - the policy: 403 with the evaluator's reason, or 403 ``no_evaluator``;
        - the answer: 403 ``no_identity`` (the node cannot sign the revoking checkpoint); 503 ``not_durable`` (the WAL
          did not take it; the revocation stands in this process only — retry; the node's decision journal is written
          best-effort and never refuses a revocation); 503 ``superseded`` (a member keeps writing over the records; the
          detail says whether the grant is refused all the same); 500 ``serialise``. A revocation is never fenced at a node's start, and one a member removed from the
          KV or wrote over is made again (I7-S).
        """
        body: Dict[str, Any] = {}
        if reason is not None:
            body["reason"] = reason
        if signer is not None:
            body["signed"] = signer.sign_grant_decision(node if node is not None else self.node_id, agent, request, "revoke", reason=reason)
        with self._pool.sync() as c:
            resp = c.post(f"/gateway/grants/{path_segment(agent)}/{path_segment(request)}/revoke", json=body)
            resp.raise_for_status()
            data = resp.json()
        return data if isinstance(data, dict) else {}

    def declare_from(self, path: str, **kwargs: Any) -> "UnitHandle":
        """:meth:`declare_units` over the unit file at ``path``."""
        with open(path, encoding="utf-8") as f:
            return self.declare_units(f.read(), **kwargs)

    # ── Capability resolution ───────────────────────────────────────────────

    def resolve_capability(
        self,
        ns:        str,
        name:      str,
        *,
        caller_id: str | None = None,
    ) -> list[dict[str, Any]]:
        """Return all live providers matching ``(ns, name)``.

        If ``caller_id`` is given, capabilities with a non-empty
        ``authorized_callers`` list are filtered to only those that include
        this identity — preventing token-bloat and confused-deputy exposure
        in LLM tool-discovery flows.

        Returns:
            List of provider dicts: ``{"node_id", "ns", "name", "attributes"}``.
        """
        params: dict[str, str] = {"ns": ns, "name": name}
        if caller_id is not None:
            params["caller_id"] = caller_id

        with self._pool.sync() as c:
            resp = c.get("/gateway/capability/resolve", params=params)
            resp.raise_for_status()
            return resp.json()["providers"]

    # ── Signal emission ─────────────────────────────────────────────────────

    def emit(
        self,
        kind:        str,
        payload:     bytes = b"",
        *,
        scope:       str = "cluster",
        correlation: Optional[str] = None,
        parent:      Optional[str] = None,
    ) -> bool:
        """Emit a signal into the mesh.

        Args:
            kind:    Signal kind string (e.g. ``"render-job"``).
            payload: Raw bytes payload.
            scope:   ``"cluster"`` (every node; default), ``"group:NAME"``, or
                     ``"node:IP:PORT"``.
            correlation: The run this work belongs to, sent as ``_meta.correlation`` (adopter-surface Y11): read only
                     when an exposure rule on the node selects this door, onto that door's decision record.
            parent:  The hash of the record this work depends on, sent as ``_meta.parent``; work naming an unresolved
                     effect is held by an exposure rule that selects this door.

        Returns:
            ``True`` if the signal was queued; ``False`` if the gossip shard
            was full (local delivery still occurred).
        """
        body = with_causal({
            "kind":        kind,
            "scope":       scope,
            "payload_b64": base64.b64encode(payload).decode(),
        }, correlation, parent)
        with self._pool.sync() as c:
            resp = c.post("/gateway/signal/emit", json=body)
            _raise_if_protected(resp)
            resp.raise_for_status()
            return bool(resp.json().get("ok", False))

    # ── Signal subscription (SSE) ───────────────────────────────────────────

    async def on_signal(self, kind: str) -> AsyncIterator[Signal]:
        """Async generator that yields admitted signals of ``kind``.

        Streams Server-Sent Events from the gateway until the caller breaks
        the loop or the connection is closed::

            async for sig in agent.on_signal("render-job"):
                result = await process(sig.payload)
                if done:
                    break
        """
        url = f"{self._base_url}/gateway/signal/sse/{path_segment(kind)}"
        async with self._pool.stream_client() as client:
            async with aconnect_sse(client, "GET", url) as event_source:
                resp = event_source.response
                if resp.status_code >= 400:
                    # A refused stream — a companion's kind without the family's `:read` (0.2.14), or a protected
                    # kind — is raised as the HTTP error, or ProtectedKindError, rather than as httpx-sse's
                    # content-type SSEError (#714's review, round 2), as `rpc_serve` does.
                    await resp.aread()
                    _raise_if_serve_refused(resp)
                    resp.raise_for_status()
                async for event in event_source.aiter_sse():
                    import json as _json
                    data   = _json.loads(event.data)
                    payload = base64.b64decode(data.get("payload_b64", ""))
                    yield Signal(
                        kind    = event.event or kind,
                        sender  = data.get("sender", ""),
                        payload = payload,
                        nonce   = int(data.get("nonce", 0)),
                    )

    # ── Demand pressure ─────────────────────────────────────────────────────

    def demand(self, ns: str, name: str) -> DemandStatus:
        """Return the demand-pressure snapshot for a capability filter.

        ``demand_pressure > 1.0`` means more requirers than providers —
        a supply gap that may warrant spinning up additional nodes.
        """
        with self._pool.sync() as c:
            resp = c.get("/gateway/demand", params={"ns": ns, "name": name})
            resp.raise_for_status()
            data = resp.json()
            return DemandStatus(
                ns              = data["ns"],
                name            = data["name"],
                providers       = data["providers"],
                requirers       = data["requirers"],
                demand_pressure = data["demand_pressure"],
            )

    # ── RPC call ────────────────────────────────────────────────────────────

    def rpc_call(
        self,
        target:       str,
        method:       str,
        payload:      bytes          = b"",
        *,
        timeout_secs: float          = 30,
    ) -> bytes:
        """Blocking RPC call to a named node.

        Args:
            target:       Node ID string (``"IP:PORT"``).
            method:       Signal kind used for the RPC. **Protected kinds** (``mcp.invoke``,
                          ``skill.invoke``, ``llm.invoke``, and any the operator lists) are refused
                          with :class:`ProtectedKindError`: call tools through ``/mcp`` and skills
                          through :class:`~mycelium.A2aClient`, where authority is checked.
            payload:      Request payload bytes.
            timeout_secs: Maximum wait time, sent in whole seconds — a fraction rounds up, never
                          below 1 (0.2.10; the gateway reads an integer and replaced a fraction
                          with its 30 s default).

        Returns:
            Response payload bytes.

        Raises:
            TimeoutError: If the node does not respond within ``timeout_secs``.
            CalleeRestartedError: If the node restarted meanwhile; a :class:`TimeoutError`, and as unknown.
            CalleeBusyError: If the node is full and did not run the call: sending it again is safe.
            CalleeRefusedError: If the node refused the call, with its ``reason``.
            httpx.HTTPStatusError: For other HTTP errors.
        """
        secs = whole_seconds(timeout_secs)
        body = {
            "target":       target,
            "method":       method,
            "payload_b64":  base64.b64encode(payload).decode(),
            "timeout_secs": secs,
        }
        with self._pool.sync(timeout=secs + 5.0) as c:
            resp = c.post("/gateway/rpc/call", json=body)
            _raise_if_protected(resp)
            _raise_if_refused(resp, target)
            if resp.status_code == 503 and _error_word(resp) == "busy":
                raise CalleeBusyError(f"{target} is full and did not run the call")
            if resp.status_code == 504:
                if _error_word(resp) == "callee_restarted":
                    raise CalleeRestartedError(f"{target} restarted during rpc_call: it may have run, or not")
                raise TimeoutError(f"rpc_call to {target} timed out after {timeout_secs}s")
            resp.raise_for_status()
            data = resp.json()
            if not data.get("ok"):
                raise RuntimeError(f"rpc_call failed: {data.get('error')}")
            return base64.b64decode(data.get("result_b64", ""))

    # ── KV store ────────────────────────────────────────────────────────────

    def get(self, key: str) -> bytes | None:
        """Read a KV entry by key.

        Returns the raw bytes value, or ``None`` when the key is absent or
        tombstoned. Application keys only: raises :class:`ProtectedKeyError` for a key in a
        namespace the substrate or a companion owns (the gateway's ``403 protected_key``; its
        message names the route that reads it).
        """
        with self._pool.sync() as c:
            resp = c.get("/gateway/kv", params={"key": key})
            _raise_if_protected(resp, key=key)
            resp.raise_for_status()
            return _found(resp.json(), "/gateway/kv")

    def set(
        self,
        key: str,
        value: bytes,
        *,
        correlation: Optional[str] = None,
        parent: Optional[str] = None,
    ) -> KvReceipt:
        """Write a KV entry and return its receipt.

        ``correlation`` (the run's id, one key segment) and ``parent`` (the content hash of the record this
        write depends on) ride at the body's top level and come back on the receipt (adopter-surface X4); a
        malformed value is refused with 400.

        The write is gossiped to all peers. Existing values are overwritten
        when the local HLC timestamp is strictly greater (LWW semantics).
        The receipt names what the gateway node established — rung 1 always, rung 2 as
        ``local_durability`` — and nothing above it (``docs/design/contracts-receipts.md``).

        Raises :class:`ProtectedKeyError` for a key in a namespace the substrate or a companion owns
        (the gateway's ``403 protected_key``; its message names the route to use).
        """
        body: Dict[str, Any] = {
            "key":       key,
            "value_b64": base64.b64encode(value).decode(),
        }
        if correlation is not None:
            body["correlation"] = correlation
        if parent is not None:
            body["parent"] = parent
        with self._pool.sync() as c:
            resp = c.post("/gateway/kv", json=body)
            _raise_if_protected(resp, key=key)
            resp.raise_for_status()
            try:
                data = resp.json()
            except ValueError:
                data = {}
        if not isinstance(data, dict):
            data = {}
        return KvReceipt(
            operation_id=data.get("operation_id"),
            local_durability=data.get("local_durability"),
            local_durability_error=data.get("local_durability_error"),
            local_durability_detail=data.get("local_durability_detail"),
            correlation=data.get("correlation"),
            parent=data.get("parent"),
        )

    def delete(self, key: str) -> None:
        """Tombstone a KV entry.

        The tombstone is gossiped so all live nodes remove the key. Raises
        :class:`ProtectedKeyError` for a key in an owned namespace, as :meth:`set` does.
        """
        with self._pool.sync() as c:
            resp = c.delete("/gateway/kv", params={"key": key})
            _raise_if_protected(resp, key=key)
            resp.raise_for_status()

    def keys(self, prefix: str | None = None) -> list[str]:
        """Return all live KV keys, optionally filtered by prefix — names, never values.

        The gateway leaves out the names of the namespaces it hides (grants, mailboxes, the audit
        chain and its checkpoints, client certificates, mandates, rights, schedules); a ``prefix`` inside one of them raises
        :class:`ProtectedKeyError` (its ``key`` is the prefix).

        Args:
            prefix: When given, only keys starting with this string are returned.
        """
        params: dict[str, str] = {}
        if prefix is not None:
            params["prefix"] = prefix
        with self._pool.sync() as c:
            resp = c.get("/gateway/kv/keys", params=params)
            _raise_if_protected(resp, key=prefix)
            resp.raise_for_status()
            return resp.json()["keys"]

    def set_with_min_acks(
        self,
        key: str,
        value: bytes,
        min_acks: int,
        *,
        timeout_secs: float = 5.0,
    ) -> int:
        """Write ``value`` under ``key`` and wait for peer acknowledgements.

        Since the substrate's item 1 PR 4b the gateway **asks** each peer whether it holds the
        operation, so this succeeds: the count is peers whose store holds this exact write and
        whose WAL ``fdatasync`` returned ``Ok``.

        .. note::

           Peers that do not answer are **unknown**, never "did not persist" — unreachable,
           mid-restart, or already holding a newer value all look the same from here. A timeout is
           not evidence the write failed; it is applied and gossiped either way, so do not retry
           the write on the strength of one.

        Returns the number of peers that acknowledged the write (always ≥ ``min_acks``
        on success). Raises :class:`TimeoutError` when fewer than ``min_acks`` peers
        confirm within ``timeout_secs``.

        The write is **not** rolled back on timeout — it has been applied locally and
        gossiped. ``min_acks=0`` returns ``0`` immediately without contacting peers.

        Args:
            key:          KV key to write.
            value:        Bytes to store.
            min_acks:     Minimum number of distinct peers that must answer that they hold this
                          exact write on disk.
            timeout_secs: Maximum seconds to wait for confirmations.

        Raises:
            TimeoutError: When fewer than ``min_acks`` peers confirmed in time.
            ProtectedKeyError: When ``key`` is in an owned namespace, as for :meth:`set`.
        """
        import base64
        body = {
            "key":          key,
            "value_b64":    base64.b64encode(value).decode(),
            "min_acks":     min_acks,
            "timeout_secs": timeout_secs,
        }
        # The node writes locally before it asks its peers: up to 7 s by default (wal_ack_timeout_ms + gossip_room_timeout_ms).
        with self._pool.sync(timeout=timeout_secs + 10.0) as c:
            resp = c.post("/gateway/kv/quorum", json=body)
            _raise_if_protected(resp, key=key)
            resp.raise_for_status()
            data = resp.json()
            if data.get("ok"):
                return int(data["acks_received"])
            raise TimeoutError(
                f"set_with_min_acks timed out ({data.get('acks_received', 0)} peer(s) acknowledged)"
            )

    def scan_prefix(self, prefix: str) -> dict[str, bytes]:
        """Return all live KV entries whose key starts with ``prefix``.

        Returns a ``{key: value_bytes}`` dict. Requires one HTTP call per key
        (keys + individual gets) — use sparingly for large keyspaces. Raises
        :class:`ProtectedKeyError` for a prefix that lists an owned namespace's keys: their
        values are refused, as for :meth:`get`.
        """
        result: dict[str, bytes] = {}
        for key in self.keys(prefix=prefix):
            val = self.get(key)
            if val is not None:
                result[key] = val
        return result

    # ── RPC serve / respond ─────────────────────────────────────────────────

    async def rpc_serve(
        self, kind: str, *, stops_on_cancel: bool = False, read_ahead: int = _READ_AHEAD,
    ) -> "AsyncIterator[RpcRequest]":
        """Async generator that yields incoming RPC requests of ``kind``.

        For each yielded :class:`RpcRequest`, call :meth:`rpc_respond` to
        complete the round-trip before processing the next request::

            async for req in agent.rpc_serve("my.method"):
                result = process(req.payload)
                agent.rpc_respond(req, result)

        On a scoped gateway, serving needs the ``mesh:serve`` scope (for this stream and for
        :meth:`rpc_respond`). A serving agent should not hold ``mesh:write``, which also opens
        :meth:`rpc_call`.

        **Cancellation** (identity-and-lifecycle I4). When a call's authority lapses — its caller's mandate, or the
        gateway cancelled it — the node stops waiting: it answers the caller ``cancelled``, sets the request's
        ``cancelled`` event, and discards a later :meth:`rpc_respond`. That is the node's promise, not yours.

        ``stops_on_cancel=True`` is **your** promise: you declare that you stop a call's work when its ``cancelled``
        is set, and confirm with :meth:`rpc_confirm_stopped` once it has stopped. Only a declaring subscriber is
        served a call under a rule declared cancellable (an undeclared one is refused it, ``door_cannot_stop``); the
        node records a stop it can confirm only on your confirmation, and counts an answer you send more than a
        second after the stop was asked (``rpc_serve_answered_after_lapse``). A declaring stream reads ahead of you, so
        a cancel reaches a request you are still working on, whatever else is waiting: the stream is read without
        pause. What bounds it is the node: it hands a declaring stream at most ``read_ahead`` requests the stream has
        not yet ended (256 by default and at most; an answer or a confirmation ends one, as does 300 s), and keeps
        the rest in its own channel, where its admission sees a busy worker. So answer, or confirm, every request you
        take. Confirm only once the work **has** stopped::

            async for req in agent.rpc_serve("my.method", stops_on_cancel=True):
                work = asyncio.create_task(process(req.payload))
                stop = asyncio.create_task(req.cancelled.wait())
                done, _ = await asyncio.wait({work, stop}, return_when=asyncio.FIRST_COMPLETED)
                if work in done:
                    stop.cancel()
                    agent.rpc_respond(req, work.result())
                else:
                    work.cancel()
                    try:
                        await work          # wait until it has actually stopped
                    except asyncio.CancelledError:
                        pass
                    agent.rpc_confirm_stopped(req)
        """
        import json as _json
        url = f"{self._base_url}/gateway/rpc/serve/{path_segment(kind)}"
        # Every stream says it reads `cancel` events (a node sends none to a stream that does not, since an older
        # client would read one as a request); a declaring one makes its promise.
        params = {"cancel_events": "true"}
        if stops_on_cancel:
            params["stops_on_cancel"] = "true"
            # The node's window for this stream: how many requests it hands out before one is ended.
            params["read_ahead"] = str(max(1, min(int(read_ahead), _READ_AHEAD)))
        # The requests handed out and not yet cancelled, so a `cancel` event finds its request. Bounded: the oldest
        # go first — a request that old has long been answered.
        handed: "Dict[tuple[str, str], RpcRequest]" = {}

        def parse(event: Any) -> "Optional[RpcRequest]":
            data = _json.loads(event.data)
            if event.event == "evicted" and data.get("error") == "evicted":
                # The node took the kind: never return as though the stream had simply ended.
                raise ServeEvictedError(str(data.get("kind", kind)), str(data.get("message", "evicted")))
            if event.event == "cancel" and data.get("cancel") is True:
                req = handed.pop((str(data.get("sender", "")), str(data.get("nonce_hex", ""))), None)
                # This stream's own cancel of a request it handed out: the one ground for a confirmation.
                if req is not None and data.get("stream") == req.stream:
                    req._cancel_received = True
                    req.cancelled.set()
                return None
            req = RpcRequest(
                kind      = event.event or kind,
                nonce_hex = data.get("nonce_hex", ""),
                sender    = data.get("sender", ""),
                payload   = base64.b64decode(data.get("payload_b64", "")),
                caller    = data.get("caller"),
                stream    = data.get("stream"),
            )
            handed[(req.sender, req.nonce_hex)] = req
            while len(handed) > _HANDED_KEPT:
                handed.pop(next(iter(handed)))
            return req

        async with self._pool.stream_client() as client:
            async with aconnect_sse(client, "GET", url, params=params) as event_source:
                resp = event_source.response
                if resp.status_code >= 400:
                    # A kind the node serves itself is refused 403 with a JSON body (0.2.12): raised as
                    # ProtectedKindError rather than as an SSE content-type error.
                    await resp.aread()
                    _raise_if_serve_refused(resp)
                    resp.raise_for_status()
                if not stops_on_cancel:
                    # Read as you ask: a `cancel` event is seen when you next ask for a request.
                    async for event in event_source.aiter_sse():
                        req = parse(event)
                        if req is not None:
                            yield req
                    return
                # Declared: the stream is read beside you and never paused, so a cancel reaches the request you are
                # working on whatever is queued behind it (#806's confirm round, C1). The queue is bounded by the
                # node, which hands this stream at most `read_ahead` requests it has not ended.
                queue: "asyncio.Queue[Any]" = asyncio.Queue()
                end = object()

                async def pump() -> None:
                    try:
                        async for event in event_source.aiter_sse():
                            req = parse(event)
                            if req is not None:
                                queue.put_nowait(req)
                        queue.put_nowait(end)
                    except Exception as e:  # noqa: BLE001 — handed to the iterating caller, raised there
                        queue.put_nowait(e)

                reader = asyncio.create_task(pump())
                try:
                    while True:
                        item = await queue.get()
                        if item is end:
                            return
                        if isinstance(item, BaseException):
                            raise item
                        yield item
                finally:
                    reader.cancel()

    def rpc_respond(self, request: "RpcRequest", result: bytes = b"") -> None:
        """Send a reply to an incoming RPC request.

        Args:
            request: The :class:`RpcRequest` received from :meth:`rpc_serve`.
            result:  Raw bytes reply payload.
        """
        body = {
            "nonce_hex":  request.nonce_hex,
            "sender":     request.sender,
            "result_b64": base64.b64encode(result).decode(),
        }
        if request.stream is not None:
            body["stream"] = request.stream
        with self._pool.sync() as c:
            c.post("/gateway/rpc/respond", json=body).raise_for_status()

    def rpc_confirm_stopped(self, request: "RpcRequest") -> bool:
        """Confirm that you stopped the work of a request the node cancelled (identity-and-lifecycle I4).

        Your own word, sent once the work has stopped: it is the only thing the node records a confirmed stop on — a
        cancel's receipt then reads ``Stopped`` — and it speaks only for the stream the request came on (``stream``).
        Returns ``True`` when the node took it, ``False`` when the node refused it (``409``: ``not_cancelled``,
        ``stream_required``, ``not_your_stream``; nothing is recorded or sent).

        Raises :class:`CancelNotReceivedError`, sending nothing, unless this request's stream received a ``cancel``
        event for it: the SDK never claims a stop it was not asked for. (An older node, which sends no ``cancel``
        event, would deliver a ``"stopped": true`` as an empty answer; it is never sent one.)
        """
        if not request._cancel_received:
            raise CancelNotReceivedError(
                f"no cancel event was received for request {request.nonce_hex} on its stream; a stop is confirmed only when asked"
            )
        body = {"nonce_hex": request.nonce_hex, "sender": request.sender, "stopped": True, "stream": request.stream}
        with self._pool.sync() as c:
            resp = c.post("/gateway/rpc/respond", json=body)
            if resp.status_code == 409:
                return False
            resp.raise_for_status()
            return True

    # ── Schedules (adopter-surface Y12) ─────────────────────────────────────

    async def schedule_runs(
        self, decl: "ScheduleDeclaration", on_status: "Optional[Any]" = None,
    ) -> "AsyncIterator[ScheduleRun]":
        """Declare a ``[[schedule]]`` through the gateway and receive its runs, for as long as you iterate.

        The node this agent is connected to stands in the schedule's holder band for you: it is a candidate while the
        stream is open, elected by rendezvous with every other node running the id, and hands you each run it decides
        while holding. Answer every run with :meth:`schedule_ack` within one period: an acknowledged run is the slot
        run; a run you never answer — the stream closed, the process went away — is traced ``unacknowledged`` and its
        slot is **not** recorded, so the next holder decides it (on time, or as a missed run under ``on_missed``).
        Leaving the iteration closes the stream and withdraws the candidacy::

            async for run in agent.schedule_runs(ScheduleDeclaration("close", 60, ("ledger", "closer"))):
                close_the_day(run.operation_id)
                agent.schedule_ack(run)

        The node must match ``holders`` — advertise that capability on it, e.g. with :meth:`declare_units`. Scope
        ``schedule:run``. Refusals raise :class:`ScheduleRefusedError`. ``on_status``, if given, is called with each
        change of what the node says when it hands out nothing — ``"not_eligible"`` (it does not match ``holders``),
        ``"warming_up"``, ``"not_holder"``, ``"stood_down"``, …
        """
        import json as _json
        url = f"{self._base_url}/gateway/schedules/run"
        async with self._pool.stream_client() as client:
            async with aconnect_sse(client, "GET", url, params={"toml": decl.toml()}) as event_source:
                resp = event_source.response
                if resp.status_code >= 400:
                    await resp.aread()
                    if resp.status_code in (400, 409, 422):
                        try:
                            data = resp.json()
                        except ValueError:
                            data = {}
                        raise ScheduleRefusedError(resp.status_code, str(data.get("error", "refused")), str(data.get("detail", "")))
                    resp.raise_for_status()
                async for event in event_source.aiter_sse():
                    if event.event == "status":
                        if on_status is not None:
                            on_status(str(_json.loads(event.data).get("reason", "")))
                        continue
                    if event.event != "run":
                        continue  # `declared`, the stream's first word
                    d = _json.loads(event.data)
                    yield ScheduleRun(
                        run_id        = d["run_id"],
                        schedule      = d["schedule"],
                        slot          = int(d["slot"]),
                        kind          = d["kind"],
                        first_slot    = int(d["first_slot"]),
                        slot_start_ms = int(d["slot_start_ms"]),
                        operation_id  = d["operation_id"],
                    )

    def schedule_ack(self, run: "ScheduleRun", error: Optional[str] = None) -> None:
        """Answer a run :meth:`schedule_runs` handed you: no ``error``, the slot is run; an ``error``, the work failed
        (an on-time slot is retried at the next tick). Raises :class:`UnservedRunError` for a run not handed to this
        principal, answered already, or ended without an answer."""
        body: Dict[str, Any] = {"run_id": run.run_id, "ok": error is None}
        if error is not None:
            body["error"] = error
        with self._pool.sync() as c:
            resp = c.post("/gateway/schedules/ack", json=body)
            if resp.status_code == 403:
                try:
                    data = resp.json()
                except ValueError:
                    data = {}
                if data.get("error") == "unserved_run":
                    raise UnservedRunError(run.run_id, str(data.get("message", "unserved_run")))
            resp.raise_for_status()

    # ── Providing an MCP tool (#974) ────────────────────────────────────────

    async def serve_tool(
        self,
        name:            str,
        schema:          Optional[Dict[str, Any]] = None,
        description:     Optional[str] = None,
        stops_on_cancel: bool = False,
    ) -> "AsyncIterator[ToolCall]":
        """Provide the MCP tool ``name`` from this process, for as long as you iterate (#974).

        The connected node registers ``tools/{name}/{node}`` and serves the tool itself, and hands you each call its
        own ``/mcp`` admitted as a :class:`ToolCall`. **Callable only through the connected node's gateway**: other
        nodes' gateways do not list or call it, and the node refuses a member's direct ``mcp.invoke`` of it. Answer
        each with :meth:`arespond_tool` (or the blocking :meth:`respond_tool`). Leaving the iteration closes the
        stream: the node withdraws the tool, and a call you were handed and had not answered is answered an error::

            async for call in agent.serve_tool("lookup", {"type": "object", "properties": {"q": {"type": "string"}}},
                                               description="Look a thing up"):
                await agent.arespond_tool(call, {"found": find(call.arguments["q"])})

        When the node ends the stream the iteration raises :class:`ToolWithdrawnError` naming why (``reason``):
        ``taken_over`` (a new ``serve_tool`` of the name by the same principal — a reconnect), ``superseded`` (a newer
        registration of the name on the node), ``provided_elsewhere`` (another node provides the name now),
        ``overflowed`` (this process stopped reading the stream), ``shutting_down`` (the node is shutting down), or
        ``stream_ended`` (the connection closed or broke). Reconnect by calling ``serve_tool`` again.

        ``schema`` is the tool's MCP ``inputSchema`` (default ``{"type": "object"}``); ``description`` is listed with
        it, and may not differ from a ``description`` in the schema. ``stops_on_cancel=True`` declares that you stop a
        call's work when it is cancelled (:attr:`ToolCall.cancelled`); only such a tool is handed a call under a
        cancellable rule. Calls come one at a time: the next is handed out once you answer this one; the node stops
        waiting 25 s after its gateway dispatched the call (five sixths of the dispatcher's wait). A malformed event
        raises :class:`ToolProtocolError`. Scope ``mcp:provide``. A name another node provides, or another
        principal holds on the node, raises :class:`ToolNameHeldError`; your own open of the name still being made
        :class:`ToolNameSettlingError` (retry); any other refusal (a cap: 16 streams per principal, 256 per node, 60
        opens a minute) :class:`ToolProvideRefusedError` or, for a missing scope, :class:`ToolProvideForbiddenError`.
        """
        import json as _json
        url = f"{self._base_url}/gateway/mcp/provide"
        request: Dict[str, Any] = {"name": name, "schema": schema if schema is not None else {"type": "object"}}
        if description is not None:
            request["description"] = description
        if stops_on_cancel:
            request["stops_on_cancel"] = True
        held: Dict[str, ToolCall] = {}
        async with self._pool.stream_client() as client:
            async with aconnect_sse(client, "POST", url, json=request) as event_source:
                resp = event_source.response
                if resp.status_code >= 400:
                    await resp.aread()
                    raise _provide_refusal(resp)
                events = event_source.aiter_sse()
                while True:
                    try:
                        event = await events.__anext__()
                    except StopAsyncIteration:
                        break
                    except httpx.TransportError as e:
                        raise ToolWithdrawnError("stream_ended", f"the connection broke: {e}") from e
                    d = _tool_event(event.event, event.data) if event.event in ("cancel", "withdrawn", "call") else {}
                    if event.event == "cancel":
                        cancelled = held.pop(str(d.get("call_id", "")), None)
                        if cancelled is not None:
                            cancelled.cancelled = True
                            cancelled.cancel_reason = d.get("reason")
                        continue
                    if event.event == "withdrawn":
                        raise ToolWithdrawnError(str(d.get("reason", "withdrawn")), str(d.get("message", "")))
                    if event.event != "call":
                        continue  # `provided`, the stream's first word
                    for field in ("call_id", "tool", "principal"):
                        if not isinstance(d.get(field), str):
                            raise ToolProtocolError("call", f"the event has no string `{field}`")
                    call = ToolCall(
                        call_id         = d["call_id"],
                        tool            = d["tool"],
                        principal       = d["principal"],
                        carried_mandate = d.get("carried_mandate"),
                        arguments       = d.get("arguments"),
                    )
                    # Only the call in hand can still be cancelled: the node hands out the next once it has ended.
                    held.clear()
                    held[call.call_id] = call
                    yield call
                raise ToolWithdrawnError("stream_ended", "the stream ended without a `withdrawn` event: the connection closed")

    def respond_tool(self, call: "ToolCall", result: Any = None, error: Optional[str] = None) -> None:
        """Answer a call :meth:`serve_tool` handed you: ``result`` (any JSON value) is the caller's ``tools/call``
        result; ``error`` its JSON-RPC error. Returning means the caller is given this answer. Raises
        :class:`UnknownToolCallError` for a call already answered, cancelled, or whose stream ended, and
        :class:`ToolProvideForbiddenError` for one handed to another principal's stream. **Blocking**, as
        :meth:`rpc_respond` and :meth:`schedule_ack` are: inside the event loop that iterates :meth:`serve_tool`, use
        :meth:`arespond_tool`."""
        with self._pool.sync() as c:
            _raise_for_answer(call, c.post("/gateway/mcp/provide/respond", json=_answer_body(call, result, error)))

    async def arespond_tool(self, call: "ToolCall", result: Any = None, error: Optional[str] = None) -> None:
        """Async variant of :meth:`respond_tool`."""
        async with self._pool.asy() as c:
            _raise_for_answer(call, await c.post("/gateway/mcp/provide/respond", json=_answer_body(call, result, error)))

    def schedule_last(self, schedule_id: str) -> list[Dict[str, Any]]:
        """The last run of **your own** schedule ``schedule_id``, as the connected node has it: one
        ``{"node", "slot", "period_ms", "phase_ms"}`` per node that has held it, empty before the first
        acknowledged run (``GET /gateway/schedules/last``, scope ``schedule:run``; 0.2.16). The id is the one
        you declared; the gateway reads the entries of your principal's schedule and no other. The raw KV
        routes refuse ``sched/``, so this is the read."""
        with self._pool.sync() as c:
            data = c.get("/gateway/schedules/last", params={"id": schedule_id}).raise_for_status().json()
        return list(data.get("last", [])) if isinstance(data, dict) else []

    # ── Scatter-gather ──────────────────────────────────────────────────────

    def scatter_gather(
        self,
        targets:      list[str],
        method:       str,
        payload:      bytes = b"",
        *,
        min_ok:       int   = 1,
        timeout_secs: float = 10,
    ) -> list[dict[str, Any]]:
        """Fan-out an RPC to multiple targets and collect at least ``min_ok`` replies.

        Args:
            targets:      List of target node IDs (``"IP:PORT"``).
            method:       Signal kind (e.g. ``"echo"``).
            payload:      Request payload bytes.
            min_ok:       Minimum number of successful replies to wait for. Default **1** — the
                          gateway's own default: the call returns at the first reply and the
                          others are cancelled. Pass ``min_ok=len(targets)`` to wait for every
                          target (``mycelium-ts`` defaults to 1 too since 0.2.4).
            timeout_secs: Maximum wait time, sent in whole seconds — a fraction rounds up, never
                          below 1 (0.2.10; the gateway replaced a fraction with its 10 s default).

        Returns:
            List of ``{"sender": "IP:PORT", "result": b"…"}`` dicts — ``result`` is the reply's
            payload, decoded from the gateway's base64.

        Raises:
            TimeoutError: Fewer than ``min_ok`` replies arrived.
            httpx.HTTPStatusError: For other HTTP errors.
        """
        secs = whole_seconds(timeout_secs)
        body = {
            "targets":      targets,
            "method":       method,
            "payload_b64":  base64.b64encode(payload).decode(),
            "timeout_secs": secs,
            "min_ok":       min_ok,
        }
        with self._pool.sync(timeout=secs + 5.0) as c:
            resp = c.post("/gateway/scatter", json=body)
            _raise_if_protected(resp)
            if resp.status_code == 504:
                raise TimeoutError(
                    f"scatter_gather: fewer than {min_ok} replies in {timeout_secs}s"
                )
            resp.raise_for_status()
            data = resp.json()
            if not data.get("ok"):
                raise TimeoutError(
                    f"scatter_gather: {data.get('error', 'insufficient replies')}"
                )
            return [
                {
                    "sender":    r["sender"],
                    "result":    base64.b64decode(r.get("result_b64", "")),
                }
                for r in data.get("replies", [])
            ]

    # ── Mailbox ─────────────────────────────────────────────────────────────

    async def mailbox(self, kind: str) -> "AsyncIterator[MailboxEvent]":
        """Async generator that yields mailbox events of ``kind`` for this node.

        Events are delivered in HLC-causal order and tombstoned after delivery
        (at-least-once within the gossip TTL window)::

            async for event in agent.mailbox("task.result"):
                print(event.sender, event.payload)
        """
        url = f"{self._base_url}/gateway/mailbox/{path_segment(kind)}"
        async with self._pool.stream_client() as client:
            async with aconnect_sse(client, "GET", url) as event_source:
                resp = event_source.response
                if resp.status_code >= 400:
                    # A refused stream — a kind `mailbox/deliver` refuses (a protected kind, one of the
                    # substrate's own, an RPC reply kind), or a missing scope — is raised as ProtectedKindError
                    # or the HTTP error, rather than as httpx-sse's content-type SSEError, as `on_signal` does.
                    await resp.aread()
                    _raise_if_serve_refused(resp)
                    resp.raise_for_status()
                async for event in event_source.aiter_sse():
                    import json as _json
                    data    = _json.loads(event.data)
                    payload = base64.b64decode(data.get("payload_b64", ""))
                    yield MailboxEvent(
                        kind    = data.get("kind", kind),
                        sender  = data.get("sender", ""),
                        payload = payload,
                    )

    def deliver_event(
        self,
        target:  str,
        kind:    str,
        payload: bytes = b"",
        *,
        correlation: Optional[str] = None,
        parent:      Optional[str] = None,
    ) -> None:
        """Deliver a mailbox event to a target node.

        The event is written to the gossip KV store at
        ``mailbox/{target}/{kind}/{hlc_ts}/{sender}`` (the sender is the node the
        gateway runs on) and gossiped to all peers.
        The target's :meth:`mailbox` watcher picks it up and tombstones it
        on delivery (at-least-once within the gossip TTL).

        Args:
            target:  Target node ID (``"IP:PORT"``).
            kind:    Event kind string.
            payload: Raw bytes payload.
            correlation: The run this work belongs to, sent as ``_meta.correlation`` (adopter-surface Y11): read only
                     when an exposure rule on the node selects this door, onto that door's decision record.
            parent:  The hash of the record this work depends on, sent as ``_meta.parent``; work naming an unresolved
                     effect is held by an exposure rule that selects this door.
        """
        body = with_causal({
            "target":      target,
            "kind":        kind,
            "payload_b64": base64.b64encode(payload).decode(),
        }, correlation, parent)
        with self._pool.sync() as c:
            resp = c.post("/gateway/mailbox/deliver", json=body)
            _raise_if_protected(resp)
            resp.raise_for_status()

    # ── Overlay: consistent KV ─────────────────────────────────────────────

    def consistent_set(self, key: str, value: bytes) -> CommitResult:
        """Ballot-serialized (consensus-durable) write. Runs a consensus round before writing ``key``.
        Of two concurrent writes of different values to one key, at most one succeeds (substrate >= 2.30.0).
        ``consistent_get`` is a local read and may lag by up to one anti-entropy round.

        Returns a :class:`CommitResult` — ``.local_durability`` says what the commit established on
        the gateway node's own disk.
        Raises :class:`SupersededError` when the slot was decided for another value (409, 0.2.8); a plain
        ``httpx.HTTPStatusError`` for 409 ``topology_unsatisfied`` or a 504 timeout (which does not mean the
        value lost: read the key); and :class:`ProtectedKeyError` for a key in an owned namespace, as
        :meth:`set` does."""
        body = {"key": key, "value_b64": base64.b64encode(value).decode()}
        with self._pool.sync(timeout=self._consensus_timeout) as c:
            r = c.post("/gateway/overlay/consistent/set", json=body)
            _raise_if_protected(r, key=key)
            _raise_if_superseded(r)
            r.raise_for_status()
            data = r.json()
            if not data.get("ok"):
                raise RuntimeError(data.get("error", "consistent_set failed"))
        return CommitResult._from_json(data)

    def consistent_get(self, key: str) -> Optional[bytes]:
        """Read the latest ballot-committed value for ``key`` visible to this node (local, eventually consistent). Returns ``None`` if not found.

        Raises :class:`ProtectedKeyError` for a key in an owned namespace, as :meth:`get` does."""
        with self._pool.sync() as c:
            resp = c.get("/gateway/overlay/consistent/get", params={"key": key})
            _raise_if_protected(resp, key=key)
            data = resp.raise_for_status().json()
        return _found(data, "/gateway/overlay/consistent/get")

    # ── Overlay: distributed lock ───────────────────────────────────────────

    def distributed_lock(self, name: str, *, ttl_secs: float = 30) -> LockGuard:
        """Acquire a named distributed lock via cluster consensus.

        Returns a :class:`LockGuard` that releases the lock when dropped.
        Use as a context manager for automatic release::

            with agent.distributed_lock("my-lock") as guard:
                print("fencing token:", guard.token)
        """
        # Whole seconds (0.2.10): the route reads `Option<u64>` and refused a fraction 422.
        body = {"name": name, "ttl_secs": whole_seconds(ttl_secs, name="ttl_secs")}
        with self._pool.sync(timeout=self._consensus_timeout) as c:
            resp = c.post("/gateway/overlay/lock/acquire", json=body)
            _raise_if_superseded(resp)
            data = resp.raise_for_status().json()
        if not data.get("ok"):
            raise RuntimeError(data.get("error", "lock acquisition failed"))
        return LockGuard(_agent=self, guard_id=data["guard_id"], token=int(data["token"]))

    # ── Overlay: leader election ────────────────────────────────────────────

    def elect_leader(self, group: str) -> str:
        """Elect a leader for ``group`` via consensus. Returns the winner's ``"IP:PORT"``."""
        body = {"group": group}
        with self._pool.sync(timeout=self._consensus_timeout) as c:
            resp = c.post("/gateway/overlay/elect", json=body)
            _raise_if_superseded(resp)
            data = resp.raise_for_status().json()
        if not data.get("ok"):
            raise RuntimeError(data.get("error", "election failed"))
        return data["leader"]

    def elect_leader_receipt(self, group: str, *, ttl_secs: Optional[float] = None) -> Leadership:
        """Elect a leader for ``group``, as :meth:`elect_leader`, and say **until when**: a :class:`Leadership`.

        ``ttl_secs`` is the lease asked for (30 s when omitted; 1–3600). Calling again renews it. The lease that was decided can
        have begun with an earlier call, so act as the leader until :attr:`Leadership.deadline`, and not for ``ttl_secs``.
        Raises ``RuntimeError`` when the gateway does not say when the lease ends (older than 3.0.0). The election was held
        all the same, and the gateway's node may lead until its lease ends."""
        body: dict[str, Any] = {"group": group}
        if ttl_secs is not None:
            body["ttl_secs"] = whole_seconds(ttl_secs, name="ttl_secs")
        sent = time.monotonic()
        with self._pool.sync(timeout=self._consensus_timeout) as c:
            resp = c.post("/gateway/overlay/elect", json=body)
            _raise_if_superseded(resp)
            data = resp.raise_for_status().json()
        if not data.get("ok"):
            raise RuntimeError(data.get("error", "election failed"))
        return Leadership._from_json(data, sent)

    # ── Cross-group consensus ───────────────────────────────────────────────

    def cross_group_propose(
        self,
        slot: str,
        value: bytes,
        groups: list[dict],
    ) -> CommitResult:
        """Propose ``value`` for ``slot`` requiring independent quorum from each group.
        Returns a :class:`CommitResult` (``.local_durability`` — on the gateway node's own disk).
        Raises ``RuntimeError`` if the commit failed.

        Application slots only: raises :class:`ProtectedSlotError` for a slot in a family a component or
        one of the substrate's own verbs proposes in (``cn/``, ``clog/``, ``electorate/``, ``ae-seat/``,
        ``lock/``, ``leader/``, ``consistent/``) — the gateway's ``403 protected_slot``,
        whose message names the route to use.

        ``groups`` is a list of dicts with keys ``group`` (str), ``quorum`` (float,
        default ``0.5``), and ``veto`` (bool, default ``False``).  The proposal commits
        only when **all** specified groups individually reach their quorum fraction.

        Example::

            agent.cross_group_propose(
                "pipeline/config",
                json.dumps(new_config).encode(),
                [
                    {"group": "llm-workers",  "quorum": 0.5, "veto": False},
                    {"group": "compliance",   "quorum": 0.5, "veto": True},
                ],
            )
        """
        body: dict = {
            "slot":      slot,
            "value_b64": base64.b64encode(value).decode(),
            "groups":    [
                {"group": g["group"], "quorum": g.get("quorum", 0.5), "veto": g.get("veto", False)}
                for g in groups
            ],
        }
        with self._pool.sync(timeout=self._consensus_timeout) as c:
            resp = c.post("/gateway/consensus/cross_group_propose", json=body)
            _raise_if_protected(resp, slot=slot)
            _raise_if_superseded(resp)
            data = resp.raise_for_status().json()
        if not data.get("ok"):
            raise RuntimeError(data.get("error", "cross_group_propose failed"))
        return CommitResult._from_json(data)

    # ── Overlay: ordered log ────────────────────────────────────────────────

    def append(self, stream: str, value: bytes) -> int:
        """Append ``value`` to ``stream``. Returns the HLC timestamp of the entry.

        Raises :class:`ProtectedStreamError` for a stream under ``cn/``, ``wiki/`` or ``reason/``."""
        body = {"stream": stream, "value_b64": base64.b64encode(value).decode()}
        with self._pool.sync() as c:
            resp = c.post("/gateway/overlay/log/append", json=body)
            _raise_if_protected(resp, stream=stream)
            data = resp.raise_for_status().json()
        return data["hlc"]

    def scan_log(
        self,
        stream:   str,
        *,
        from_hlc: int = 0,
        to_hlc:   int = 2**64 - 1,
    ) -> list[LogEntry]:
        """Range scan of ``stream``. Returns entries with HLC in ``[from_hlc, to_hlc)``.

        Raises :class:`ProtectedStreamError` for a stream under ``cn/``, ``wiki/`` or ``reason/``."""
        params: dict[str, Any] = {"stream": stream, "from": from_hlc, "to": to_hlc}
        with self._pool.sync() as c:
            resp = c.get("/gateway/overlay/log/scan", params=params)
            _raise_if_protected(resp, stream=stream)
            data = resp.raise_for_status().json()
        return [LogEntry(hlc=e["hlc"], value=base64.b64decode(e["value_b64"])) for e in data]

    def compact_log(self, stream: str, before_hlc: int) -> None:
        """Tombstone all entries in ``stream`` with HLC < ``before_hlc``.

        Raises :class:`ProtectedStreamError` for a stream under ``cn/``, ``wiki/`` or ``reason/``."""
        body = {"stream": stream, "before_hlc": before_hlc}
        with self._pool.sync() as c:
            resp = c.post("/gateway/overlay/log/compact", json=body)
            _raise_if_protected(resp, stream=stream)
            resp.raise_for_status()

    async def subscribe_log(
        self,
        stream:    str,
        *,
        since_hlc: int = 0,
    ) -> AsyncIterator[LogEntry]:
        """Subscribe to live entries in ``stream`` at or after ``since_hlc``.

        Yields :class:`LogEntry` objects as they arrive::

            async for entry in agent.subscribe_log("events"):
                print(entry.hlc, entry.value)

        Every entry at or after ``since_hlc`` is yielded once per subscription, including one that arrives
        late (a peer's entry at the same stamp, or one stamped below the last yielded), so stamps are not
        always increasing. ``since_hlc`` is a floor, not a resume token: to resume, pass the **highest**
        ``entry.hlc`` handled — not the most recent, which can be lower, and not ``entry.hlc + 1``, which
        skips a late sibling at that stamp — and expect that stamp's entries again. An entry stamped below
        ``since_hlc`` is not yielded, so one still in flight when the stream dropped is lost to the resumed
        stream: a lossless resume reads the gap with :meth:`scan_log` first and drops what it has handled.

        Raises :class:`ProtectedStreamError` for a stream under ``cn/``, ``wiki/`` or ``reason/``, before any
        entry is yielded.
        """
        params = {"stream": stream, "since": since_hlc}
        async with self._pool.stream_client() as c:
            async with aconnect_sse(c, "GET", "/gateway/overlay/log/subscribe", params=params) as es:
                await _raise_if_stream_refused(es.response, stream)
                async for event in es.aiter_sse():
                    import json as _json
                    data = _json.loads(event.data)
                    yield LogEntry(hlc=data["hlc"], value=base64.b64decode(data["value_b64"]))

    async def subscribe_log_group(
        self,
        stream: str,
        group:  str,
    ) -> AsyncIterator[LogEntry]:
        """Coordinated consumer-group subscription.

        At most one consumer at a time processes entries; offset is persisted
        in the mesh so work is not duplicated across concurrent consumers.
        Yields :class:`LogEntry` objects. **The iterator ends, without an error, when the consumer's lease does**: a renewal
        that did not come through in time, a lost claim, a node that shuts down. A worker that is to go on subscribes again::

            while True:
                async with contextlib.aclosing(agent.subscribe_log_group("events", "workers")) as entries:
                    while True:
                        try:
                            entry = await anext(entries)
                        except (StopAsyncIteration, httpx.TransportError):  # the end, or a connection that failed; a refusal goes out
                            break
                        process(entry)  # outside the try: its errors go out
                await asyncio.sleep(1)

        For up to 30 s after a renewal was cut off, nobody may hold the claim, and no entry is delivered. The position moves
        when the gateway hands an entry to the connection: one lost on the way here is not sent again, and neither is the one in
        hand when the handler raises. A client that vanishes without closing its connection holds the claim until the gateway's
        system gives the connection up, on Linux about 15 minutes by default.

        Raises :class:`ProtectedStreamError` for a stream under ``cn/``, ``wiki/`` or ``reason/``, before the
        group's claim is contended for.
        """
        params = {"stream": stream, "group": group}
        async with self._pool.stream_client() as c:
            async with aconnect_sse(c, "GET", "/gateway/overlay/log/group/subscribe", params=params) as es:
                await _raise_if_stream_refused(es.response, stream)
                async for event in es.aiter_sse():
                    import json as _json
                    data = _json.loads(event.data)
                    yield LogEntry(hlc=data["hlc"], value=base64.b64decode(data["value_b64"]))

    # ── Overlay: reliable delivery ──────────────────────────────────────────

    def emit_reliable(
        self,
        target:       str,
        kind:         str,
        payload:      bytes = b"",
        *,
        timeout_secs: float = 5,
        correlation:  Optional[str] = None,
        parent:       Optional[str] = None,
    ) -> str:
        """Send ``payload`` to ``target`` and wait for an explicit ACK.

        Returns ``"acknowledged"`` or ``"timeout"``; a target whose node refuses it is a :class:`CalleeRefusedError`.
        The receiver calls ``rpc_respond`` to acknowledge. ``timeout_secs`` is sent in whole seconds,
        a fraction rounded up, never below 1 (0.2.10; the route refused a fraction 422). ``correlation`` and
        ``parent`` ride in ``_meta`` (adopter-surface Y11), read only when an exposure rule selects this door.
        """
        secs = whole_seconds(timeout_secs)
        body = with_causal({
            "target":       target,
            "kind":         kind,
            "payload_b64":  base64.b64encode(payload).decode(),
            "timeout_secs": secs,
        }, correlation, parent)
        with self._pool.sync(timeout=secs + 5.0) as c:  # the server parks for timeout_secs
            resp = c.post("/gateway/overlay/emit_reliable", json=body)
            _raise_if_protected(resp)
            _raise_if_refused(resp, target)
            data = resp.raise_for_status().json()
        return data["ack"]

    # ── Cluster sharding ───────────────────────────────────────────────────

    def shard_for(self, ns: str, name: str, key: str) -> str:
        """Return the consistent-hash owner node-id for ``key`` among providers of ``ns/name``.

        Raises :class:`KeyError` when no providers match the filter.
        """
        with self._pool.sync() as c:
            r = c.get(f"/gateway/shard/{path_segment(ns)}/{path_segment(name)}", params={"key": key})
            if r.status_code == 404:
                raise KeyError(f"no providers for {ns}/{name}")
            r.raise_for_status()
            return r.json()["owner"]

    def emit_sharded(
        self,
        kind:      str,
        ns:        str,
        name:      str,
        key:       str,
        payload:   bytes = b"",
        *,
        correlation: Optional[str] = None,
        parent:      Optional[str] = None,
    ) -> str:
        """Emit ``kind`` signal to the consistent-hash owner for ``key``.

        Returns the owner node-id string.
        Raises :class:`KeyError` when no providers match the filter. ``correlation`` and ``parent`` ride in
        ``_meta`` (adopter-surface Y11), read only when an exposure rule selects this door.
        """
        body = with_causal({
            "kind":        kind,
            "ns":          ns,
            "name":        name,
            "shard_key":   key,
            "payload_b64": base64.b64encode(payload).decode(),
        }, correlation, parent)
        with self._pool.sync() as c:
            r = c.post("/gateway/shard/emit", json=body)
            _raise_if_protected(r)
            if r.status_code == 404:
                raise KeyError(f"no providers for {ns}/{name}")
            r.raise_for_status()
            return r.json()["owner"]

    # ── Health / introspection ──────────────────────────────────────────────

    @property
    def node_id(self) -> str:
        """This node's id (``"ip:port"``), read once from ``GET /health`` and cached — the TypeScript
        SDK's ``nodeId``. Use it to compare with :meth:`elect_leader`'s answer or to target this node."""
        cached = getattr(self, "_node_id", None)
        if cached is None:
            cached = str(self.health()["node_id"])
            self._node_id = cached
        return cached

    def health(self) -> dict[str, Any]:
        """Return the node's health response."""
        with self._pool.sync(timeout=5.0) as c:
            return c.get("/health").raise_for_status().json()

    def stats(self) -> dict[str, Any]:
        """Return the node's stats (store entries, dropped frames, etc.)."""
        with self._pool.sync(timeout=5.0) as c:
            return c.get("/stats").raise_for_status().json()


def audit_stands(record: Dict[str, Any]) -> bool:
    """Whether a record of :meth:`MyceliumAgent.audit` counts: its ``standing`` is ``attested``. ``unattested``, ``conflict`` and a
    record without a standing do not; ``record["standing"]["why"]`` says what is missing."""
    standing = record.get("standing")
    return isinstance(standing, dict) and standing.get("is") == "attested"
