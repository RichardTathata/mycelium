import { refusal } from "./refusal";
import { DEFAULT_TIMEOUT_MS, baseUrl, resolveToken, type ClientOptions } from "./auth";
import { nodeFetch, requestHeaders } from "./version";
import type { CausalOptions } from "./types";
import { withCausal } from "./wire";
import { readJson } from "./json";
/**
 * mycelium/blackboard — TypeScript client for the Mycelium Blackboard.
 *
 * Wraps the `/gateway/bb/*` endpoints exposed by a Rust node running the
 * `mycelium-blackboard` companion crate with the `gateway` feature.
 *
 * The blackboard is shared working memory: agents `post` typed facts that any
 * agent can `read` (non-destructive, concurrent — Linda's `rd`), and a finite
 * fact is consumed by exactly one agent via `claim` (competitive, destructive —
 * Linda's `in`). Routing is by *content*: a claim names a predicate over fact
 * attributes, and which agent acts is decided by the fact, not by where it was put.
 *
 * @example
 * ```ts
 * import { Blackboard } from "mycelium-ts";
 * const bb = new Blackboard("127.0.0.1", 7946, "microgrid");
 * const claimed = await bb.claim({ kind: "surplus", feeder: "4" });
 * if (claimed) {
 *   const [claim, attrs, payload] = claimed;
 *   await bb.ack(claim);            // consumed once
 * }
 * ```
 */

export class BlackboardNotFoundError extends Error {
  constructor(claim: string) {
    super(`the claim ${claim} is over, or unknown`);
    this.name = "BlackboardNotFoundError";
  }
}

/** A fact: `[id, attributes, payload]`. */
export type Fact = [string, Record<string, string>, Uint8Array];

function toB64(data: Uint8Array): string {
  return Buffer.from(data).toString("base64");
}
function fromB64(b64: string): Uint8Array {
  return new Uint8Array(Buffer.from(b64, "base64"));
}
function decodeFact(f: { id: string; attributes: Record<string, string>; payload_b64: string }): Fact {
  return [f.id, f.attributes, fromB64(f.payload_b64)];
}

/** A claimed fact: `[claim, attributes, payload]`. */
export type Claimed = [string, Record<string, string>, Uint8Array];

/** Async client for one board namespace via a node's HTTP gateway. */
export class Blackboard {
  private readonly baseUrl: string;
  private readonly auth: Record<string, string>;
  private readonly timeoutMs: number;
  constructor(
    host: string,
    port: number,
    private readonly ns: string = "board",
    opts: ClientOptions = {},
  ) {
    this.baseUrl = baseUrl(host, port, opts.scheme);
    this.auth = requestHeaders(resolveToken(opts.token));
    this.timeoutMs = opts.timeoutMs ?? DEFAULT_TIMEOUT_MS;
  }

  /** Post a fact (Linda `out`) — non-destructive. Returns the fact id. */
  async post(attributes: Record<string, string>, payload: Uint8Array): Promise<string> {
    const r = await nodeFetch(this.baseUrl, "/gateway/bb/post", {
      method: "POST",
      headers: { "Content-Type": "application/json", ...this.auth },
      signal: AbortSignal.timeout(this.timeoutMs),
      body: JSON.stringify({ ns: this.ns, attributes, payload_b64: toB64(payload) }),
    });
    if (!r.ok) throw await refusal("blackboard post", r);
    return ((await readJson(r)) as { id: string }).id;
  }

  /** Non-destructive read (Linda `rd`): all facts matching the predicate. */
  async read(eq: Record<string, string> = {}, present: string[] = []): Promise<Fact[]> {
    const r = await nodeFetch(this.baseUrl, "/gateway/bb/read", {
      method: "POST",
      headers: { "Content-Type": "application/json", ...this.auth },
      signal: AbortSignal.timeout(this.timeoutMs),
      body: JSON.stringify({ ns: this.ns, eq, present }),
    });
    if (!r.ok) throw await refusal("blackboard read", r);
    const body = (await readJson(r)) as { facts: { id: string; attributes: Record<string, string>; payload_b64: string }[] };
    return body.facts.map(decodeFact);
  }

  /**
   * Competitive destructive claim (Linda `in`): claim one matching fact, or `null`. Resolves with `[claim, attributes, payload]`: the
   * claim, not the fact's id, is what {@link ack} and {@link release} take.
   * `causal` (adopter-surface Y11) rides in the body's `_meta`: read only when an exposure rule on the node
   * selects this door, onto its decision record — work naming an unresolved effect as its parent is then held (403).
   */
  async claim(eq: Record<string, string> = {}, present: string[] = [], causal?: CausalOptions): Promise<Claimed | null> {
    const r = await nodeFetch(this.baseUrl, "/gateway/bb/claim", {
      method: "POST",
      headers: { "Content-Type": "application/json", ...this.auth },
      signal: AbortSignal.timeout(this.timeoutMs),
      body: JSON.stringify(withCausal({ ns: this.ns, eq, present }, causal)),
    });
    if (!r.ok) throw await refusal("blackboard claim", r);
    const body = (await readJson(r)) as { claimed: boolean; claim?: string; fact?: { id: string; attributes: Record<string, string>; payload_b64: string } };
    if (!body.claimed || !body.fact || !body.claim) return null;
    const [, attributes, payload] = decodeFact(body.fact);
    return [body.claim, attributes, payload];
  }

  /**
   * Terminal ack: the claimed fact was consumed. Also taken after the claim's time was up; if another claimer acked it first, this
   * throws {@link BlackboardNotFoundError}: both did the work, and the first ack counts.
   */
  async ack(claim: string): Promise<void> {
    const r = await nodeFetch(this.baseUrl, "/gateway/bb/ack", {
      method: "POST",
      headers: { "Content-Type": "application/json", ...this.auth },
      signal: AbortSignal.timeout(this.timeoutMs),
      body: JSON.stringify({ ns: this.ns, id: claim }),
    });
    if (r.status === 404) throw new BlackboardNotFoundError(claim);
    if (!r.ok) throw await refusal("blackboard ack", r);
  }

  /** Release a claim: the fact returns to claimable. */
  async release(claim: string): Promise<void> {
    const r = await nodeFetch(this.baseUrl, "/gateway/bb/release", {
      method: "POST",
      headers: { "Content-Type": "application/json", ...this.auth },
      signal: AbortSignal.timeout(this.timeoutMs),
      body: JSON.stringify({ ns: this.ns, id: claim }),
    });
    if (r.status === 404) throw new BlackboardNotFoundError(claim);
    if (!r.ok) throw await refusal("blackboard release", r);
  }

  /** Live `[available, inflight]` counts for the board. */
  async depth(): Promise<[number, number]> {
    const r = await nodeFetch(this.baseUrl, `/gateway/bb/depth?ns=${encodeURIComponent(this.ns)}`, { headers: this.auth, signal: AbortSignal.timeout(this.timeoutMs) });
    if (!r.ok) throw await refusal("blackboard depth", r);
    const body = (await readJson(r)) as { available: number; inflight: number };
    return [body.available, body.inflight];
  }
}
