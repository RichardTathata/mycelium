"""Persistent, keep-alive-pooled httpx clients for the gateway bridge.

Why this exists: the bridge originally opened a fresh ``httpx.Client`` per call
(connect → request → close). Every close leaves a TIME_WAIT socket, and at
Group-scale write rates (~16k rapid KV calls) that exhausts macOS ephemeral
ports. A single persistent client with keep-alive pooling reuses one (or a few)
connections for the whole session.

Async caveat: an ``httpx.AsyncClient``'s connections are bound to the event
loop they were created on, and bridge users routinely run several separate
``asyncio.run(...)`` calls against one long-lived handle object. The pool is
therefore **loop-aware**: it keeps one ``AsyncClient`` per event loop and
lazily evicts clients whose loop has *closed* (the orphan is abandoned to GC —
its loop is dead, so its close coroutine can never run). Eviction checks the
loop, never mere "not the current loop": several threads may each be running a
live loop against one handle concurrently, and evicting a live sibling would
put every borrow back on a fresh client — the per-call regression this module
exists to prevent. All map access is under a ``threading.Lock`` for the same
reason (borrows themselves never hold it across I/O).

Long-lived SSE streams deliberately do NOT use the pool: a stream occupies a
connection for its lifetime, and streams are per-subscription singletons, not
the hot path — pooling them would only starve request/response traffic.
"""

from __future__ import annotations

import asyncio
import math
import os
import ssl
import threading
from contextlib import asynccontextmanager, contextmanager
from typing import Any, AsyncIterator, Iterator, Optional
from urllib.parse import quote

import httpx

from ._version import LOOK_SECS, USER_AGENT, Looks, api_of, verdict


class _Bound:
    """A borrowed client with an optional per-borrow timeout override.

    Forwards the request methods the bridge uses, injecting ``timeout=`` when
    the borrow carries one — so call sites that used to build a dedicated
    client with a custom timeout keep their exact semantics on the shared one.
    """

    __slots__ = ("_client", "_timeout")

    def __init__(self, client: Any, timeout: Optional[float | object]) -> None:
        self._client = client
        self._timeout = timeout

    def _kw(self, kwargs: dict[str, Any]) -> dict[str, Any]:
        if self._timeout is not _UNSET and "timeout" not in kwargs:
            kwargs["timeout"] = self._timeout
        return kwargs

    def get(self, *a: Any, **kw: Any):
        return self._client.get(*a, **self._kw(kw))

    def post(self, *a: Any, **kw: Any):
        return self._client.post(*a, **self._kw(kw))

    def put(self, *a: Any, **kw: Any):
        return self._client.put(*a, **self._kw(kw))

    def delete(self, *a: Any, **kw: Any):
        return self._client.delete(*a, **self._kw(kw))


_UNSET = object()

#: Environment variable consulted when a handle is constructed without ``token=``.
TOKEN_ENV = "MYCELIUM_GATEWAY_TOKEN"


def resolve_token(token: Optional[str]) -> Optional[str]:
    """Explicit ``token`` wins; then :data:`TOKEN_ENV`; empty strings mean *none*."""
    if token is not None:
        return token or None
    return os.environ.get(TOKEN_ENV) or None


def auth_headers(token: Optional[str]) -> dict[str, str]:
    """``{"Authorization": "Bearer …"}`` for a token, ``{}`` otherwise.

    A node with ``gateway_auth_token`` (or scoped tokens / OIDC) set answers every
    ``/gateway/*`` route — and the node-level ``/mcp``, ``/signals/{kind}``,
    ``/consensus/{slot}`` — with 401 unless this header is present. No token → no
    header: the open (loopback) gateway is unchanged.
    """
    return {"Authorization": f"Bearer {token}"} if token else {}

#: The URL schemes a handle accepts. ``https`` reaches a gateway serving TLS (``gateway_tls``,
#: v2.3.0, or a TLS-terminating proxy in front of it); ``http`` is the default, so an existing
#: loopback deployment is unchanged.
SCHEMES = ("http", "https")


