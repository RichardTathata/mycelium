"""
mycelium.prompt_skill — HTTP gateway client for LLM Prompt Skills.

Wraps the ``/gateway/prompts/*`` and ``/gateway/llm/*`` endpoints exposed
by a Rust Mycelium node compiled with ``--features llm``.

Example::

    import asyncio
    from mycelium.prompt_skill import PromptSkillClient, PromptTemplate

    async def main():
        client = PromptSkillClient("127.0.0.1", 7946)

        # Update a template already registered by a Rust node
        await client.update_prompt("ai", "chat", PromptTemplate(
            system="You are a helpful assistant.",
            user_template="{{input}}",
            max_tokens=512,
            temperature=0.7,
        ))

        # Call a skill
        result = await client.call("ai", "chat", "Hello!")
        print(result["output"])

        # List all visible skills
        for entry in await client.list():
            print(entry["ns"], entry["name"])

    asyncio.run(main())
"""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any, Optional

from ._pool import ClientPool, base_url, path_segment


@dataclass
class PromptTemplate:
    """Mirror of the Rust ``PromptTemplate`` struct stored in cluster KV."""

    system: str
    user_template: str
    max_tokens: int = 512
    temperature: float = 0.7
    metadata: dict[str, Any] = field(default_factory=dict)

    def to_dict(self) -> dict[str, Any]:
        return {
            "system": self.system,
            "user_template": self.user_template,
            "max_tokens": self.max_tokens,
            "temperature": self.temperature,
            "metadata": self.metadata,
        }

    @classmethod
    def from_dict(cls, d: dict[str, Any]) -> "PromptTemplate":
        return cls(
            system=d.get("system", ""),
            user_template=d.get("user_template", ""),
            max_tokens=int(d.get("max_tokens", 512)),
            temperature=float(d.get("temperature", 0.7)),
            metadata=d.get("metadata", {}),
        )


