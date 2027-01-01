"""
mycelium.tuple — HTTP gateway client for the Mycelium TupleSpace.

Wraps the ``/gateway/tuple/*`` endpoints exposed by a Rust node running the
``mycelium-tuple-space`` companion crate with the ``gateway`` feature.

The tuple space is the pull-based work distribution pattern: workers
``take()`` only when ready, so load balance emerges from worker readiness —
no coordinator predicts anything.

Note — lanes, not Linda matching: unlike classic Linda's associative
template retrieval, this space is lane-addressed. Every op names a *stage*
(a per-stage FIFO lane); payloads are opaque and never matched. An item's
pipeline position is the lane it sits in, and ``complete()`` moves it
atomically to the next lane. A worker's only "filter" is choosing which
lane to ``take()`` from — use ``depth()`` to pick the deepest.

Worker pattern for heavy AI flows::

    import asyncio
    from mycelium.tuple import TupleSpace

    async def main():
        ts = TupleSpace("127.0.0.1", 7946, ns="news-pipeline")
        while True:
            item_id, payload = await ts.take("stage-a", timeout_secs=60)
            try:
                result = run_llm(payload)                     # seconds of compute
                await ts.complete(item_id, "stage-b", result) # atomic: no crash window
            except Exception:
                pass  # inflight deadline re-queues automatically; no ack needed

    asyncio.run(main())
"""

from __future__ import annotations

import asyncio
import base64
from typing import Any, Optional

from ._causal import with_causal
from ._pool import ClientPool, PoolOwner, base_url, raise_for_refusal, whole_seconds


class TupleBackpressureError(Exception):
    """The primary is saturated (HTTP 503). Back off and retry."""

    def __init__(self, retry_after_ms: int = 500):
        self.retry_after_ms = retry_after_ms
        super().__init__(f"tuple-space backpressure; retry after {retry_after_ms} ms")


class TupleNotFoundError(Exception):
    """The item is not at that hop: it was completed or acked, here or by another worker that had it, or never existed."""


