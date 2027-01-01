"""Whether this package and a node speak the same HTTP API, read once for an address before the first call.

The Python SDK's rule (``mycelium._version`` and ``mycelium._pool``), mirrored: this package depends on httpx only.
"""

from __future__ import annotations

import ssl
import threading
import time
from typing import Any

import httpx

#: This package's version, as ``pyproject.toml`` has it.
VERSION = "1.0.0"

#: The generation of the HTTP API this package speaks: what ``GET /health`` of a node answers as ``api``.
API = 3

#: What every request says it is. For a reader of logs: no decision at a node rests on it.
USER_AGENT = f"langgraph-checkpoint-mycelium/{VERSION}"

#: How long the look at ``/health`` may take, and how long none is made after a connection that failed, in seconds.
LOOK_SECS = 5.0
AGAIN_SECS = 5.0


class IncompatibleNodeError(RuntimeError):
    """The node speaks another generation of the HTTP API than this package. **Nothing was sent** but the question.

    ``node_version`` is what the node said: its version (``"2.46.0"``), its API's generation (``"API 4"``), or ``None`` where it named
    neither, which a node before 3.0 does to a token without ``fleet:read``.
    """

    def __init__(self, base_url: str, node_version: str | None) -> None:
        self.node_version = node_version
        says = f"says {node_version}" if node_version else "is older than 3.0 (it does not say which version it is)"
        super().__init__(
            f"langgraph-checkpoint-mycelium {VERSION} speaks to nodes of API {API} (Mycelium {API}.x), and the node at {base_url} {says}: "
            "nothing was sent. Upgrade the older of the two"
        )


class Looks:
    """Which addresses were asked, in this process. A refusal is not kept, so an upgraded node is asked again. After a connection that
    failed the address is asked again, at most once every :data:`AGAIN_SECS`: another node may stand there."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._next: dict[str, float] = {}
        #: For this package's tests: ask nothing.
        self.off = False

    def due(self, base_url: str) -> bool:
        with self._lock:
            return not self.off and time.monotonic() >= self._next.get(base_url, 0.0)

    def taken(self, base_url: str) -> None:
        with self._lock:
            self._next[base_url] = float("inf")

    def lost(self, base_url: str) -> None:
        with self._lock:
            self._next[base_url] = time.monotonic() + AGAIN_SECS

    def forget(self) -> None:
        with self._lock:
            self._next.clear()


LOOKS = Looks()


def _json(resp: httpx.Response) -> Any:
    try:
        return resp.json() if resp.status_code == 200 else None
    except ValueError:
        return None


def _api_of(body: Any) -> int | None:
    """The generation ``/health`` names, ``0`` for a Mycelium node that names none, ``None`` where the answer is not a node's."""
    if not isinstance(body, dict) or not isinstance(body.get("node_id"), str):
        return None
    api = body.get("api")
    return api if isinstance(api, int) and not isinstance(api, bool) else 0


def _decide(base_url: str, api: int | None, report: Any) -> None:
    if api is not None and api != API:
        version = report.get("version") if isinstance(report, dict) else None
        named = version if isinstance(version, str) and version else None
        if api or named is None or named.split(".")[0] != str(API):
            raise IncompatibleNodeError(base_url, f"API {api}" if api else named)
    LOOKS.taken(base_url)


class Client(httpx.Client):
    """The saver's client: it asks the node first, and notices one it no longer reaches."""

    def __init__(self, base_url: str, *, headers: dict[str, str], verify: ssl.SSLContext | bool, timeout: float) -> None:
        super().__init__(base_url=base_url, headers={"User-Agent": USER_AGENT, **headers}, verify=verify, timeout=timeout)
        self._at = base_url
        self._ask = dict(base_url=base_url, headers=self.headers, verify=verify, timeout=LOOK_SECS)

    def _look(self) -> None:
        if not LOOKS.due(self._at):
            return
        api, report = None, None
        try:
            with httpx.Client(**self._ask) as c:
                api = _api_of(_json(c.get("/health")))
                report = _json(c.get("/gateway/guarantees")) if api == 0 else None
        except httpx.TimeoutException:
            api = None
        except httpx.HTTPError:
            return LOOKS.lost(self._at)
        _decide(self._at, api, report)

    def send(self, request: httpx.Request, **kw: Any) -> httpx.Response:
        self._look()
        try:
            return super().send(request, **kw)
        except httpx.TransportError:
            LOOKS.lost(self._at)
            raise


class AsyncClient(httpx.AsyncClient):
    """:class:`Client`, for an event loop."""

    def __init__(self, base_url: str, *, headers: dict[str, str], verify: ssl.SSLContext | bool, timeout: float) -> None:
        super().__init__(base_url=base_url, headers={"User-Agent": USER_AGENT, **headers}, verify=verify, timeout=timeout)
        self._at = base_url
        self._ask = dict(base_url=base_url, headers=self.headers, verify=verify, timeout=LOOK_SECS)

    async def _look(self) -> None:
        if not LOOKS.due(self._at):
            return
        api, report = None, None
        try:
            async with httpx.AsyncClient(**self._ask) as c:
                api = _api_of(_json(await c.get("/health")))
                report = _json(await c.get("/gateway/guarantees")) if api == 0 else None
        except httpx.TimeoutException:
            api = None
        except httpx.HTTPError:
            return LOOKS.lost(self._at)
        _decide(self._at, api, report)

    async def send(self, request: httpx.Request, **kw: Any) -> httpx.Response:
        await self._look()
        try:
            return await super().send(request, **kw)
        except httpx.TransportError:
            LOOKS.lost(self._at)
            raise