class PromptSkillClient:
    """
    HTTP client for the Mycelium Prompt Skills gateway.

    Talks to ``/gateway/prompts/*`` and ``/gateway/llm/*`` on the Rust node.
    Requires the node to be compiled with ``--features llm``.

    :param host: Hostname or IP of the Mycelium HTTP gateway.
    :param port: HTTP port (default 8080).
    :param timeout: Default request timeout in seconds.
    :param token: Gateway bearer; defaults to ``MYCELIUM_GATEWAY_TOKEN`` when unset.
    :param scheme: ``"http"`` (default) or ``"https"`` for a gateway serving TLS.
    :param ca_file: PEM bundle of a private fleet CA to trust (verification stays on).
    """

    def __init__(
        self,
        host: str,
        port: int = 8080,
        timeout: float = 30.0,
        *,
        token: Optional[str] = None,
        scheme: str = "http",
        ca_file: Optional[str] = None,
    ) -> None:
        self._base = base_url(host, port, scheme)
        self._timeout = timeout
        # Pooled, loop-aware (see _pool.py): the previous eager AsyncClient was
        # bound to whichever loop first used it, breaking a handle reused
        # across separate asyncio.run() calls. `token` → gateway bearer.
        self._pool = ClientPool(self._base, timeout, token=token, ca_file=ca_file)

    # ── Template management ────────────────────────────────────────────────────

    async def list(self) -> list[dict[str, Any]]:
        """
        List all prompt templates visible in the local KV snapshot.

        Returns a list of dicts with keys ``ns``, ``name``, ``max_tokens``,
        ``temperature``, ``metadata``.
        """
        async with self._pool.asy() as c:
            resp = await c.get("/gateway/prompts")
        resp.raise_for_status()
        result = resp.json()
        return result if isinstance(result, list) else []

    async def get(self, ns: str, name: str) -> Optional[PromptTemplate]:
        """
        Retrieve a specific prompt template from the local KV snapshot.

        Returns ``None`` if the key does not exist.
        """
        async with self._pool.asy() as c:
            resp = await c.get(f"/gateway/prompts/{path_segment(ns)}/{path_segment(name)}")
        if resp.status_code == 404:
            return None
        resp.raise_for_status()
        return PromptTemplate.from_dict(resp.json())

    async def update_prompt(self, ns: str, name: str, template: PromptTemplate) -> None:
        """
        Write (or overwrite) a prompt template in the cluster KV.

        The change propagates to all nodes via gossip. Serving nodes read the
        template fresh from KV on every invocation, so the update takes effect
        immediately without restarting any skill handler.
        """
        async with self._pool.asy() as c:
            resp = await c.put(
                f"/gateway/prompts/{path_segment(ns)}/{path_segment(name)}",
                json=template.to_dict(),
            )
        resp.raise_for_status()

    async def delete_prompt(self, ns: str, name: str) -> None:
        """
        Tombstone a prompt template in the cluster KV.

        This does not withdraw the skill: a node serving it keeps advertising it
        while its ``PromptSkillHandle`` lives (re-asserted every 30 s), and a call
        routed there is answered ``template_not_found`` — nothing reaches the
        model. To withdraw it, drop every serving ``PromptSkillHandle`` (the drop
        tombstones the advertisement); a serving node that died is dropped by
        readers 90 s after its last refresh.
        """
        async with self._pool.asy() as c:
            resp = await c.delete(f"/gateway/prompts/{path_segment(ns)}/{path_segment(name)}")
        resp.raise_for_status()

    # ── Skill invocation ───────────────────────────────────────────────────────

    async def call(
        self,
        ns: str,
        name: str,
        input: str,
        context: Optional[dict[str, str]] = None,
        timeout_ms: int = 30_000,
        *,
        correlation: Optional[str] = None,
        parent: Optional[str] = None,
    ) -> dict[str, Any]:
        """
        Invoke a prompt skill via the gateway.

        Resolves a provider for capability ``(ns, name)`` on the Rust node, sends
        an ``llm.invoke`` RPC, and returns the result dict::

            {"output": "...", "provider": "ip:port"}

        On error raises :class:`httpx.HTTPStatusError` — the gateway reports
        failures via status codes (404 no provider, 403 refused by policy — at
        the gateway, ``"error": "policy"``, or by an enforcing provider, whose
        ``"error"`` names its reason — 429 an enforcing provider's cohort
        budget is full (``at_capacity``), 409 the provider stopped the call
        while it ran (``cancelled``), 502 provider-side error,
        504 RPC timeout); the response body carries
        ``{"error": "...", "detail": "..."}``.

        :param ns:         Capability namespace (e.g. ``"ai"``).
        :param name:       Capability name (e.g. ``"chat"``).
        :param input:      The ``{{input}}`` value rendered into the template.
        :param context:    Optional extra ``{{variable}}`` substitutions.
        :param timeout_ms: RPC timeout in milliseconds.
        :param correlation: The run this call belongs to (one key segment), sent as the body's
                           ``_meta.correlation`` and carried onto the gateway's evidence records (X4).
        :param parent:     The content hash of the record this call depends on, as ``_meta.parent``.
        """
        body: dict[str, Any] = {
            "ns": ns,
            "name": name,
            "input": input,
            "context": context or {},
            "timeout_ms": timeout_ms,
        }
        meta = {k: v for k, v in (("correlation", correlation), ("parent", parent)) if v is not None}
        if meta:
            body["_meta"] = meta
        async with self._pool.asy(timeout=timeout_ms / 1000.0 + 5.0) as c:
            resp = await c.post("/gateway/llm/call", json=body)
        resp.raise_for_status()
        return resp.json()

    async def close(self) -> None:
        """Close the underlying HTTP client."""
        await self._pool.aclose()

    async def __aenter__(self) -> "PromptSkillClient":
        return self

    async def __aexit__(self, *_: Any) -> None:
        await self.close()