def base_url(host: str, port: int, scheme: str = "http") -> str:
    """``"{scheme}://{host}:{port}"`` — the one place every handle builds its base URL.

    Raises :class:`ValueError` for a scheme other than ``http`` / ``https`` (case-insensitive;
    ``None`` or a non-string is the same error, never an ``AttributeError``). An IPv6 literal host
    (one containing ``:``) is bracketed — ``"::1"`` → ``http://[::1]:port`` — unless the caller
    already bracketed it; httpx rejects the unbracketed form. Before 0.2.9 every handle hard-coded
    ``http://``, so a gateway serving HTTPS was unreachable from this SDK and the bearer travelled
    in cleartext off loopback.
    """
    if not isinstance(scheme, str) or scheme.lower() not in SCHEMES:
        raise ValueError(f"scheme must be one of {SCHEMES}, not {scheme!r}")
    return f"{scheme.lower()}://{bracket_host(host)}:{port}"


def path_segment(value: object) -> str:
    """``value`` percent-encoded as **one** URL path segment (0.2.10).

    Every caller- or row-supplied value that becomes a path segment — a signal kind, a prompt's
    ``ns``/``name``, a run id, a blob id, a federation domain, a handle id — goes through here, so a
    ``/`` cannot add a segment and a ``?`` or ``#`` cannot start a query or fragment. The gateway
    percent-decodes the segment back. Before 0.2.10 these were interpolated raw; ``mycelium-ts`` and
    the checkpointer's own key segments already encoded.

    Raises :class:`ValueError` ("cannot travel as a URL path segment") before any request for a value
    that cannot be one segment: ``.`` or ``..``, which a URL parser resolves as a dot segment — encoded
    too (the WHATWG URL standard reads ``%2e%2e`` as ``..``, so a proxy or ``mycelium-ts`` would); the
    empty string, which reaches a different route (its 404 would read as *not found*); and a string
    with a lone surrogate, which has no UTF-8 encoding. No gateway route takes one as a name.
    """
    text = str(value)
    if text in ("", ".", ".."):
        raise ValueError(f"{text!r} cannot travel as a URL path segment: it would reach a different route")
    try:
        return quote(text, safe="")
    except UnicodeEncodeError:
        raise ValueError(f"{text!r} cannot travel as a URL path segment: it has no UTF-8 encoding") from None


#: The largest value the gateway's ``u64`` seconds fields can read.
U64_MAX = 2**64 - 1


def whole_seconds(secs: float, *, floor: int = 1, name: str = "timeout_secs") -> int:
    """A duration the gateway reads as ``u64`` seconds: a fraction rounds **up**, never below ``floor``
    (0.2.10; ``mycelium-ts``'s ``wholeSeconds``).

    ``rpc/call`` and ``scatter`` read ``as_u64()`` and silently replaced a fraction with their default
    (30 s, 10 s) while this client waited ``t + 5``; ``emit_reliable``, ``wiki/ingest`` and the lock's
    ``ttl_secs`` refused it 422; a fractional ``lease_secs`` left an advertisement unleased. The tuple
    ``take`` routes pass ``floor=0`` — there ``0`` is the documented poll.

    Raises :class:`ValueError` naming ``name`` for a value the gateway cannot read — negative, ``nan``,
    infinite, or past ``u64`` — rather than mapping it to a default or a different duration.
    """
    if isinstance(secs, bool) or not isinstance(secs, (int, float)):
        raise ValueError(f"{name} must be a number of seconds, not {secs!r}")
    if secs != secs or secs in (float("inf"), float("-inf")) or secs < 0:
        raise ValueError(f"{name} must be a finite, non-negative number of seconds, not {secs!r}")
    whole = max(floor, math.ceil(secs))
    if whole > U64_MAX:
        raise ValueError(f"{name} {secs!r} is past the gateway's limit of {U64_MAX} seconds")
    return whole


def raise_for_refusal(resp: httpx.Response) -> None:
    """``raise_for_status``, with the reason the node gave (a payload's limit, for one) in the message."""
    try:
        resp.raise_for_status()
    except httpx.HTTPStatusError as e:
        reason: Any = resp.text
        try:
            body = resp.json()
            if isinstance(body, dict) and isinstance(body.get("error"), str):
                reason = body["error"]
        except ValueError:
            pass  # not JSON: shown as it is
        if not reason:
            raise
        raise httpx.HTTPStatusError(f"{e}\n{reason[:500]}", request=e.request, response=e.response) from None


def bracket_host(host: str) -> str:
    """An IPv6 literal in brackets (``::1`` → ``[::1]``); anything else unchanged."""
    if ":" in host and not host.startswith("["):
        return f"[{host}]"
    return host


