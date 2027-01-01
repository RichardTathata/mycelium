"""
mycelium.blackboard — HTTP gateway client for the Mycelium Blackboard.

Wraps the ``/gateway/bb/*`` endpoints exposed by a Rust node running the
``mycelium-blackboard`` companion crate with the ``gateway`` feature.

The blackboard is shared working memory: agents ``post`` typed facts that any
agent can ``read`` (non-destructive, concurrent — Linda's ``rd``), and a finite
fact is consumed by exactly one agent via ``claim`` (competitive, destructive —
Linda's ``in``). Routing is by *content*: a claim names a **predicate** over
fact attributes, and which agent acts is decided by the fact, not by where it
was put.

Worker pattern::

    import asyncio
    from mycelium.blackboard import Blackboard

    async def main():
        bb = Blackboard("127.0.0.1", 7946, ns="microgrid")
        while True:
            claimed = await bb.claim(eq={"kind": "surplus", "feeder": "4"})
            if claimed is None:
                await asyncio.sleep(1)   # nothing to act on yet
                continue
            claim, attributes, payload = claimed
            try:
                act_on(payload)                 # consume the finite surplus
                await bb.ack(claim)           # terminal — consumed once
            except Exception:
                await bb.release(claim)       # give it back; another agent claims it

    asyncio.run(main())
"""

from __future__ import annotations

import base64
from typing import Optional

import httpx

from ._causal import with_causal
from ._pool import ClientPool, PoolOwner, base_url, raise_for_refusal


class BlackboardNotFoundError(Exception):
    """The fact is acked already, here or by another that claimed it, or the board does not know it. For a release: nobody has it claimed."""


class Blackboard(PoolOwner):
    """Async client for one board namespace via a node's HTTP gateway."""

    def __init__(
        self,
        host: str,
        port: int,
        ns: str = "board",
        *,
        token: Optional[str] = None,
        scheme: str = "http",
        ca_file: Optional[str] = None,
    ):
        self._base_url = base_url(host, port, scheme)
        self._ns = ns
        self._pool = ClientPool(self._base_url, token=token, ca_file=ca_file)

    async def post(self, attributes: dict[str, str], payload: bytes) -> str:
        """Post a fact (Linda ``out``) — non-destructive; readable + claimable cluster-wide.
        Returns the fact's id, a string of 32 hexadecimal digits."""
        async with self._pool.asy() as c:
            r = await c.post("/gateway/bb/post", json={
                "ns": self._ns,
                "attributes": attributes,
                "payload_b64": base64.b64encode(payload).decode(),
            })
        raise_for_refusal(r)
        return str(r.json()["id"])

    async def read(
        self, eq: Optional[dict[str, str]] = None, present: Optional[list[str]] = None
    ) -> list[tuple[str, dict[str, str], bytes]]:
        """Non-destructive read (Linda ``rd``): all facts matching the predicate
        (attribute equality ``eq`` + presence ``present``). Returns
        ``[(id, attributes, payload), …]``."""
        async with self._pool.asy() as c:
            r = await c.post("/gateway/bb/read", json={
                "ns": self._ns, "eq": eq or {}, "present": present or [],
            })
        raise_for_refusal(r)
        return [_decode_fact(f) for f in r.json()["facts"]]

    async def claim(
        self, eq: Optional[dict[str, str]] = None, present: Optional[list[str]] = None,
        *, correlation: Optional[str] = None, parent: Optional[str] = None,
    ) -> Optional[tuple[str, dict[str, str], bytes]]:
        """Competitive destructive claim (Linda ``in``): claim one fact matching the
        predicate, or ``None`` if none match. Returns ``(claim, attributes, payload)``: the
        claim, not the fact's id, is what :meth:`ack` and :meth:`release` take.
        ``correlation`` and ``parent`` (adopter-surface Y11) ride in ``_meta``, read only when an exposure rule
        on the node selects ``bb.claim``."""
        async with self._pool.asy() as c:
            r = await c.post("/gateway/bb/claim", json=with_causal({
                "ns": self._ns, "eq": eq or {}, "present": present or [],
            }, correlation, parent))
        raise_for_refusal(r)
        body = r.json()
        if not body.get("claimed"):
            return None
        _, attributes, payload = _decode_fact(body["fact"])
        return str(body["claim"]), attributes, payload

    async def ack(self, claim: str) -> None:
        """Terminal ack: the claimed fact was consumed. Also taken after the claim's time was up; if another claimer acked it first, this
        raises :class:`BlackboardNotFoundError`: both did the work, and the first ack counts."""
        async with self._pool.asy() as c:
            r = await c.post("/gateway/bb/ack", json={"ns": self._ns, "id": claim})
        if r.status_code == 404:
            raise BlackboardNotFoundError(f"the claim {claim} is over, or unknown")
        raise_for_refusal(r)

    async def release(self, claim: str) -> None:
        """Release a claim: the fact returns to claimable (the abort path)."""
        async with self._pool.asy() as c:
            r = await c.post("/gateway/bb/release", json={"ns": self._ns, "id": claim})
        if r.status_code == 404:
            raise BlackboardNotFoundError(f"the claim {claim} is over, or unknown")
        raise_for_refusal(r)

    async def depth(self) -> tuple[int, int]:
        """Live ``(available, inflight)`` counts for the board."""
        async with self._pool.asy() as c:
            r = await c.get("/gateway/bb/depth", params={"ns": self._ns})
        raise_for_refusal(r)
        body = r.json()
        return int(body["available"]), int(body["inflight"])


def _decode_fact(f: dict) -> tuple[str, dict[str, str], bytes]:
    return str(f["id"]), dict(f["attributes"]), base64.b64decode(f["payload_b64"])
