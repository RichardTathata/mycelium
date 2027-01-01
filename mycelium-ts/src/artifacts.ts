/**
 * mycelium/artifacts — the artifact catalogue's gateway door (plan A3).
 *
 * `POST /gateway/artifacts/publish` takes one **already-signed** catalogue line — the hex a
 * `mycelium-artifact publish` step wrote to the library's manifest — verifies its provenance
 * against the node's trusted publishers, and writes it into the gossiped `installable/`
 * catalogue. The publisher's key never reaches a gateway and the bytes never ride the request.
 * Scope family: `artifact:publish`.
 *
 * Refusals are by name (`ArtifactError.kind`, the gateway's own string, spaced or snake_case as it
 * sends it): `unsigned entry`, `untrusted publisher`, `provenance does not verify`, `no trusted
 * publishers configured`, `shadow_name` and `shadow_namespace` (a name or a namespace ending `.shadow`, the
 * shadow lane's), `line_expired` (by the node's clock: its publisher publishes it again), `reserved_namespace` (the line provides a capability in a substrate
 * namespace or names a plumbing mark, which no publisher may provide; checked ahead of the binding,
 * deprecations §235 and §243), `namespace_not_bound` (the verified signer is bound on this node, in
 * `[hosts].publisher_namespaces`, to other namespaces, or bound nowhere; the node's provisioner would
 * refuse the line too, §240 and §243) (403), `librarian-managed
 * signer` (409), `superseded` (409 — a newer value already holds the line's key; read it before
 * publishing again, since a retry would overwrite it), `store_full` (507 — the node's store is at its
 * live-entry cap, `max_store_entries`; nothing was applied), `not written` (503 — the KV write was refused
 * before anything was applied), `malformed entry` (400), `insufficient scope` (403, from the auth layer). The two 409s are told
 * apart by `kind`, never by the status. `authentication required` (401) comes from the auth layer. A body
 * the route cannot read arrives as `http-<status>`, with no name from the gateway: a body over the route's
 * limit (axum's default, 2 MB; `entry_hex` is hex, so twice the line's size) is refused before the route
 * runs, `http-413`.
 *
 * The name a line gets depends on the node's version. `reserved_namespace` and the bound-nowhere
 * `namespace_not_bound` are answered from 2.45.0 (§243). A 2.44.0 node writes a line from a key
 * bound nowhere (it only counts it), writes a line naming a plumbing mark inside the signer's own
 * bound namespace, and answers `namespace_not_bound` for a reserved line whose signer is bound
 * elsewhere (a librarian's own key: 409 `librarian-managed signer` in 2.44.0); its provisioner never
 * installs a reserved line either way (§235).
 */

import { nodeFetch } from "./version";
import { readJson } from "./json";

/** The gateway's receipt for a published line. */
export interface PublishReceipt {
  key: string;
  artifact: string;
  signer: string;
  kind: string;
  provides: { ns: string; name: string };
  /** The write's receipt (the gateway's KV route's local rungs): the operation, as given back. The receipt fields
   *  are absent from a node that predates ER12, so each is optional. */
  operation_id?: string;
  /** What became of the write in this node's store: `applied`, or `already_current`. */
  application?: "applied" | "already_current";
  /** The local-sync rung: `on_disk`, `buffered`, `not_configured`, `failed` or `unknown`. */
  local_durability?: "on_disk" | "buffered" | "not_configured" | "failed" | "unknown";
  /** Why durability was not established — present only when `local_durability` is `failed`. */
  local_durability_error?: string;
  /** Which wait ran out — present only when `local_durability` is `unknown`: neither durable nor failed. */
  local_durability_detail?: string;
  /** Whether the write was handed to gossip; `false` is applied here, carried later by anti-entropy. */
  queued_for_gossip?: boolean;
}

/** A refusal, carrying the gateway's own name for it. */
export class ArtifactError extends Error {
  constructor(
    public readonly kind: string,
    public readonly detail: string,
    public readonly status: number,
    public readonly body: Record<string, unknown>,
  ) {
    super(`${kind}: ${detail}`);
    this.name = "ArtifactError";
  }
}

async function refuse(r: Response): Promise<never> {
  let body: Record<string, unknown> = {};
  try {
    const parsed: unknown = await readJson(r);
    if (parsed && typeof parsed === "object") body = parsed as Record<string, unknown>;
  } catch {
    body = {};
  }
  const kind = String(body.error ?? `http-${r.status}`);
  const detail = String(body.detail ?? body.required_scope ?? body.error ?? r.statusText);
  throw new ArtifactError(kind, detail, r.status, body);
}

/** The artifact catalogue verbs on one node's gateway. Get one from `MyceliumAgent.artifacts()`. */
export class Artifacts {
  constructor(
    private readonly base: string,
    private readonly auth: Record<string, string>,
    private readonly timeout: number,
  ) {}

  /** Publish one signed catalogue line (lowercase hex of the manifest line). Returns the receipt;
   * throws `ArtifactError` with the refusal's name otherwise. */
  async publish(entryHex: string): Promise<PublishReceipt> {
    const r = await nodeFetch(this.base, "/gateway/artifacts/publish", {
      method: "POST",
      headers: { "Content-Type": "application/json", ...this.auth },
      body: JSON.stringify({ entry_hex: entryHex.trim() }),
      signal: AbortSignal.timeout(this.timeout),
    });
    if (!r.ok) return refuse(r);
    return (await readJson(r)) as PublishReceipt;
  }
}
