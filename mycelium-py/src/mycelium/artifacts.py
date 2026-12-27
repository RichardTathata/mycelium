"""
mycelium.artifacts — the artifact catalogue's gateway door (plan A3).

``POST /gateway/artifacts/publish`` takes one **already-signed** catalogue line — the hex a
``mycelium-artifact publish`` step wrote to the library's manifest (or one line of
``mycelium-artifact list``'s source, the manifest file) — verifies its provenance against the
node's trusted publishers, and writes it into the gossiped ``installable/`` catalogue. The
publisher's key never reaches a gateway, and the bytes never ride the request: they live at the
library the librarians mirror. Scope family: ``artifact:publish``.

Refusals are by name (``ArtifactError.kind``, the gateway's own string, spaced or snake_case as it
sends it): ``unsigned entry``, ``untrusted publisher``, ``provenance does not verify``, ``no trusted
publishers configured``, ``shadow_name`` and ``shadow_namespace`` (a name or a namespace ending ``.shadow``, the shadow
lane's), ``line_expired`` (by the node's clock: its publisher publishes it again), ``reserved_namespace`` (the line provides a capability in a substrate
namespace or names a plumbing mark, which no publisher may provide; checked ahead of the binding,
deprecations §235 and §243), ``namespace_not_bound`` (the verified signer is bound on this node, in
``[hosts].publisher_namespaces``, to other namespaces, or bound nowhere; the node's provisioner would
refuse the line too, §240 and §243), ``insufficient scope`` (from the auth layer; ``detail`` carries
``required_scope``) (all 403),
``librarian-managed signer`` (409 — a librarian's manifest is the truth for its key and would
tombstone the line), ``superseded`` (409 — a newer value already holds the line's key; read it
before publishing again, since a retry would overwrite it), ``store_full`` (507 — the node's store
is at its live-entry cap, ``max_store_entries``; nothing was applied), ``not written`` (503 — the KV
write was refused before anything was applied), ``malformed entry`` (400). The two 409s are told apart by ``kind``, never by the status.
``authentication required`` (401) comes from the auth layer. A body the route cannot read arrives as
``http-<status>``, with no name from the gateway: a body over the route's limit (axum's default, 2 MB;
``entry_hex`` is hex, so twice the line's size) is refused before the route runs, ``http-413``.

The name a line gets depends on the node's version. ``reserved_namespace`` and the bound-nowhere
``namespace_not_bound`` are answered from 2.45.0 (§243). A 2.44.0 node writes a line from a key
bound nowhere (it only counts it), writes a line naming a plumbing mark inside the signer's own
bound namespace, and answers ``namespace_not_bound`` for a reserved line whose signer is bound
elsewhere (a librarian's own key: 409 ``librarian-managed signer`` in 2.44.0); its provisioner never
installs a reserved line either way (§235).

A ``200``'s receipt carries the line (``key``, ``artifact``, ``signer``, ``kind``, ``provides``)
and the write's local rungs: ``operation_id``, ``application`` (``applied`` or
``already_current``), ``local_durability`` (``on_disk``, ``buffered``, ``not_configured``,
``failed``, with ``local_durability_error``, ``unknown``, with ``local_durability_detail``) and ``queued_for_gossip``.

Example::

    from mycelium import MyceliumAgent

    with MyceliumAgent("127.0.0.1", 7946, token="...") as agent:
        line = open("library/manifest").read().splitlines()[-1]   # the line CI just published
        receipt = agent.artifacts().publish(line)
        print(receipt["key"], receipt["signer"])
"""

from __future__ import annotations

from typing import Any, Optional

import httpx

from ._pool import ClientPool, PoolOwner, base_url


class ArtifactError(Exception):
    """A refusal from ``/gateway/artifacts/publish``, with the gateway's own name for it."""

    def __init__(self, kind: str, detail: str, *, status: int, body: dict) -> None:
        super().__init__(f"{kind}: {detail}")
        self.kind = kind
        self.detail = detail
        self.status = status
        self.body = body


def _raise(resp: httpx.Response) -> None:
    try:
        body = resp.json()
    except ValueError:
        body = {}
    if not isinstance(body, dict):
        body = {}
    kind = str(body.get("error", f"http-{resp.status_code}"))
    detail = str(body.get("detail", body.get("required_scope", resp.text)))
    raise ArtifactError(kind, detail, status=resp.status_code, body=body)


class Artifacts(PoolOwner):
    """The artifact catalogue verbs on one node's gateway. Get one from
    :meth:`mycelium.MyceliumAgent.artifacts` or construct it against a host and port."""

    def __init__(
        self,
        host: str = "127.0.0.1",
        port: int = 7946,
        *,
        token: Optional[str] = None,
        scheme: str = "http",
        ca_file: Optional[str] = None,
        _pool: Optional[ClientPool] = None,
    ) -> None:
        self._pool = (
            _pool if _pool is not None
            else ClientPool(base_url(host, port, scheme), token=token, ca_file=ca_file)
        )

    def publish(self, entry_hex: str, *, timeout: Optional[float] = None) -> dict[str, Any]:
        """Publish one signed catalogue line. Returns the gateway's receipt
        (``key``, ``artifact``, ``signer``, ``kind``, ``provides``, and the write's ``operation_id``,
        ``application``, ``local_durability``, ``queued_for_gossip``); raises :class:`ArtifactError`
        with the refusal's name otherwise."""
        with self._pool.sync(timeout) as c:
            r = c.post("/gateway/artifacts/publish", json={"entry_hex": entry_hex.strip()})
        if r.status_code != 200:
            _raise(r)
        return r.json()

    async def apublish(self, entry_hex: str, *, timeout: Optional[float] = None) -> dict[str, Any]:
        """Async :meth:`publish`."""
        async with self._pool.asy(timeout) as c:
            r = await c.post("/gateway/artifacts/publish", json={"entry_hex": entry_hex.strip()})
        if r.status_code != 200:
            _raise(r)
        return r.json()