class TupleSpace(PoolOwner):
    """Async client for one tuple space namespace via a node's HTTP gateway."""

    def __init__(
        self,
        host: str,
        port: int,
        ns: str = "pipeline",
        *,
        token: Optional[str] = None,
        scheme: str = "http",
        ca_file: Optional[str] = None,
    ):
        self._base_url = base_url(host, port, scheme)
        self._ns = ns
        self._pool = ClientPool(self._base_url, token=token, ca_file=ca_file)

    # ── Producer API ─────────────────────────────────────────────────────────

    async def put(
        self,
        stage: str,
        payload: bytes,
        *,
        backpressure: str = "raise",          # "raise" | "block"
        backpressure_timeout_secs: float = 30.0,
    ) -> str:
        """Write an item to ``stage``. Returns the item's id,
        a string: ``{32 hexadecimal digits}.{hop}``.

        ``backpressure="raise"``: raises :class:`TupleBackpressureError`
        immediately when the primary is saturated.
        ``backpressure="block"``: retries with exponential backoff until
        ``backpressure_timeout_secs``, then raises.
        """
        deadline = asyncio.get_event_loop().time() + backpressure_timeout_secs
        delay = 0.1
        while True:
            try:
                return await self._put_once(stage, payload)
            except TupleBackpressureError:
                if backpressure != "block":
                    raise
                if asyncio.get_event_loop().time() + delay >= deadline:
                    raise
                await asyncio.sleep(delay)
                delay = min(delay * 2, 5.0)

    async def _put_once(self, stage: str, payload: bytes) -> str:
        async with self._pool.asy() as c:
            r = await c.post("/gateway/tuple/put", json={
                "ns": self._ns,
                "stage": stage,
                "payload_b64": base64.b64encode(payload).decode(),
            })
        if r.status_code == 503:
            retry_ms = int(float(r.headers.get("Retry-After", "1")) * 1000)
            raise TupleBackpressureError(retry_ms)
        raise_for_refusal(r)
        return str(r.json()["id"])

    # ── Worker API ───────────────────────────────────────────────────────────

    async def take(
        self, stage: str, timeout_secs: float = 30.0,
        *, correlation: Optional[str] = None, parent: Optional[str] = None,
    ) -> tuple[str, bytes]:
        """Blocking claim. Returns ``(item_id, payload)``.

        ``correlation`` and ``parent`` (adopter-surface Y11) ride in the body's ``_meta``: read only when an
        exposure rule on the node selects ``tuple.take``, onto the take door's decision record — and a take naming
        an unresolved effect as its parent is then held (403).

        Raises :class:`TimeoutError` when no item arrives in time. The HTTP
        request blocks server-side for up to ``timeout_secs``, in whole seconds: a
        fraction rounds **up** (``0.3`` parks for 1 s), and ``0`` is a poll that
        answers at once. Before 0.2.10 a fraction was truncated, so ``0 < t < 1``
        parked for zero seconds.
        """
        # Pooled with a per-borrow timeout: park decides, not the transport.
        # This is the worker hot loop — a fresh client per take() is exactly
        # the per-call-connection regression the pool exists to prevent.
        secs = whole_seconds(timeout_secs, floor=0)
        async with self._pool.asy(timeout=secs + 5.0) as c:
            r = await c.post("/gateway/tuple/take", json=with_causal({
                "ns": self._ns,
                "stage": stage,
                "timeout_secs": secs,
            }, correlation, parent))
        if r.status_code == 408:
            raise TimeoutError(f"no item on stage {stage!r} within {timeout_secs}s")
        raise_for_refusal(r)
        body = r.json()
        return str(body["id"]), base64.b64decode(body["payload_b64"])

    # ── Keyed-exact-match rendezvous (M13 — fan-in joins) ─────────────────────

    async def put_keyed(self, stage: str, key: str, payload: bytes) -> str:
        """Put ``payload`` on ``stage`` under correlation ``key`` (M13). Claimed
        only by a matching :meth:`take_by_key` — the two-stream rendezvous ("an
        invoice AND its matching purchase order"). Returns the item id."""
        async with self._pool.asy() as c:
            r = await c.post("/gateway/tuple/put", json={
                "ns": self._ns,
                "stage": stage,
                "key": key,
                "payload_b64": base64.b64encode(payload).decode(),
            })
        if r.status_code == 503:
            retry_ms = int(float(r.headers.get("Retry-After", "1")) * 1000)
            raise TupleBackpressureError(retry_ms)
        raise_for_refusal(r)
        return str(r.json()["id"])

    async def take_by_key(
        self, stage: str, key: str, timeout_secs: float = 30.0,
        *, correlation: Optional[str] = None, parent: Optional[str] = None,
    ) -> tuple[str, bytes]:
        """Blocking keyed claim (M13): claims the oldest item on ``stage`` whose
        correlation key is ``key``, or parks until one arrives. Returns
        ``(item_id, payload)``; raises :class:`TimeoutError` on timeout. ``timeout_secs``
        rounds up to whole seconds, as :meth:`take` does. ``correlation`` and ``parent`` ride in
        ``_meta``, as :meth:`take`'s do."""
        secs = whole_seconds(timeout_secs, floor=0)
        async with self._pool.asy(timeout=secs + 5.0) as c:
            r = await c.post("/gateway/tuple/take_by_key", json=with_causal({
                "ns": self._ns,
                "stage": stage,
                "key": key,
                "timeout_secs": secs,
            }, correlation, parent))
        if r.status_code == 408:
            raise TimeoutError(f"no item keyed {key!r} on stage {stage!r} within {timeout_secs}s")
        raise_for_refusal(r)
        body = r.json()
        return str(body["id"]), base64.b64decode(body["payload_b64"])

    async def complete(self, item_id: str, next_stage: str, payload: bytes) -> str:
        """Atomic pipeline advance: acks ``item_id`` AND puts ``next_stage``
        in one record of the log — no crash window between stages. PREFERRED over
        separate put + ack for every mid-pipeline transition. Returns the
        item's id there: the same item, one hop further.

        After a partition, or a primary that stalled, another worker may have
        completed the same item too. Of two such results one is dropped, though
        both callers were told that theirs is accepted; the node counts it as
        ``results_dropped`` in ``GET /gateway/tuple/overview``."""
        async with self._pool.asy() as c:
            r = await c.post("/gateway/tuple/complete", json={
                "ns": self._ns,
                "id": item_id,
                "next_stage": next_stage,
                "next_payload_b64": base64.b64encode(payload).decode(),
            })
        if r.status_code == 404:
            raise TupleNotFoundError(f"unknown item id {item_id}")
        raise_for_refusal(r)
        return str(r.json()["next_id"])

    async def ack(self, item_id: str) -> None:
        """Terminal ack: last stage of a pipeline or explicit abandonment."""
        async with self._pool.asy() as c:
            r = await c.post("/gateway/tuple/ack", json={
                "ns": self._ns,
                "id": item_id,
            })
        if r.status_code == 404:
            raise TupleNotFoundError(f"unknown item id {item_id}")
        raise_for_refusal(r)

    # ── Inspection ───────────────────────────────────────────────────────────

    async def depth(self, stage: Optional[str] = None) -> dict[str, dict[str, int]]:
        """Returns ``{stage: {depth, waiters, inflight}}`` for one or all stages."""
        params: dict[str, Any] = {"ns": self._ns}
        if stage is not None:
            params["stage"] = stage
        async with self._pool.asy() as c:
            r = await c.get("/gateway/tuple/depth", params=params)
        raise_for_refusal(r)
        return {
            s["stage"]: {
                "depth": s["depth"],
                "waiters": s["waiters"],
                "inflight": s["inflight"],
            }
            for s in r.json()["stages"]
        }