def ssl_verify(ca_file: Optional[str]) -> "ssl.SSLContext | bool":
    """What to hand httpx as ``verify=``: ``True`` (the system trust store) or, for a private
    fleet CA (``mycelium-tls/ca-cert.pem`` in the node-cert mode of ``gateway_tls``), a default
    context that trusts ``ca_file``. Verification — certificate chain **and** hostname — is on in
    both; there is no option to turn it off. A missing file is refused here, at construction;
    an **empty** ``ca_file`` means *none* (the system store), stated here because
    ``ssl.create_default_context(cafile="")`` would load nothing and say nothing.
    """
    if not ca_file:
        return True
    return ssl.create_default_context(cafile=ca_file)


#: The SDK-wide default request timeout for pooled clients (seconds). The one
#: place to tune it — every handle that doesn't take a user-facing ``timeout``
#: parameter (Wiki/TupleSpace/Blackboard) constructs its pool with this.
DEFAULT_TIMEOUT = 15.0

#: No connection cap. httpx's default (100 total / 20 keep-alive) is sized for
#: request/response traffic; this bridge also carries long-polls (``take()``
#: parks a connection server-side for up to ``timeout_secs``), and a worker
#: fleet with >100 tasks parked on one handle must not have its 101st take
#: queued behind the pool — the per-call clients this pool replaced never
#: capped concurrency, so neither does this. Concurrency stays bounded by the
#: caller's own tasks; idle connections still expire (default 5 s).
_LIMITS = httpx.Limits(max_connections=None, max_keepalive_connections=None)


def _json_or_none(resp: httpx.Response) -> Any:
    try:
        return resp.json()
    except ValueError:
        return None


def _version_in(resp: httpx.Response) -> Any:
    """The version a guarantee report names, or ``None`` where this token may not read it."""
    body = _json_or_none(resp) if resp.status_code == 200 else None
    return body.get("version") if isinstance(body, dict) else None


#: The nodes asked which API they speak, for every handle of this process.
LOOKS = Looks()


class _Client(httpx.Client):
    """A client that notices a node it no longer reaches: what stands there next is asked again which API it speaks."""

    #: The address as the handle names it.
    address = ""

    def send(self, request: httpx.Request, **kw: Any) -> httpx.Response:
        try:
            return super().send(request, **kw)
        except httpx.TransportError:
            LOOKS.lost(self.address)
            raise


class _AsyncClient(httpx.AsyncClient):
    """:class:`_Client`, for an event loop."""

    address = ""

    async def send(self, request: httpx.Request, **kw: Any) -> httpx.Response:
        try:
            return await super().send(request, **kw)
        except httpx.TransportError:
            LOOKS.lost(self.address)
            raise


