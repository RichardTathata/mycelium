"""Whether this SDK and a node speak the same HTTP API, read once before a handle's first call."""

from __future__ import annotations

import threading
import time
from typing import Any, Optional

#: This package's version, as ``pyproject.toml`` has it.
VERSION = "1.0.0"

#: The generation of the HTTP API this SDK speaks: what ``GET /health`` of a node answers as ``api``.
API = 3

#: What every request says it is. For a reader of logs: no decision at a node rests on it.
USER_AGENT = f"mycelium-py/{VERSION}"

#: How long the look at ``/health`` may take, in seconds.
LOOK_SECS = 5.0

#: After a connection that failed, how long no look is made, in seconds.
AGAIN_SECS = 5.0


class Looks:
    """Which addresses were asked, in this process. One look serves every handle on an address.

    A refusal is not kept, so an upgraded node is asked again. After a connection that failed the address is asked again, at most once
    every :data:`AGAIN_SECS`: another node may stand there.
    """

    def __init__(self) -> None:
        self._lock = threading.Lock()
        #: Address -> when it is asked again; ``inf`` for one that answered.
        self._next: dict[str, float] = {}
        #: For this package's tests: ask nothing.
        self.off = False

    def due(self, base_url: str) -> bool:
        """Whether the node at ``base_url`` is to be asked before this call."""
        with self._lock:
            return not self.off and time.monotonic() >= self._next.get(base_url.rstrip("/"), 0.0)

    def taken(self, base_url: str) -> None:
        """It answered, or kept silent: not asked again."""
        with self._lock:
            self._next[base_url.rstrip("/")] = float("inf")

    def lost(self, base_url: str) -> None:
        """A connection to it failed."""
        with self._lock:
            self._next[base_url.rstrip("/")] = time.monotonic() + AGAIN_SECS

    def forget(self) -> None:
        """For this package's tests."""
        with self._lock:
            self._next.clear()


class IncompatibleNodeError(RuntimeError):
    """The node speaks another generation of the HTTP API than this SDK. **Nothing was sent** but the question.

    ``node_version`` is what the node said: its version (``"2.46.0"``), its API's generation (``"API 4"``), or ``None`` where it named
    neither, which a node before 3.0 does to a token without ``fleet:read``.
    """

    def __init__(self, base_url: str, node_version: Optional[str]) -> None:
        self.sdk_version = VERSION
        self.node_version = node_version
        says = f"says {node_version}" if node_version else "is older than 3.0 (it does not say which version it is)"
        super().__init__(
            f"mycelium-py {VERSION} speaks to nodes of API {API} (Mycelium {API}.x), and the node at {base_url} {says}: "
            "nothing was sent. Upgrade the older of the two"
        )


def api_of(status: int, body: Any) -> Optional[int]:
    """What ``GET /health`` says of the API: its generation, ``0`` for a Mycelium node that names none, ``None`` where the answer
    is not a node's (a proxy's page, a route that is closed): unknown, and no mismatch."""
    if status != 200 or not isinstance(body, dict) or not isinstance(body.get("node_id"), str):
        return None
    api = body.get("api")
    return api if isinstance(api, int) and not isinstance(api, bool) else 0


def verdict(base_url: str, api: int, version: Any) -> Optional[IncompatibleNodeError]:
    """The refusal for a node that answers ``api`` at ``/health`` and, where that is ``0``, ``version`` at ``/gateway/guarantees``."""
    if api == API:
        return None
    if api:
        return IncompatibleNodeError(base_url, f"API {api}")
    named = version if isinstance(version, str) and version else None
    if named is not None and named.split(".")[0] == str(API):
        return None
    return IncompatibleNodeError(base_url, named)
