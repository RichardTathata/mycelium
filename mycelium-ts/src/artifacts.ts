/**
 * mycelium/artifacts — the artifact catalogue's gateway door (plan A3).
 *
 * `POST /gateway/artifacts/publish` takes one **already-signed** catalogue line — the hex a
 * `mycelium-artifact publish` step wrote to the library's manifest — verifies its provenance
 * against the node's trusted publishers, and writes it into the gossiped `installable/`
 * catalogue. The publisher's key never reaches a gateway and the bytes never ride the request.
 * Scope family: `artifact:publish`.
 *
 * Refusals are by name (`ArtifactError.kind`): `unsigned entry`, `untrusted publisher`,
 * `provenance does not verify`, `no trusted publishers configured` (403), `librarian-managed
 * signer` (409), `superseded` (409 — a newer value already holds the line's key; read it before
 * publishing again, since a retry would overwrite it), `store_full` (507 — the node's store is at its
 * live-entry cap, `max_store_entries`; nothing was applied), `not written` (503 — refused before anything
 * was applied, an oversized line), `malformed entry` (400), `insufficient scope` (403, from the auth layer). The two 409s are told
 * apart by `kind`, never by the status.
 */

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
  /** The local-sync rung: `on_disk`, `buffered`, `not_configured` or `failed`. */
  local_durability?: "on_disk" | "buffered" | "not_configured" | "failed";
  /** Why durability was not established — present only when `local_durability` is `failed`. */
  local_durability_error?: string;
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
    const parsed: unknown = await r.json();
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
    const r = await fetch(`${this.base}/gateway/artifacts/publish`, {
      method: "POST",
      headers: { "Content-Type": "application/json", ...this.auth },
      body: JSON.stringify({ entry_hex: entryHex.trim() }),
      signal: AbortSignal.timeout(this.timeout),
    });
    if (!r.ok) return refuse(r);
    return (await r.json()) as PublishReceipt;
  }
}