class ClientPool:
    """Lazily-created persistent httpx clients (one sync; one async per loop)."""

    def __init__(
        self,
        base_url: str,
        timeout: float = DEFAULT_TIMEOUT,
        *,
        token: Optional[str] = None,
        ca_file: Optional[str] = None,
    ) -> None:
        self._base_url = base_url
        self._timeout = timeout
        #: Headers every pooled request carries (the gateway bearer, if any). Handles
        #: that open dedicated clients (SSE streams) pass this to them too.
        self.headers: dict[str, str] = {"User-Agent": USER_AGENT, **auth_headers(resolve_token(token))}
        #: The ``verify=`` every client built here is given (and the dedicated SSE clients): the
        #: system trust store, or a context pinned to ``ca_file``. Never ``False``.
        self.verify: ssl.SSLContext | bool = ssl_verify(ca_file)
        self._lock = threading.Lock()
        self._sync_client: Optional[httpx.Client] = None
        # id(loop) -> (loop, AsyncClient). Loop-aware (see module doc); at most
        # one entry per thread running a loop (usually exactly one overall).
        # Storing the loop object both enables the is_closed() liveness check
        # and pins the id — a dead loop can't be GC'd and its id reused for a
        # different loop while its entry is still in the map.
        self._async_clients: dict[int, tuple[asyncio.AbstractEventLoop, httpx.AsyncClient]] = {}

    # ── borrows (context managers so call sites keep their `with … as c` shape) ──

    @contextmanager
    def sync(self, timeout: float | None | object = _UNSET) -> Iterator[_Bound]:
        with self._lock:
            if self._sync_client is None or self._sync_client.is_closed:
                self._sync_client = _Client(
                    base_url=self._base_url, timeout=self._timeout, limits=_LIMITS,
                    headers=self.headers, verify=self.verify, event_hooks={"request": [self._before]},
                )
                self._sync_client.address = self._base_url
            client = self._sync_client
        yield _Bound(client, timeout)

    @asynccontextmanager
    async def asy(self, timeout: float | None | object = _UNSET) -> AsyncIterator[_Bound]:
        loop = asyncio.get_running_loop()
        key = id(loop)
        with self._lock:  # never held across I/O — map lookup/insert only
            entry = self._async_clients.get(key)
            client = entry[1] if entry is not None else None
            if client is None or client.is_closed:
                # Drop clients whose loops have CLOSED (their sockets are dead).
                # A sibling entry whose loop is still live belongs to another
                # thread mid-flight — leave it alone.
                for k, (l, _c) in list(self._async_clients.items()):
                    if k != key and l.is_closed():
                        self._async_clients.pop(k, None)
                client = _AsyncClient(
                    base_url=self._base_url, timeout=self._timeout, limits=_LIMITS,
                    headers=self.headers, verify=self.verify, event_hooks={"request": [self._alook]},
                )
                client.address = self._base_url
                self._async_clients[key] = (loop, client)
        yield _Bound(client, timeout)

    def stream_client(self) -> httpx.AsyncClient:
        """A client of its own for one stream: the pool's headers, trust and look at the node, and no timeout."""
        client = _AsyncClient(
            base_url=self._base_url, timeout=None, headers=self.headers, verify=self.verify,
            event_hooks={"request": [self._alook]},
        )
        client.address = self._base_url
        return client

    # ── the look at the node before the first call ───────────────────────────
    #
    # Each look is a client of its own, so no hook runs in a hook. One look for an address (`Looks`): a node's answer stays, and so does
    # an answer that is no node's, and silence. A connection that fails is not an answer.

    # `/health` itself is never refused: it is what shows an operator the node that is.

    def _before(self, request: httpx.Request) -> None:
        if request.url.path != "/health":
            self.look()

    def look(self) -> None:
        """Ask the node which API it speaks, once; raises :class:`IncompatibleNodeError` for another one than this SDK's."""
        if not LOOKS.due(self._base_url):
            return
        with httpx.Client(base_url=self._base_url, timeout=LOOK_SECS, headers=self.headers, verify=self.verify) as c:
            try:
                r = c.get("/health")
                api, version = api_of(r.status_code, _json_or_none(r)), None
                if api == 0:
                    version = _version_in(c.get("/gateway/guarantees"))
            except httpx.TimeoutException:
                api, version = None, None
            except httpx.HTTPError:
                return LOOKS.lost(self._base_url)
        self._decide(api, version)

    async def _alook(self, request: httpx.Request) -> None:
        if request.url.path == "/health" or not LOOKS.due(self._base_url):
            return
        async with httpx.AsyncClient(base_url=self._base_url, timeout=LOOK_SECS, headers=self.headers, verify=self.verify) as c:
            try:
                r = await c.get("/health")
                api, version = api_of(r.status_code, _json_or_none(r)), None
                if api == 0:
                    version = _version_in(await c.get("/gateway/guarantees"))
            except httpx.TimeoutException:
                api, version = None, None
            except httpx.HTTPError:
                return LOOKS.lost(self._base_url)
        self._decide(api, version)

    def _decide(self, api: Optional[int], version: Any) -> None:
        refusal = verdict(self._base_url, api, version) if api is not None else None
        if refusal is not None:
            raise refusal
        LOOKS.taken(self._base_url)

    # ── lifecycle ────────────────────────────────────────────────────────────

    def close(self) -> None:
        """Close the sync client (async clients belong to their loops)."""
        with self._lock:
            client, self._sync_client = self._sync_client, None
        if client is not None:
            client.close()

    async def aclose(self) -> None:
        """Close this loop's async client and the sync client."""
        key = id(asyncio.get_running_loop())
        with self._lock:
            entry = self._async_clients.pop(key, None)
        if entry is not None:
            await entry[1].aclose()
        self.close()


class PoolOwner:
    """Mixin for gateway handles that own a :class:`ClientPool` — the one
    definition of the shared ``aclose()`` surface."""

    _pool: ClientPool

    async def aclose(self) -> None:
        """Close the pooled HTTP client (optional; sockets are reclaimed on exit)."""
        await self._pool.aclose()
